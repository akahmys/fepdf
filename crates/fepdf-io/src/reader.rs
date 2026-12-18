//! Building objects out of the byte offsets `fepdf-syntax` located.
//!
//! `fepdf_syntax::xref` says *where* things are; this says *what* they are. The split
//! is the arena: constructing an [`Object`](fepdf_model::Object) needs one, finding its offset does not.
//!
//! Every tolerance here is recorded as a [`Decision`](fepdf_model::Decision), because the choices this module
//! makes are the substance of reading a pre-2.0 file — see `ARCHITECTURE.md` §4.3.

use bytes::Bytes;
use fepdf_model::arena::PdfArena;
use fepdf_model::catalog::CatalogReport;
use fepdf_model::error::{PdfError, PdfResult};
use fepdf_model::handle::DictHandle;
use fepdf_model::handle::Handle;
use fepdf_model::interactive::InteractiveReport;
use fepdf_model::interpretation::{Decision, DecisionLog};
use fepdf_model::object::{Object, SublimatedData};
use fepdf_model::parser::Parser;
use fepdf_syntax::lexer::{Lexer, Token};
use fepdf_syntax::xref::{self, XrefRecord};
use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, BTreeSet};

/// One indirect object as written in the file.
#[derive(Debug, Clone)]
pub struct IndirectObject {
    /// Object number.
    pub number: u32,
    /// Generation number.
    pub generation: u16,
    /// The object itself.
    pub object: Object,
}

/// Reads the `N G obj … endobj` at `offset`.
///
/// Streams are recognised here rather than in the object parser because delimiting
/// one needs `/Length`, which is a document-level question: the value may be an
/// indirect reference, and it is frequently wrong.
pub fn parse_indirect_at(
    bytes: &Bytes,
    offset: usize,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) -> PdfResult<IndirectObject> {
    if offset >= bytes.len() {
        return Err(PdfError::Parse {
            pos: offset,
            message: "object offset lies past the end of the file".into(),
        });
    }

    // `slice`, not `copy_from_slice`. This is called once per indirect object, and the
    // copied form duplicated **the whole rest of the file** each time — twice, counting
    // the body below. `samples/intel_sdm.pdf` has 332,386 entries in its first
    // cross-reference section alone, so the reader was moving on the order of the file
    // size times the object count. A sampling profile of `inspect info` on it put 34% of
    // the run in `_platform_memmove` under exactly these two lines.
    //
    // `Bytes::slice` is a refcount bump and two pointers; it needs the caller to hold a
    // `Bytes` rather than a `&[u8]`, which is why this signature changed.
    let mut lexer = Lexer::new(bytes.slice(offset..));
    let number = expect_unsigned(&mut lexer, offset)?;
    let generation = expect_unsigned(&mut lexer, offset)?;
    match lexer.next_token()? {
        Token::Keyword(k) if k == "obj" => {}
        other => {
            return Err(PdfError::Parse {
                pos: offset,
                message: format!("expected `obj`, found {other:?}").into(),
            });
        }
    }

    let body_at = offset + lexer.pos();
    let mut parser = Parser::new(bytes.slice(body_at..), arena);
    let object = parser.parse_object()?;
    let after_body = body_at + parser.position();

    let object = match stream_start(bytes, after_body) {
        Some(data_at) => attach_stream(bytes, data_at, object, arena, decisions)?,
        None => object,
    };

    Ok(IndirectObject {
        number: u32::try_from(number).unwrap_or(0),
        generation: u16::try_from(generation).unwrap_or(0),
        object,
    })
}

/// Where a stream's data begins, if the object is followed by `stream`.
///
/// 7.3.8.1 requires CRLF or LF after the keyword, never CR alone; a lone CR is
/// accepted because producers emit it and the intent is unambiguous.
fn stream_start(bytes: &[u8], after_body: usize) -> Option<usize> {
    let mut i = after_body;
    while bytes.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    if !bytes.get(i..)?.starts_with(b"stream") {
        return None;
    }
    i += 6;
    if bytes.get(i..).is_some_and(|rest| rest.starts_with(b"\r\n")) {
        i += 2;
    } else if bytes.get(i) == Some(&b'\n') || bytes.get(i) == Some(&b'\r') {
        i += 1;
    }
    Some(i)
}

/// Turns a stream's dictionary into a stream object, delimiting its data.
fn attach_stream(
    bytes: &[u8],
    data_at: usize,
    dict_object: Object,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) -> PdfResult<Object> {
    let Object::Dictionary(dict_h) = dict_object else {
        return Err(PdfError::Parse {
            pos: data_at,
            message: "`stream` follows an object that is not a dictionary".into(),
        });
    };

    let declared = match arena.get_dict(dict_h).and_then(|d| d.get(&arena.name("Length")).cloned())
    {
        Some(Object::Integer(n)) => {
            usize::try_from(n).map_or(DeclaredLength::Absent, DeclaredLength::Direct)
        }
        // An indirect /Length cannot be resolved until every object is loaded, so the
        // data is delimited by scanning instead.
        Some(Object::Reference(_)) => DeclaredLength::Indirect,
        _ => DeclaredLength::Absent,
    };

    let end = resolve_stream_extent(bytes, data_at, declared, decisions);
    let length = end.saturating_sub(data_at);
    if declared != DeclaredLength::Direct(length) {
        // State the extent that was actually used. Leaving an indirect /Length in place
        // would strand the integer object it names, which nothing else references.
        record_length(arena, dict_h, length);
    }

    let data = Bytes::copy_from_slice(bytes.get(data_at..end.min(bytes.len())).unwrap_or_default());
    Ok(Object::Stream(dict_h, std::sync::Arc::new(SublimatedData::Raw(data))))
}

/// Writes the resolved extent back into the stream dictionary as a direct integer.
fn record_length(arena: &PdfArena, dict_h: DictHandle, length: usize) {
    let Some(mut dict) = arena.get_dict(dict_h) else { return };
    dict.insert(arena.name("Length"), Object::Integer(i64::try_from(length).unwrap_or(0)));
    arena.set_dict(dict_h, dict);
}

/// What a stream dictionary says about its own extent.
///
/// These three are not interchangeable, and collapsing them into `Option<usize>` is
/// how an indirect `/Length` — which 7.3.8.2 explicitly permits — came to be recorded
/// as a departure from the standard alongside a missing one, which is a violation of a
/// required key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DeclaredLength {
    /// A direct integer, as most producers write.
    Direct(usize),
    /// `N G R`. Conforming, but not resolvable here: the object it names may not be
    /// parsed yet, which is the whole reason producers use the form.
    Indirect,
    /// No `/Length`, or one that is not a number. The key is required.
    Absent,
}

/// Decides where a stream's data ends, recording why when the file is not clear.
///
/// `/Length` is authoritative when it agrees with the `endstream` keyword. When they
/// disagree the scanned extent wins: a wrong length truncates or overruns real data,
/// whereas the keyword is where the producer actually stopped writing.
fn resolve_stream_extent(
    bytes: &[u8],
    data_at: usize,
    declared: DeclaredLength,
    decisions: &mut DecisionLog,
) -> usize {
    let keyword = find_endstream(bytes, data_at);
    let scanned = keyword.map(|at| trim_eol(bytes, data_at, at));
    match (declared, scanned) {
        // /Length defines the extent (7.3.8.2); only an EOL may follow it. Data that
        // itself ends in CR makes the trailing marker ambiguous, so where /Length is
        // consistent with the keyword's position it is believed over the scan.
        (DeclaredLength::Direct(len), Some(_))
            if keyword.is_some_and(|at| separated_by_space(bytes, data_at + len, at)) =>
        {
            data_at + len
        }
        (DeclaredLength::Direct(len), Some(found)) => {
            decisions.push(Decision::repaired(
                "7.3.8.2",
                format!("/Length {len} but endstream is {} bytes in", found - data_at),
                "used the scanned extent, since /Length would truncate or overrun the data",
            ));
            found
        }
        (DeclaredLength::Direct(len), None) if data_at + len <= bytes.len() => {
            decisions.push(Decision::repaired(
                "7.3.8.2",
                "no endstream keyword after the stream data",
                "trusted /Length",
            ));
            data_at + len
        }
        // Nothing is recorded: an indirect /Length is conforming, and scanning to
        // `endstream` is how it is meant to be read on a single pass. Reporting this
        // made every stream of a clean file look like a departure — 31 of them in
        // `samples/constitution.pdf`, whose declared lengths all agree with the scan.
        (DeclaredLength::Indirect, Some(found)) => found,
        (DeclaredLength::Absent, Some(found)) => {
            decisions.push(Decision::repaired(
                "7.3.8.2",
                "stream dictionary has no /Length, which is required",
                "delimited the data by scanning to endstream",
            ));
            found
        }
        _ => {
            decisions.push(Decision::violation(
                "7.3.8.2",
                "stream has neither a usable /Length nor an endstream keyword",
                "treated the remainder of the file as the stream data",
            ));
            bytes.len()
        }
    }
}

/// Offset of the `endstream` keyword after `from`, excluding the whitespace before it.
fn find_endstream(bytes: &[u8], from: usize) -> Option<usize> {
    Some(from + bytes.get(from..)?.windows(9).position(|w| w == b"endstream")?)
}

/// Backs off the EOL introduced before `endstream`, which is not data (7.3.8.1).
///
/// Only used when `/Length` is missing or wrong: it cannot distinguish data ending in
/// CR from a CRLF marker, and guesses that the marker is longer.
fn trim_eol(bytes: &[u8], from: usize, keyword: usize) -> usize {
    let mut end = keyword;
    let before = |end: usize| end.checked_sub(1).and_then(|k| bytes.get(k)).copied();
    if end > from && before(end) == Some(b'\n') {
        end -= 1;
    }
    if end > from && before(end) == Some(b'\r') {
        end -= 1;
    }
    end
}

/// Whether only whitespace sits between the declared end of the data and `endstream`.
fn separated_by_space(bytes: &[u8], data_end: usize, keyword: usize) -> bool {
    bytes.get(data_end..keyword).is_some_and(|gap| gap.iter().all(u8::is_ascii_whitespace))
}

/// A document as read from bytes, before ingestion normalises it.
///
/// The arena is populated so that **an object's handle is its object number**. The
/// parser already builds `Object::Reference(Handle::new(n))` from `n 0 R`, so no
/// remapping table is needed: references are correct as written. Numbers a file skips
/// become `Null` slots, which costs one pool entry each.
pub struct RawDocument {
    /// Every object, addressed by its own number.
    pub arena: PdfArena,
    /// The version from the header, such as `1.7`.
    pub version: String,
    /// The trailer dictionary, from the newest section that carried one.
    pub trailer: Option<DictHandle>,
    /// What had to be decided to read the file.
    pub decisions: DecisionLog,
    /// Object streams left unexpanded because the file is encrypted, as
    /// `(container, member)` pairs taken from the cross-reference.
    ///
    /// A container is a stream, so its bytes are ciphertext until Pass 0 has run.
    /// Expanding it before then parses ciphertext as though it were objects, which
    /// yields nonsense that overwrites the arena slots the real objects belong in. The
    /// pairs come from the cross-reference rather than from the container's own index,
    /// because reading that index needs the decryption that has not happened yet.
    pub deferred_object_streams: Vec<(u32, u32)>,
}

/// Reads a whole document: sections, objects, object streams, trailer.
///
/// Recovery is not a separate mode. When the cross-reference is unusable the file is
/// scanned for `N G obj` instead, and that substitution is recorded rather than
/// silently applied.
pub fn load_document(bytes: &Bytes) -> PdfResult<RawDocument> {
    let mut decisions = DecisionLog::default();

    let header = xref::find_header(bytes);
    let version = header.as_ref().map_or_else(
        || {
            decisions.push(Decision::violation(
                "7.5.2",
                "no %PDF- header within the first 1024 bytes",
                "assumed 1.7 and read the file anyway",
            ));
            "1.7".to_string()
        },
        |h| h.version.clone(),
    );
    // Offsets in a file with a prefix are relative to the header (7.5.2).
    let base = header.as_ref().map_or(0, |h| h.offset);
    if base != 0 {
        // Tolerating this is the single robustness behaviour ADR-0003 names as
        // mattering most, since mail gateways and scanners prepend bytes routinely.
        // Tolerating it silently is still a defect: the file is not conforming, and a
        // caller validating a producer needs to be told.
        decisions.push(Decision::repaired(
            "7.5.2",
            format!("{base} bytes precede %PDF-, which shall begin the file"),
            "took the header's position as the origin for every offset in the file",
        ));
    }

    let arena = PdfArena::new();
    let (records, trailer) = locate_objects(bytes, base, &arena, &mut decisions);
    let records = within_the_file(records, bytes.len(), &mut decisions);
    let encrypted = trailer
        .is_some_and(|t| arena.get_dict(t).is_some_and(|d| d.contains_key(&arena.name("Encrypt"))));
    populate_arena(bytes, base, &records, &arena, &mut decisions, encrypted);

    // Only when it matters: an unencrypted file has already been expanded, and handing
    // back pairs for it would invite a second expansion that changes nothing.
    let deferred_object_streams = if encrypted {
        records
            .iter()
            .filter_map(|(number, record)| match record {
                XrefRecord::InObjectStream { container, .. } => Some((*container, *number)),
                XrefRecord::InFile { .. } | XrefRecord::Free { .. } => None,
            })
            .collect()
    } else {
        Vec::new()
    };

    Ok(RawDocument { arena, version, trailer, decisions, deferred_object_streams })
}

/// Collects every cross-reference record, falling back to a scan of the file.
fn locate_objects(
    bytes: &Bytes,
    base: usize,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) -> (BTreeMap<u32, XrefRecord>, Option<DictHandle>) {
    let mut records = BTreeMap::new();
    let mut trailer = None;
    let mut unreadable_sections = 0;

    if let Some(start) = xref::find_startxref(bytes) {
        // Oldest first, so a later section overrides an earlier definition.
        for at in xref::section_chain(bytes, start.saturating_add(base as u64)) {
            let Ok(offset) = usize::try_from(at) else { continue };
            match read_xref_section(bytes, offset, arena, decisions) {
                Ok(section) => {
                    records.extend(section.entries);
                    trailer = section.trailer.or(trailer);
                }
                // A section that cannot be read used to be skipped by an `if let Ok`,
                // which lost every object it indexed and said nothing.
                // `UnknownFilter-Linearized.pdf` is a linearized file whose *first*
                // cross-reference stream is `/Filter /XXXDecode`: the trailing section
                // read fine, so the records were not empty, the scan below never ran,
                // and the file reported "read without departing from the standard"
                // having lost its catalogue and eleven other objects.
                Err(e) => {
                    unreadable_sections += 1;
                    decisions.push(Decision::repaired(
                        "7.5.8",
                        format!("the cross-reference section at {offset} could not be read: {e}"),
                        "kept the sections that could, and scanned for what they do not cover",
                    ));
                }
            }
        }
    }

    if records.is_empty() || unreadable_sections > 0 {
        recover_unreachable_objects(bytes, base, &mut records, arena, decisions);
    }

    if trailer.is_none() {
        // 7.5.5 requires a trailer, and `/Root` is how the catalogue is reached. Losing
        // it is not fatal — the catalogue can be found by type — but the caller is
        // entitled to know the file did not say where it was. `target/malformed/
        // no_trailer.pdf` read with a `None` trailer and no decision at all until this
        // was measured: its cross-reference table is intact, so nothing else fired.
        decisions.push(Decision::violation(
            "7.5.5",
            "no trailer dictionary, so the file names no /Root",
            "left the catalogue to be located by scanning for /Type /Catalog",
        ));
    }
    (records, trailer)
}

/// Finds what a damaged cross-reference leaves unreachable, in both places it hides.
///
/// An object can be missing from the records for two reasons, and only one of them used
/// to be answered: it is written in the file as `N G obj` and the section indexing it was
/// lost, or it is stored inside a container and is not written that way at all. A scan
/// finds the first kind and cannot find the second, so the two halves run together or the
/// second is silently missing — which is how `UnknownFilter-xrefstm.pdf` came to report
/// no pages.
fn recover_unreachable_objects(
    bytes: &Bytes,
    base: usize,
    records: &mut BTreeMap<u32, XrefRecord>,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) {
    if records.is_empty() {
        let scanned = xref::scan_indirect_objects(bytes);
        decisions.push(Decision::repaired(
            "7.5.4",
            "the cross-reference could not be read",
            format!("scanned the file and found {} objects", scanned.len()),
        ));
        records.extend(
            scanned.into_iter().map(|(n, o)| (n, XrefRecord::InFile { offset: o, generation: 0 })),
        );
    } else {
        fill_gaps_by_scanning(bytes, records, decisions);
    }
    adopt_object_stream_members(bytes, base, records, arena, decisions);
}

/// Adds objects the surviving cross-reference sections do not describe.
///
/// Only for numbers with no record at all: a section that *was* read is authoritative for
/// what it covers, and a scan cannot tell a current object from a superseded one lying
/// earlier in the file. So this fills holes and never overrides, which makes it safe to
/// run whenever any section was lost and pointless to run when none was.
fn fill_gaps_by_scanning(
    bytes: &Bytes,
    records: &mut BTreeMap<u32, XrefRecord>,
    decisions: &mut DecisionLog,
) {
    let recovered: Vec<(u32, u64)> = xref::scan_indirect_objects(bytes)
        .into_iter()
        .filter(|(number, _)| !records.contains_key(number))
        .collect();
    if recovered.is_empty() {
        return;
    }
    decisions.push(Decision::repaired(
        "7.5.4",
        format!(
            "{} objects were indexed only by a section that could not be read",
            recovered.len()
        ),
        "found them by scanning the file, without overriding any section that was read",
    ));
    records.extend(
        recovered.into_iter().map(|(n, o)| (n, XrefRecord::InFile { offset: o, generation: 0 })),
    );
}

/// Adopts what an object stream carries, for objects no surviving section describes.
///
/// The scan beside this one looks for `N G obj` in the bytes, and an object stored inside
/// a `/Type /ObjStm` is not written that way — so a damaged cross-reference loses every
/// compressed object and nothing notices. `UnknownFilter-xrefstm.pdf` is the file that
/// shows what it costs: its page tree root is object 5, which lives inside object stream
/// 2, and the only section indexing it is written `/XXXDecode`. This engine reported the
/// file as having no pages while PDFKit rendered it.
///
/// **Fills holes, never overrides** — the rule the scan beside it follows, and
/// [ADR-0006](../../../docs/adr/0006-a-container-may-not-overwrite-a-newer-revision.md)'s
/// reason for it: a section that *was* read is authoritative for what it covers, and a
/// container found by scanning cannot tell a current object from one a later revision
/// replaced. What this adds is `InObjectStream` records, so the expansion itself goes
/// through the ordinary path in `populate_arena` and `current_container` guards it exactly
/// as it guards a container the cross-reference named.
fn adopt_object_stream_members(
    bytes: &Bytes,
    base: usize,
    records: &mut BTreeMap<u32, XrefRecord>,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) {
    let scanned = xref::scan_indirect_objects(bytes);
    let mut adopted = 0_usize;
    for container in object_stream_candidates(bytes, &scanned) {
        let Some(offset) = scanned.get(&container).copied() else { continue };
        let Ok(at) = usize::try_from(offset) else { continue };
        let Ok(parsed) = parse_indirect_at(bytes, at.saturating_add(base), arena, decisions) else {
            continue;
        };
        match members_of_container(&parsed.object, arena) {
            // Not a container: the byte search matched `/ObjStm` somewhere else, which is
            // what it is allowed to do because this is the check.
            Ok(None) => {}
            Ok(Some(members)) => {
                for (index, number) in members.into_iter().enumerate() {
                    let Ok(index) = u32::try_from(index) else { continue };
                    if let Entry::Vacant(slot) = records.entry(number) {
                        slot.insert(XrefRecord::InObjectStream { container, index });
                        adopted += 1;
                    }
                }
            }
            Err(e) => decisions.push(Decision::violation(
                "7.5.7",
                format!(
                    "object stream {container} was found by scanning and could not be read: {e}"
                ),
                "the objects it carries stay unavailable",
            )),
        }
    }
    if adopted > 0 {
        decisions.push(Decision::repaired(
            "7.5.7",
            format!(
                "objects indexed only by a section that could not be read, and stored \
                 inside an object stream: {adopted}"
            ),
            "expanded the containers found in the file, without overriding any section that was read",
        ));
    }
}

/// The objects whose bytes name them a `/Type /ObjStm`, by number.
///
/// A byte search attributed to the nearest preceding `N G obj`, rather than parsing every
/// object in the file to ask each one: this runs on a file whose cross-reference is
/// already damaged, and `intel_sdm.pdf` carries 332,814 objects. A `/ObjStm` occurring in
/// somebody's content stream is a false positive, which [`members_of_container`] rejects.
fn object_stream_candidates(bytes: &[u8], scanned: &BTreeMap<u32, u64>) -> BTreeSet<u32> {
    let by_offset: BTreeMap<u64, u32> = scanned.iter().map(|(n, o)| (*o, *n)).collect();
    let mut found = BTreeSet::new();
    let mut from = 0_usize;
    while let Some(p) = bytes.get(from..).and_then(|r| r.windows(7).position(|w| w == b"/ObjStm")) {
        let at = from.saturating_add(p);
        from = at.saturating_add(7);
        if let Some((_, &number)) = by_offset.range(..=at as u64).next_back() {
            found.insert(number);
        }
    }
    found
}

/// The object numbers a container's pair table names (7.5.7), in order.
///
/// Only the table is read. The bodies are parsed once, by [`place_from_container`], and
/// reading them here to learn the numbers would parse every compressed object twice.
///
/// `Ok(None)` means the object is not an object stream at all — the difference between
/// that and a container this engine could not decode is the difference between a false
/// positive and a defect, and only the second is worth recording.
fn members_of_container(stream: &Object, arena: &PdfArena) -> PdfResult<Option<Vec<u32>>> {
    let Object::Stream(dict_h, data) = stream else { return Ok(None) };
    let Some(dict) = arena.get_dict(*dict_h) else { return Ok(None) };
    let is_container = dict
        .get(&arena.name("Type"))
        .and_then(|entry| entry.resolve(arena).as_name())
        .and_then(|name| arena.get_name(name))
        .is_some_and(|name| name.as_str() == "ObjStm");
    if !is_container {
        return Ok(None);
    }
    let raw = arena.get_stream_bytes(data).unwrap_or_default();
    let decoded = fepdf_model::filters::process_arena_filters(&raw, &dict, arena)?;
    let first = integer_entry(&dict, arena, "First")
        .ok_or_else(|| PdfError::Parse { pos: 0, message: "object stream has no /First".into() })?;
    Ok(Some(read_pairs(&decoded, first).into_iter().map(|(number, _)| number).collect()))
}

/// Places every object in the arena at the slot matching its number.
/// The records whose object numbers a file of `len` bytes can hold, recording the rest.
///
/// **The arena stores an object at the index its number names**, so room is made for every
/// number up to the highest. `2147483647 0 obj` in a 219-byte file made room for two
/// billion objects, and pdf.js's `bug1980958.pdf` never finished opening; a fuzzed
/// cross-reference table naming `4294967296` did the same (ROADMAP Z-4). An indirect
/// object takes at least a byte of the file that holds it, so a number past the file's
/// length cannot be one of a run of objects the file contains. ISO 32000-2 sets no
/// maximum object number — 7.5.5's `/Size` bounds them, and a file can state any `/Size`
/// — so this is this engine's limit, said where it applies, and not the standard's.
fn within_the_file(
    records: BTreeMap<u32, XrefRecord>,
    len: usize,
    decisions: &mut DecisionLog,
) -> BTreeMap<u32, XrefRecord> {
    let limit = u32::try_from(len).unwrap_or(u32::MAX);
    let (kept, past): (BTreeMap<_, _>, BTreeMap<_, _>) =
        records.into_iter().partition(|(number, _)| *number <= limit);
    if let Some(highest) = past.keys().next_back() {
        decisions.push(Decision::ambiguity(
            "7.3.10",
            format!(
                "{} objects are numbered past the file's {len} bytes, the highest {highest}",
                past.len()
            ),
            "did not read them: objects are stored by number, and no file this long holds \
             a run of objects that reaches theirs",
        ));
    }
    kept
}

fn populate_arena(
    bytes: &Bytes,
    base: usize,
    records: &BTreeMap<u32, XrefRecord>,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
    encrypted: bool,
) {
    let highest = records.keys().copied().max().unwrap_or(0);
    for _ in 0..=highest {
        arena.alloc_object(Object::Null);
    }

    let mut containers = BTreeSet::new();
    for (&number, record) in records {
        match record {
            XrefRecord::InFile { offset, .. } => {
                place_direct(bytes, base, number, *offset, arena, decisions);
            }
            XrefRecord::InObjectStream { container, .. } => {
                containers.insert(*container);
            }
            XrefRecord::Free { .. } => {}
        }
    }

    // The container objects themselves are placed either way — Pass 0 needs them in the
    // arena to decrypt. Only their *contents* wait.
    for container in containers {
        if encrypted {
            place_direct_container(bytes, base, container, records, arena, decisions);
        } else {
            place_from_container(bytes, base, container, records, arena, decisions);
        }
    }
}

/// Places an object stream without expanding it, for a file that is still encrypted.
fn place_direct_container(
    bytes: &Bytes,
    base: usize,
    container: u32,
    records: &BTreeMap<u32, XrefRecord>,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) {
    let Some(offset) = records.get(&container).and_then(XrefRecord::offset) else {
        return;
    };
    if let Ok(at) = usize::try_from(offset) {
        place_direct(bytes, base, container, at as u64, arena, decisions);
    }
}

/// Parses one object written directly in the file and stores it under its number.
fn place_direct(
    bytes: &Bytes,
    base: usize,
    number: u32,
    offset: u64,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) {
    let Ok(at) = usize::try_from(offset) else { return };
    match parse_indirect_at(bytes, at.saturating_add(base), arena, decisions) {
        Ok(parsed) => {
            if parsed.number != number {
                // The cross-reference and the file disagree; the object header is
                // what the bytes actually say, so it wins.
                decisions.push(Decision::repaired(
                    "7.5.4",
                    format!(
                        "cross-reference lists object {number} at an offset holding object {}",
                        parsed.number
                    ),
                    "trusted the object header over the cross-reference",
                ));
            }
            arena.set_object(Handle::new(parsed.number), parsed.object);
        }
        Err(e) => decisions.push(Decision::violation(
            "7.5.4",
            format!("object {number} at offset {offset} did not parse: {e}"),
            "left the slot null",
        )),
    }
}

/// Expands one object stream and stores everything it carried.
fn place_from_container(
    bytes: &Bytes,
    base: usize,
    container: u32,
    records: &BTreeMap<u32, XrefRecord>,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) {
    let Some(offset) = records.get(&container).and_then(XrefRecord::offset) else {
        return;
    };
    let Ok(at) = usize::try_from(offset) else { return };
    let Ok(parsed) = parse_indirect_at(bytes, at.saturating_add(base), arena, decisions) else {
        decisions.push(Decision::violation(
            "7.5.7",
            format!("object stream {container} did not parse"),
            "the objects it carried are unavailable",
        ));
        return;
    };
    match expand_object_stream(&parsed.object, arena, decisions) {
        Ok(inner) => {
            for object in inner {
                // A later revision may have replaced one of these with a direct object
                // (7.5.6). The merged cross-reference says where each object now lives,
                // and a container must not overwrite what it no longer holds.
                if current_container(records, object.number) == Some(container) {
                    arena.set_object(Handle::new(object.number), object.object);
                }
            }
        }
        Err(e) => decisions.push(Decision::violation(
            "7.5.7",
            format!("object stream {container} could not be expanded: {e}"),
            "the objects it carried are unavailable",
        )),
    }
}

/// The object stream the newest cross-reference entry places an object in.
fn current_container(records: &BTreeMap<u32, XrefRecord>, number: u32) -> Option<u32> {
    match records.get(&number)? {
        XrefRecord::InObjectStream { container, .. } => Some(*container),
        XrefRecord::InFile { .. } | XrefRecord::Free { .. } => None,
    }
}

/// Which of the two cross-reference forms a section is written in (7.5.4, 7.5.8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XrefForm {
    /// A classic `xref` table followed by a `trailer` dictionary.
    Table,
    /// A cross-reference stream, which PDF 2.0 prefers and 1.5 introduced.
    Stream,
}

/// A cross-reference section, whichever form the file used.
#[derive(Debug, Clone)]
pub struct XrefSection {
    /// Where each object lives.
    pub entries: BTreeMap<u32, XrefRecord>,
    /// The trailer dictionary. For a cross-reference stream this is the stream's own
    /// dictionary, which is why reading one has to happen at this layer.
    pub trailer: Option<DictHandle>,
    /// The form this section is written in. Reported by `inspect structure`, since a
    /// file mixing both is a hybrid-reference file and worth being able to see.
    pub form: XrefForm,
}

/// Reads whichever cross-reference form sits at `offset`.
///
/// A classic table is pure bytes and handled by the syntax layer; a cross-reference
/// stream is an indirect object whose dictionary carries `/W` and `/Index` and whose
/// payload is filtered, so it can only be read once objects and filters exist.
pub fn read_xref_section(
    bytes: &Bytes,
    offset: usize,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) -> PdfResult<XrefSection> {
    if let Ok(table) = fepdf_syntax::xref::parse_xref_table(bytes, offset) {
        let trailer = table.trailer_at.and_then(|at| parse_trailer_dict(bytes, at, arena));
        return Ok(XrefSection { entries: table.entries, trailer, form: XrefForm::Table });
    }

    let indirect = parse_indirect_at(bytes, offset, arena, decisions)?;
    let Object::Stream(dict_h, data) = &indirect.object else {
        return Err(PdfError::Parse {
            pos: offset,
            message: "cross-reference section is neither a table nor a stream".into(),
        });
    };
    let Some(dict) = arena.get_dict(*dict_h) else {
        return Err(PdfError::Arena("cross-reference stream has no dictionary".into()));
    };

    let layout = stream_layout(&dict, arena).ok_or_else(|| PdfError::Parse {
        pos: offset,
        message: "cross-reference stream has no usable /W".into(),
    })?;
    let raw = arena.get_stream_bytes(data).unwrap_or_default();
    let decoded = fepdf_model::filters::process_arena_filters(&raw, &dict, arena)?;
    let entries = fepdf_syntax::xref::parse_xref_stream_data(&decoded, &layout)?;

    Ok(XrefSection { entries, trailer: Some(*dict_h), form: XrefForm::Stream })
}

/// Reads `/W` and `/Index` out of a cross-reference stream's dictionary.
fn stream_layout(
    dict: &BTreeMap<fepdf_model::handle::Handle<fepdf_model::object::PdfName>, Object>,
    arena: &PdfArena,
) -> Option<fepdf_syntax::xref::XrefStreamLayout> {
    let widths: Vec<usize> = integer_array(dict.get(&arena.name("W"))?, arena)?;
    let &[w0, w1, w2] = widths.as_slice() else { return None };
    let widths = [w0, w1, w2];

    // 7.5.8.2: /Index defaults to one subsection covering 0..Size.
    let index = match dict.get(&arena.name("Index")).and_then(|o| integer_array(o, arena)) {
        Some(flat) if flat.len() >= 2 => flat
            .as_chunks::<2>()
            .0
            .iter()
            .filter_map(|p| Some((u32::try_from(p[0]).ok()?, u32::try_from(p[1]).ok()?)))
            .collect(),
        _ => {
            let size = integer_entry(dict, arena, "Size").unwrap_or(0);
            vec![(0, u32::try_from(size).unwrap_or(0))]
        }
    };
    Some(fepdf_syntax::xref::XrefStreamLayout { widths, index })
}

/// Reads an array of integers, resolving it through the arena.
fn integer_array(object: &Object, arena: &PdfArena) -> Option<Vec<usize>> {
    let Object::Array(h) = object.resolve(arena) else { return None };
    Some(
        arena
            .get_array(h)?
            .iter()
            .filter_map(|o| match o.resolve(arena) {
                Object::Integer(n) => usize::try_from(n).ok(),
                _ => None,
            })
            .collect(),
    )
}

/// Parses the dictionary following a `trailer` keyword.
fn parse_trailer_dict(
    bytes: &[u8],
    at: usize,
    arena: &PdfArena,
) -> Option<
    fepdf_model::handle::Handle<
        BTreeMap<fepdf_model::handle::Handle<fepdf_model::object::PdfName>, Object>,
    >,
> {
    let mut parser =
        Parser::new(Bytes::copy_from_slice(bytes.get(at..).unwrap_or_default()), arena);
    match parser.parse_object().ok()? {
        Object::Dictionary(h) => Some(h),
        _ => None,
    }
}

/// Expands an object stream (ISO 32000-2 7.5.7) into the objects it carries.
///
/// The stream begins with `/N` pairs of `object-number offset`, then the objects
/// themselves at `/First + offset`. The pairs are read rather than trusted against
/// `/N`: a producer that miscounts still wrote the pairs it wrote.
pub fn expand_object_stream(
    stream: &Object,
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) -> PdfResult<Vec<IndirectObject>> {
    let Object::Stream(dict_h, data) = stream else {
        return Err(PdfError::Parse {
            pos: 0,
            message: "object stream expansion needs a stream object".into(),
        });
    };
    let Some(dict) = arena.get_dict(*dict_h) else {
        return Err(PdfError::Arena("object stream has no dictionary".into()));
    };

    let raw = arena.get_stream_bytes(data).unwrap_or_default();
    let decoded = fepdf_model::filters::process_arena_filters(&raw, &dict, arena)?;

    let first = integer_entry(&dict, arena, "First")
        .ok_or_else(|| PdfError::Parse { pos: 0, message: "object stream has no /First".into() })?;
    let declared = integer_entry(&dict, arena, "N");

    let pairs = read_pairs(&decoded, first);
    if let Some(n) = declared
        && n != pairs.len()
    {
        decisions.push(Decision::repaired(
            "7.5.7",
            format!("/N says {n} objects but {} pairs are present", pairs.len()),
            "used the pairs actually written",
        ));
    }

    Ok(build_stream_objects(&decoded, first, &pairs, arena, decisions))
}

/// Parses each object a stream's pair table points at, recording what it cannot read.
fn build_stream_objects(
    decoded: &[u8],
    first: usize,
    pairs: &[(u32, usize)],
    arena: &PdfArena,
    decisions: &mut DecisionLog,
) -> Vec<IndirectObject> {
    let mut objects = Vec::with_capacity(pairs.len());
    for &(number, at) in pairs {
        let start = first.saturating_add(at);
        if start >= decoded.len() {
            decisions.push(Decision::violation(
                "7.5.7",
                format!("object {number} is listed at offset {at}, past the end of the stream"),
                "skipped it",
            ));
            continue;
        }
        let mut parser =
            Parser::new(Bytes::copy_from_slice(decoded.get(start..).unwrap_or_default()), arena);
        match parser.parse_object() {
            // 7.5.7: an object inside an object stream always has generation 0.
            Ok(object) => objects.push(IndirectObject { number, generation: 0, object }),
            Err(e) => decisions.push(Decision::violation(
                "7.5.7",
                format!("object {number} inside an object stream did not parse: {e}"),
                "skipped it",
            )),
        }
    }
    objects
}

/// Reads the `number offset` pairs preceding `first`.
fn read_pairs(decoded: &[u8], first: usize) -> Vec<(u32, usize)> {
    let head = decoded.get(..first).unwrap_or(decoded);
    let numbers: Vec<u64> = String::from_utf8_lossy(head)
        .split_ascii_whitespace()
        .filter_map(|t| t.parse().ok())
        .collect();
    numbers
        .as_chunks::<2>()
        .0
        .iter()
        .filter_map(|p| Some((u32::try_from(p[0]).ok()?, usize::try_from(p[1]).ok()?)))
        .collect()
}

/// Reads an integer entry from a dictionary.
fn integer_entry(
    dict: &BTreeMap<fepdf_model::handle::Handle<fepdf_model::object::PdfName>, Object>,
    arena: &PdfArena,
    key: &str,
) -> Option<usize> {
    match dict.get(&arena.name(key))? {
        Object::Integer(n) => usize::try_from(*n).ok(),
        _ => None,
    }
}

/// Reads the next token as an unsigned integer.
fn expect_unsigned(lexer: &mut Lexer, at: usize) -> PdfResult<i64> {
    match lexer.next_token()? {
        Token::Integer(n) if n >= 0 => Ok(n),
        other => Err(PdfError::Parse {
            pos: at,
            message: format!("expected an object number, found {other:?}").into(),
        }),
    }
}

/// Reads `bytes` at the byte level and hands back the raw document, what reading it
/// decided, and its catalogue.
///
/// **The preamble of every survey that takes a `&[u8]`.** `SignatureReport::survey` and
/// `survey_interactive` each carried these thirteen lines, ADR-0074's comment
/// included: one copy of the file rather than one copy of its tail per object inside
/// `parse_indirect_at`, then pass 0, then the catalogue. Without the unlock the report
/// describes the file's *ciphertext* — `samples/unicode_16.pdf` listed `/Lang` as a
/// 32-byte string, which is one AES block and an IV rather than a language tag.
///
/// # Errors
/// Fails when the file cannot be read or names no catalogue.
pub(crate) fn survey_document(
    bytes: &[u8],
) -> PdfResult<(RawDocument, fepdf_model::interpretation::DecisionLog, fepdf_model::access::Dict)> {
    // One copy of the file here, instead of one copy of its tail per object inside
    // `parse_indirect_at` (ADR-0074). These entry points take a `&[u8]` from a public
    // API; `Document::open` already holds a `Bytes` and passes it through untouched.
    let raw = load_document(&bytes::Bytes::copy_from_slice(bytes))?;
    let mut decisions = raw.decisions.clone();
    crate::decrypt::unlock_raw(&raw, crate::decrypt::Credentials::default(), &mut decisions)?;
    let arena = &raw.arena;
    let catalog = raw
        .trailer
        .and_then(|t| arena.get_dict(t))
        .and_then(|d| d.get(&arena.name("Root")).cloned())
        .and_then(|r| fepdf_model::access::dict_of(arena, &r))
        .ok_or_else(|| PdfError::Arena("the file names no catalogue".into()))?;
    Ok((raw, decisions, catalog))
}

/// Reads `bytes` and reports its catalogue ([`CatalogReport`]).
///
/// Pass 0 runs, as it does when a document is opened. Without it the report described
/// the file's *ciphertext*: `samples/unicode_16.pdf` listed `/Lang` as a 32-byte string,
/// which is one AES block and an IV, not a language tag.
///
/// # Errors
/// Fails when the file cannot be read, or names no catalogue to report.
pub fn survey_catalog(bytes: &[u8]) -> PdfResult<CatalogReport> {
    // One copy of the file here, instead of one copy of its tail per object inside
    // `parse_indirect_at` (ADR-0074).
    let raw = load_document(&bytes::Bytes::copy_from_slice(bytes))?;
    let mut decisions = raw.decisions.clone();
    crate::decrypt::unlock_raw(&raw, crate::decrypt::Credentials::default(), &mut decisions)?;
    CatalogReport::of_read(&raw.arena, raw.trailer, &decisions)
}

/// Reads `bytes` and reports what a reader could interact with ([`InteractiveReport`]).
///
/// # Errors
/// Fails when the file cannot be read or names no catalogue.
pub fn survey_interactive(bytes: &[u8]) -> PdfResult<InteractiveReport> {
    let (raw, decisions, catalog) = survey_document(bytes)?;
    Ok(InteractiveReport::of_read(&raw.arena, &catalog, &decisions))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(src: &[u8]) -> (IndirectObject, DecisionLog) {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        let obj = parse_indirect_at(&Bytes::copy_from_slice(src), 0, &arena, &mut log)
            .expect("should parse");
        (obj, log)
    }

    #[test]
    fn a_plain_object_carries_its_number_and_generation() {
        let (obj, log) = read(b"12 3 obj\n42\nendobj\n");
        assert_eq!(obj.number, 12);
        assert_eq!(obj.generation, 3);
        assert_eq!(obj.object, Object::Integer(42));
        assert!(log.is_conforming(), "a well-formed object needs no decisions");
    }

    #[test]
    fn a_stream_with_a_correct_length_is_read_without_comment() {
        let (obj, log) = read(b"1 0 obj\n<< /Length 5 >>\nstream\nHELLO\nendstream\nendobj\n");
        let Object::Stream(_, data) = obj.object else { panic!("expected a stream") };
        let SublimatedData::Raw(bytes) = data.as_ref() else { panic!("expected raw data") };
        assert_eq!(&bytes[..], b"HELLO");
        assert!(log.is_conforming());
    }

    #[test]
    fn a_wrong_length_is_repaired_and_recorded() {
        // The most common real-world non-conformance: /Length disagrees with the data.
        let (obj, log) = read(b"1 0 obj\n<< /Length 2 >>\nstream\nHELLO\nendstream\nendobj\n");
        let Object::Stream(_, data) = obj.object else { panic!("expected a stream") };
        let SublimatedData::Raw(bytes) = data.as_ref() else { panic!("expected raw data") };
        assert_eq!(&bytes[..], b"HELLO", "the scanned extent wins over a wrong /Length");
        assert_eq!(log.entries().len(), 1);
        assert!(log.entries()[0].found.contains("/Length 2"));
    }

    #[test]
    fn an_indirect_length_is_conforming_and_records_nothing() {
        // 7.3.8.2 permits `/Length N G R`, and producers use it precisely because the
        // length is not known when the dictionary is written. Scanning to `endstream`
        // is how such a stream is meant to be read on one pass, so there is nothing to
        // report: the file departed from nothing.
        //
        // This asserted the opposite until measured. All 31 streams in
        // `samples/constitution.pdf` carry an indirect /Length, so a conforming file reported
        // 31 departures and `DecisionLog::is_conforming` returned false for it. Every
        // one of those declared lengths agrees with the scan
        // (`examples/length_crosscheck.rs`).
        let (obj, log) = read(b"1 0 obj\n<< /Length 9 0 R >>\nstream\nHELLO\nendstream\nendobj\n");
        let Object::Stream(_, data) = obj.object else { panic!("expected a stream") };
        let SublimatedData::Raw(bytes) = data.as_ref() else { panic!("expected raw data") };
        assert_eq!(&bytes[..], b"HELLO");
        assert!(log.is_conforming(), "an indirect /Length is not a departure: {:?}", log.entries());
    }

    #[test]
    fn a_missing_length_is_a_repair_not_an_ambiguity() {
        // The same arm used to serve this case and the indirect one. /Length is
        // required, so its absence is wrong input whose intent is still recoverable —
        // which is a different thing from a conforming file the reader cannot resolve
        // in one pass.
        let (obj, log) =
            read(b"1 0 obj\n<< /Filter /FlateDecode >>\nstream\nHELLO\nendstream\nendobj\n");
        let Object::Stream(_, data) = obj.object else { panic!("expected a stream") };
        let SublimatedData::Raw(bytes) = data.as_ref() else { panic!("expected raw data") };
        assert_eq!(&bytes[..], b"HELLO");
        assert_eq!(log.entries().len(), 1);
        assert_eq!(log.entries()[0].severity, fepdf_model::interpretation::Severity::Repaired);
        assert!(log.entries()[0].found.contains("no /Length"));
    }

    #[test]
    fn a_lone_carriage_return_after_stream_is_accepted() {
        // 7.3.8.1 requires CRLF or LF; producers emit a bare CR and the intent is
        // unambiguous, so it is accepted.
        let (obj, _) = read(b"1 0 obj\n<< /Length 5 >>\nstream\rHELLO\nendstream\nendobj\n");
        let Object::Stream(_, data) = obj.object else { panic!("expected a stream") };
        let SublimatedData::Raw(bytes) = data.as_ref() else { panic!("expected raw data") };
        assert_eq!(&bytes[..], b"HELLO");
    }

    #[test]
    fn a_stream_with_no_endstream_and_no_length_is_a_violation() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        let src = b"1 0 obj\n<< /Foo 1 >>\nstream\nHELLO";
        let obj = parse_indirect_at(&Bytes::copy_from_slice(src), 0, &arena, &mut log)
            .expect("should still parse");
        let Object::Stream(..) = obj.object else { panic!("expected a stream") };
        assert_eq!(log.entries()[0].severity, fepdf_model::interpretation::Severity::Violation);
    }

    /// Builds an uncompressed `/Type /ObjStm` carrying `objects`.
    fn object_stream(arena: &PdfArena, objects: &[(u32, &str)], declared_n: Option<i64>) -> Object {
        let mut body = String::new();
        let mut pairs = String::new();
        for (number, text) in objects {
            pairs.push_str(&format!("{number} {} ", body.len()));
            body.push_str(text);
            body.push(' ');
        }
        let first = pairs.len();
        let data = format!("{pairs}{body}");

        let mut dict = BTreeMap::new();
        dict.insert(
            arena.name("Type"),
            Object::Name(arena.intern_name(fepdf_model::object::PdfName::new("ObjStm"))),
        );
        dict.insert(arena.name("First"), Object::Integer(first as i64));
        if let Some(n) = declared_n {
            dict.insert(arena.name("N"), Object::Integer(n));
        }
        let dict_h = arena.alloc_dict(dict);
        Object::Stream(
            dict_h,
            std::sync::Arc::new(SublimatedData::Raw(Bytes::from(data.into_bytes()))),
        )
    }

    #[test]
    fn an_object_stream_yields_the_objects_it_carries() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        let stream = object_stream(&arena, &[(4, "42"), (7, "true")], Some(2));

        let objects = expand_object_stream(&stream, &arena, &mut log).unwrap();
        assert_eq!(objects.len(), 2);
        assert_eq!(objects[0].number, 4);
        assert_eq!(objects[0].object, Object::Integer(42));
        assert_eq!(objects[1].number, 7);
        assert_eq!(objects[1].object, Object::Boolean(true));
        assert!(log.is_conforming());
    }

    #[test]
    fn objects_in_a_stream_have_generation_zero() {
        // 7.5.7: an object in an object stream always has generation 0, so a file
        // claiming otherwise cannot be honoured.
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        let stream = object_stream(&arena, &[(4, "1")], Some(1));
        let objects = expand_object_stream(&stream, &arena, &mut log).unwrap();
        assert_eq!(objects[0].generation, 0);
    }

    #[test]
    fn a_miscounted_n_is_repaired_towards_what_was_written() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        let stream = object_stream(&arena, &[(4, "42"), (7, "1")], Some(9));

        let objects = expand_object_stream(&stream, &arena, &mut log).unwrap();
        assert_eq!(objects.len(), 2, "the pairs actually present win over /N");
        assert_eq!(log.entries().len(), 1);
        assert!(log.entries()[0].found.contains("/N says 9"));
    }

    #[test]
    fn an_entry_pointing_past_the_stream_is_recorded_and_skipped() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        let mut dict = BTreeMap::new();
        dict.insert(arena.name("First"), Object::Integer(6));
        dict.insert(arena.name("N"), Object::Integer(1));
        let dict_h = arena.alloc_dict(dict);
        let stream = Object::Stream(
            dict_h,
            std::sync::Arc::new(SublimatedData::Raw(Bytes::from_static(b"4 900 42"))),
        );

        let objects = expand_object_stream(&stream, &arena, &mut log).unwrap();
        assert!(objects.is_empty());
        assert_eq!(log.entries()[0].severity, fepdf_model::interpretation::Severity::Violation);
    }

    #[test]
    fn a_stream_without_first_is_refused() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        let dict_h = arena.alloc_dict(BTreeMap::new());
        let stream = Object::Stream(
            dict_h,
            std::sync::Arc::new(SublimatedData::Raw(Bytes::from_static(b""))),
        );
        assert!(expand_object_stream(&stream, &arena, &mut log).is_err());
    }

    #[test]
    fn an_offset_past_the_end_is_refused() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        assert!(
            parse_indirect_at(
                &Bytes::copy_from_slice(b"1 0 obj\n1\nendobj"),
                900,
                &arena,
                &mut log
            )
            .is_err()
        );
    }

    #[test]
    fn a_non_object_at_the_offset_is_refused() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        assert!(
            parse_indirect_at(&Bytes::copy_from_slice(b"trailer\n<<>>"), 0, &arena, &mut log)
                .is_err()
        );
    }

    /// Builds a file whose second revision replaces object 2 and deletes object 3.
    ///
    /// Object 2 first lives in an object stream, which is what made the ordering bug
    /// possible: expanding the container after reading the newer direct object put the
    /// superseded version back.
    fn incrementally_updated() -> Vec<u8> {
        let mut out = Vec::new();
        let push = |out: &mut Vec<u8>, s: &str| out.extend_from_slice(s.as_bytes());

        push(&mut out, "%PDF-2.0\n");
        // Revision 1: an object stream carrying objects 2 and 3.
        let payload = "2 0 3 12 << /V (old) >> << /V (three) >>";
        let stm_at = out.len();
        push(
            &mut out,
            &format!(
                "4 0 obj\n<< /Type /ObjStm /N 2 /First 9 /Length {} >>\nstream\n{payload}\nendstream\nendobj\n",
                payload.len()
            ),
        );
        let first_xref = out.len();
        push(&mut out, "xref\n0 5\n0000000000 65535 f \n0000000000 65535 f \n");
        push(&mut out, "0000000000 00000 n \n0000000000 00000 n \n");
        push(&mut out, &format!("{stm_at:010} 00000 n \n"));
        push(&mut out, &format!("trailer\n<< /Size 5 >>\nstartxref\n{first_xref}\n%%EOF\n"));

        // Revision 2: object 2 rewritten in the file, object 3 freed.
        let new_two = out.len();
        push(&mut out, "2 0 obj\n<< /V (new) >>\nendobj\n");
        let second_xref = out.len();
        push(&mut out, "xref\n0 1\n0000000000 65535 f \n2 2\n");
        push(&mut out, &format!("{new_two:010} 00000 n \n0000000000 00001 f \n"));
        push(
            &mut out,
            &format!(
                "trailer\n<< /Size 5 /Prev {first_xref} >>\nstartxref\n{second_xref}\n%%EOF\n"
            ),
        );
        out
    }

    /// Reads `/V` from the object at `number`, if it is a dictionary holding one.
    fn value_of(arena: &PdfArena, number: u32) -> Option<String> {
        let Object::Dictionary(d) = arena.get_object(Handle::new(number))? else { return None };
        match arena.get_dict(d)?.get(&arena.name("V"))? {
            Object::String(b) => Some(String::from_utf8_lossy(b).into_owned()),
            _ => None,
        }
    }

    #[test]
    fn a_newer_revision_wins_over_the_object_stream_that_first_held_it() {
        let bytes = incrementally_updated();
        let doc = load_document(&Bytes::copy_from_slice(&bytes[..])).expect("the file should read");
        assert_eq!(value_of(&doc.arena, 2).as_deref(), Some("new"));
    }

    #[test]
    fn an_object_freed_by_a_later_revision_is_not_resurrected() {
        let bytes = incrementally_updated();
        let doc = load_document(&Bytes::copy_from_slice(&bytes[..])).expect("the file should read");
        assert!(matches!(doc.arena.get_object(Handle::new(3)), Some(Object::Null) | None));
    }

    #[test]
    fn an_object_handle_is_its_object_number() {
        let bytes = incrementally_updated();
        let doc = load_document(&Bytes::copy_from_slice(&bytes[..])).expect("the file should read");
        // Object 4 is the container; it stays addressable under its own number.
        assert!(matches!(doc.arena.get_object(Handle::new(4)), Some(Object::Stream(_, _))));
    }

    /// A file whose newest cross-reference cannot be read, with a page-tree-shaped object
    /// living inside a container.
    ///
    /// The shape of `target/external/pdf-differences/UnknownFilter-xrefstm.pdf`, small
    /// enough to reason about: object 4 is a `/Type /ObjStm` carrying objects 5 and 6;
    /// object 5 is *also* written directly and indexed by a section that reads; object 6
    /// is indexed only by the section that does not. So the file says both things at once
    /// — fill this hole, and do not touch that one.
    fn container_behind_an_unreadable_section() -> Vec<u8> {
        let mut out = Vec::new();
        let push = |out: &mut Vec<u8>, s: &str| out.extend_from_slice(s.as_bytes());
        push(&mut out, "%PDF-2.0\n");

        // The pair table is nine bytes: `5 0 6 24 `. Object 5 starts the body and object
        // 6 follows it 24 bytes later, one past the 23 the first dictionary occupies.
        let payload = "5 0 6 24 << /V (in container) >> << /V (only here) >>";
        let container_at = out.len();
        push(
            &mut out,
            &format!(
                "4 0 obj\n<< /Type /ObjStm /N 2 /First 9 /Length {} >>\nstream\n{payload}\nendstream\nendobj\n",
                payload.len()
            ),
        );
        let direct_five_at = out.len();
        push(&mut out, "5 0 obj\n<< /V (direct) >>\nendobj\n");

        // Section A, readable: two subsections, so it indexes the container and object 5's
        // direct copy and says **nothing at all** about object 6. The distinction is the
        // point — an `f` entry for 6 would be this section stating that the object does
        // not exist, and a container found by scanning may not contradict that.
        let section_a = out.len();
        push(&mut out, "xref\n0 1\n0000000000 65535 f \n4 2\n");
        push(&mut out, &format!("{container_at:010} 00000 n \n"));
        push(&mut out, &format!("{direct_five_at:010} 00000 n \n"));
        push(&mut out, "trailer\n<< /Size 8 >>\n");

        // Section B, newest and unreadable: a cross-reference stream whose filter no
        // codec will ever handle, exactly as the corpus file writes it.
        let section_b = out.len();
        push(
            &mut out,
            &format!(
                "7 0 obj\n<< /Type /XRef /Filter /XXXDecode /W [1 2 1] /Size 8 /Prev {section_a} /Length 4 >>\nstream\nabcd\nendstream\nendobj\n"
            ),
        );
        push(&mut out, &format!("startxref\n{section_b}\n%%EOF\n"));
        out
    }

    #[test]
    fn an_object_only_a_container_holds_is_recovered_when_the_section_is_not() {
        let bytes = container_behind_an_unreadable_section();
        let doc = load_document(&Bytes::copy_from_slice(&bytes[..])).expect("the file should read");
        // Object 6 is written nowhere in the bytes as `6 0 obj`, so the scan beside this
        // one cannot find it. Before the containers were expanded it stayed null, which
        // is how `UnknownFilter-xrefstm.pdf` came to report no pages.
        assert_eq!(value_of(&doc.arena, 6).as_deref(), Some("only here"));
    }

    #[test]
    fn a_recovered_container_does_not_override_a_section_that_was_read() {
        let bytes = container_behind_an_unreadable_section();
        let doc = load_document(&Bytes::copy_from_slice(&bytes[..])).expect("the file should read");
        // ADR-0006, in the recovery path: the readable section puts object 5 in the file,
        // and the container's older copy of it must not win. Adopting a container
        // wholesale rather than hole by hole would return "in container" here.
        assert_eq!(value_of(&doc.arena, 5).as_deref(), Some("direct"));
    }

    #[test]
    fn adopting_a_container_is_recorded_rather_than_done_quietly() {
        let bytes = container_behind_an_unreadable_section();
        let doc = load_document(&Bytes::copy_from_slice(&bytes[..])).expect("the file should read");
        let entries = doc.decisions.entries();
        let adopted = entries
            .iter()
            .find(|d| d.clause == "7.5.7")
            .expect("the file did not say it had recovered a compressed object");
        assert!(adopted.found.contains(": 1"), "the count is part of the report: {adopted:?}");
    }

    #[test]
    fn objstm_written_inside_somebody_elses_stream_is_not_mistaken_for_a_container() {
        // The container search is a byte search, so it matches this. Parsing is the check:
        // object 4 is a stream and its `/Type` is not `/ObjStm`, so nothing is adopted from
        // it and nothing is recorded — a false positive is not a defect to report.
        let mut bytes = container_behind_an_unreadable_section();
        let extra = "8 0 obj\n<< /Length 9 >>\nstream\n(/ObjStm)\nendstream\nendobj\n";
        let at = bytes.windows(9).position(|w| w == b"startxref").expect("has a startxref");
        bytes.splice(at..at, extra.bytes());
        let doc =
            load_document(&Bytes::copy_from_slice(&bytes[..])).expect("the file should still read");
        assert_eq!(value_of(&doc.arena, 6).as_deref(), Some("only here"));
        assert!(
            !doc.decisions
                .entries()
                .iter()
                .any(|d| d.found.contains("could not be read: ")
                    && d.found.contains("object stream 8")),
            "a /ObjStm inside a content stream was reported as a broken container"
        );
    }

    #[test]
    fn a_length_that_disagrees_with_endstream_is_repaired_and_recorded() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        // /Length says 3, but the data is five bytes.
        let bytes = b"1 0 obj\n<< /Length 3 >>\nstream\nabcde\nendstream\nendobj\n";
        let parsed = parse_indirect_at(&Bytes::copy_from_slice(&bytes[..]), 0, &arena, &mut log)
            .expect("parses");
        let Object::Stream(_, data) = parsed.object else { panic!("expected a stream") };
        let SublimatedData::Raw(payload) = data.as_ref() else { panic!("expected raw data") };
        assert_eq!(&payload[..], b"abcde");
        assert!(log.entries().iter().any(|d| d.clause == "7.3.8.2"));
    }

    #[test]
    fn a_length_consistent_with_endstream_is_believed_over_the_scan() {
        let arena = PdfArena::new();
        let mut log = DecisionLog::default();
        // The data ends in CR, so scanning back over the EOL would eat one real byte.
        let bytes = b"1 0 obj\n<< /Length 3 >>\nstream\nab\r\nendstream\nendobj\n";
        let parsed = parse_indirect_at(&Bytes::copy_from_slice(&bytes[..]), 0, &arena, &mut log)
            .expect("parses");
        let Object::Stream(_, data) = parsed.object else { panic!("expected a stream") };
        let SublimatedData::Raw(payload) = data.as_ref() else { panic!("expected raw data") };
        assert_eq!(&payload[..], b"ab\r");
        assert!(log.entries().is_empty(), "a consistent /Length needs no decision");
    }
}
