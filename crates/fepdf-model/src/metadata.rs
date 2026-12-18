use crate::{Document, FromPdfObject, Handle, Object, PdfArena};
use std::collections::BTreeMap;

/// The `/Info` dictionary as an XMP packet, and the dates both are written in (7.9.4).
pub mod info_xmp;
/// What an XMP packet carries that the model does not write, kept across a rebuild.
pub mod xmp_carry;

/// Refined PDF Info Dictionary (ISO 32000-2:2020 Clause 14.3.3)
#[derive(Debug, Clone, FromPdfObject)]
#[pdf_dict(clause = "14.3.3")]
pub struct PdfInfo {
    #[pdf_key("Title")]
    /// `/Title`.
    pub title: Option<String>,
    #[pdf_key("Author")]
    /// `/Author`.
    pub author: Option<String>,
    #[pdf_key("Subject")]
    /// `/Subject`.
    pub subject: Option<String>,
    #[pdf_key("Keywords")]
    /// `/Keywords`.
    pub keywords: Option<String>,
    #[pdf_key("Creator")]
    /// `/Creator`: the application that authored the original.
    pub creator: Option<String>,
    #[pdf_key("Producer")]
    /// `/Producer`: the application that wrote the PDF.
    pub producer: Option<String>,
    #[pdf_key("CreationDate")]
    /// `/CreationDate`.
    pub creation_date: Option<String>,
    #[pdf_key("ModDate")]
    /// `/ModDate`.
    pub mod_date: Option<String>,
}

/// Basic document metadata.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct MetadataInfo {
    /// The document title.
    pub title: Option<String>,
    /// The document author.
    pub author: Option<String>,
    /// The document subject.
    pub subject: Option<String>,
    /// The document keywords.
    pub keywords: Option<String>,
    /// The application that created the original document.
    pub creator: Option<String>,
    /// The application that produced the PDF.
    pub producer: Option<String>,
    /// The date and time the document was created.
    pub creation_date: Option<String>,
    /// The date and time the document was last modified.
    pub mod_date: Option<String>,
    /// `dc:rights` — the copyright notice. XMP only: 14.3.3's `/Info` has no entry for
    /// it, and that clause deprecates `/Info` regardless.
    pub rights: Option<String>,
    /// `/Trapped` as `pdf:Trapped` spells it, `True` or `False`. `Unknown` is 14.3.3's
    /// default and is not carried, so a document that says it is the same as one that
    /// says nothing.
    pub trapped: Option<String>,
    /// The catalogue's `/Lang` (14.9.2.1): the natural language of the document's text.
    ///
    /// Not descriptive metadata, which is why `--strip` leaves it alone. A reader that
    /// does not know the language cannot pick a voice to read it in.
    pub language: Option<String>,
}

/// Reads the `/Info` dictionary (14.3.3).
fn read_info(doc: &Document) -> MetadataInfo {
    let arena = doc.arena();
    let mut info = MetadataInfo::default();
    if let Some(info_handle) = doc.info_handle()
        && let Some(obj) = arena.get_object(info_handle)
        && let Ok(pdf_info) = PdfInfo::from_pdf_object(obj, arena)
    {
        info.title = pdf_info.title;
        info.author = pdf_info.author;
        info.subject = pdf_info.subject;
        info.keywords = pdf_info.keywords;
        info.creator = pdf_info.creator;
        info.producer = pdf_info.producer;
        info.creation_date = pdf_info.creation_date;
        info.mod_date = pdf_info.mod_date;
        info.trapped = trapped_in(arena, trapped_entry(arena, info_handle));
    }
    info
}

/// The `/Info` dictionary's `/Trapped`, which `PdfInfo` does not model: it is a name, and
/// a boolean in files that predate 1.3's names.
fn trapped_entry(arena: &PdfArena, info: Handle<Object>) -> Option<Object> {
    let dict = arena.get_object(info)?.resolve(arena).as_dict_handle()?;
    arena.dict_entry(dict, arena.name("Trapped")).map(|v| v.resolve(arena))
}

/// `True` or `False` from a `/Trapped` value; `None` for `Unknown`, the default, or
/// anything else.
fn trapped_in(arena: &PdfArena, value: Option<Object>) -> Option<String> {
    let said = match value? {
        Object::Name(n) => arena.get_name_str(n)?,
        Object::Boolean(b) => if b { "True" } else { "False" }.to_string(),
        _ => return None,
    };
    matches!(said.as_str(), "True" | "False").then_some(said)
}

/// Reads the catalogue's own metadata stream (14.3.2), if it has one.
fn read_catalog_xmp(doc: &Document) -> Option<MetadataInfo> {
    let arena = doc.arena();
    let Object::Dictionary(catalog_handle) = arena.get_object(*doc.root_handle())? else {
        return None;
    };
    let metadata_obj = arena.get_dict(catalog_handle)?.get(&arena.name("Metadata"))?.clone();
    let xml_data = doc.decode_stream(&metadata_obj.resolve(arena)).ok()?;
    let xml_str = std::str::from_utf8(&xml_data).ok()?;
    let xml_doc = roxmltree::Document::parse(xml_str).ok()?;
    let mut info = MetadataInfo::default();
    apply_xmp_metadata(&xml_doc, &mut info);
    Some(info)
}

/// What an XMP packet says, without needing a whole document to ask.
///
/// `read_catalog_xmp` reaches the packet through a [`Document`], which the catalogue's
/// own reader cannot do — it has an arena and nothing else. The parsing is the same and
/// lives here, beside the reconciliation that consumes it.
///
/// `None` when the bytes are not valid UTF-8 or not valid XML. A damaged packet is a
/// fact about the file, not a reason to report that it has no metadata.
#[must_use]
pub fn read_xmp_packet(bytes: &[u8]) -> Option<MetadataInfo> {
    let xml_doc = roxmltree::Document::parse(std::str::from_utf8(bytes).ok()?).ok()?;
    let mut info = MetadataInfo::default();
    apply_xmp_metadata(&xml_doc, &mut info);
    Some(info)
}

/// Collects document metadata, preferring XMP over the `/Info` dictionary.
///
/// After [`settle`] has run at ingest the two agree, so this returns the same answer
/// whenever it is asked. It is the derivation, not the decision.
pub fn extract_metadata(doc: &Document) -> MetadataInfo {
    let mut info = read_info(doc);
    if let Some(xmp) = read_catalog_xmp(doc) {
        overlay(&mut info, xmp);
    }
    info
}

fn overlay(base: &mut MetadataInfo, top: MetadataInfo) {
    let fields: [(&mut Option<String>, Option<String>); 10] = [
        (&mut base.title, top.title),
        (&mut base.author, top.author),
        (&mut base.subject, top.subject),
        (&mut base.keywords, top.keywords),
        (&mut base.creator, top.creator),
        (&mut base.producer, top.producer),
        (&mut base.creation_date, top.creation_date),
        (&mut base.mod_date, top.mod_date),
        (&mut base.rights, top.rights),
        (&mut base.trapped, top.trapped),
    ];
    for (slot, value) in fields {
        if let Some(v) = value {
            *slot = Some(v);
        }
    }
}

/// `text`, a date in either spelling, as 7.9.4 writes one: `D:YYYYMMDDHHmmSSOHH'mm`,
/// stopping where the date stops being stated, or `None` if `text` is no date.
fn pdf_date(text: &str) -> Option<String> {
    let date = crate::metadata::info_xmp::parse_date_string(text)?;
    let mut out = format!("D:{:04}", date.year);
    for part in [date.month, date.day, date.hour, date.minute, date.second] {
        let Some(part) = part else { break };
        out.push_str(&format!("{part:02}"));
    }
    match date.timezone {
        Some(xmp_writer::Timezone::Utc) => out.push('Z'),
        Some(xmp_writer::Timezone::Local { hour, minute }) => {
            let sign = if hour < 0 || minute < 0 { '-' } else { '+' };
            out.push_str(&format!("{sign}{:02}'{:02}", hour.unsigned_abs(), minute.unsigned_abs()));
        }
        None => {}
    }
    Some(out)
}

/// The two spellings of a date are the same date.
///
/// `/Info` writes `D:20240620213357Z` and XMP writes `2024-06-20T21:33:57Z` for the
/// same instant, so comparing the strings reports a disagreement on almost every file
/// that carries both. What matters is whether they name the same moment.
fn same_date(a: &str, b: &str) -> bool {
    match (
        crate::metadata::info_xmp::parse_date_string(a),
        crate::metadata::info_xmp::parse_date_string(b),
    ) {
        (Some(x), Some(y)) => x == y,
        // Neither parses as a date, so fall back to what they say.
        _ => a == b,
    }
}

/// Settles a document's metadata into one state, at ingest.
///
/// 14.3.3 deprecates the `/Info` dictionary for everything but `CreationDate` and
/// `ModDate`, and directs document-level metadata to a metadata stream instead. So the
/// two can disagree, and a reader has to choose. This used to happen at save time and
/// in silence: `/Info` was read, then every XMP field overwrote it with no comparison.
/// `samples/fy05.pdf` says 2024-11-14 in `/Info` and 2024-11-08 in its packet, six days
/// apart, and nothing said so.
///
/// XMP wins, because 14.3.3 says that is where the value belongs. The disagreement is
/// recorded rather than swallowed, and the deprecated entries are moved out of `/Info`
/// so that later readings of this document find one answer instead of two.
pub fn settle(doc: &Document, decisions: &mut crate::interpretation::DecisionLog) -> MetadataInfo {
    let from_info = read_info(doc);
    let from_xmp = read_catalog_xmp(doc);
    if let Some(xmp) = &from_xmp {
        report_disagreement(&from_info, xmp, decisions);
    }
    let mut settled = from_info;
    if let Some(xmp) = from_xmp {
        overlay(&mut settled, xmp);
    }
    // Only once the stream holds the value may `/Info` give up its copy: a file whose
    // metadata is only in `/Info` — six of the nine corpus files — would otherwise lose
    // it, and if the write fails there is nowhere else for the entries to live. `doc`
    // here is the document as ingested, whose provenance is empty, so this packet makes
    // no claim about derivation; the save path writes that.
    if update_xmp_metadata(doc, &settled, None, Identity::Kept).is_ok() {
        migrate_deprecated_info(doc);
    }
    settled
}

fn report_disagreement(
    info: &MetadataInfo,
    xmp: &MetadataInfo,
    decisions: &mut crate::interpretation::DecisionLog,
) {
    let pairs: [(&str, &Option<String>, &Option<String>, bool); 9] = [
        ("Title", &info.title, &xmp.title, false),
        ("Author", &info.author, &xmp.author, false),
        ("Subject", &info.subject, &xmp.subject, false),
        ("Keywords", &info.keywords, &xmp.keywords, false),
        ("Creator", &info.creator, &xmp.creator, false),
        ("Producer", &info.producer, &xmp.producer, false),
        ("CreationDate", &info.creation_date, &xmp.creation_date, true),
        ("ModDate", &info.mod_date, &xmp.mod_date, true),
        ("Trapped", &info.trapped, &xmp.trapped, false),
    ];
    for (key, left, right, is_date) in pairs {
        let (Some(a), Some(b)) = (left, right) else { continue };
        if a == b || (is_date && same_date(a, b)) {
            continue;
        }
        decisions.push(crate::interpretation::Decision::ambiguity(
            "14.3.3",
            format!("/Info /{key} is {a:?} and the metadata stream says {b:?}"),
            "took the metadata stream, which 14.3.3 makes the place for document-level \
             metadata; the /Info value is not carried"
                .to_string(),
        ));
    }
}

/// Removes from `/Info` the entries 14.3.3 deprecates, once they are held elsewhere.
///
/// Not recorded as a `Decision`. Carrying them is deprecated, not non-conformant, and
/// moving them loses nothing — the value is in the metadata stream before this runs, and
/// `CreationDate` and `ModDate`, which 14.3.3 still allows, stay put. All nine corpus
/// files carry some, so recording it would put a line in every log and make the log a
/// constant rather than a signal (`ARCHITECTURE.md` §4.3). What *is* recorded is the
/// case where something is lost: `/Info` and the stream disagreeing, which is one file.
fn migrate_deprecated_info(doc: &Document) {
    const DEPRECATED: [&str; 7] =
        ["Title", "Author", "Subject", "Keywords", "Creator", "Producer", "Trapped"];
    let arena = doc.arena();
    let Some(info_handle) = doc.info_handle() else { return };
    let Some(Object::Dictionary(dh)) = arena.get_object(info_handle) else { return };
    let Some(mut dict) = arena.get_dict(dh) else { return };

    let mut moved = false;
    for key in DEPRECATED {
        moved |= dict.remove(&arena.name(key)).is_some();
    }
    if moved {
        arena.set_dict(dh, dict);
    }
}

/// The clock, in seconds since the Unix epoch, for a packet whose caller did not fix the
/// moment it speaks for. The one place the metadata path reads the time.
#[must_use]
pub fn seconds_now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Updates the document metadata in the arena, stamping the packet with `stamped_at`
/// (seconds since the Unix epoch).
pub fn update_document_metadata(
    doc: &crate::Document,
    info: &MetadataInfo,
    stamped_at: u64,
) -> crate::PdfResult<()> {
    let _arena = doc.arena();

    // 1. Update legacy Info dictionary (if it exists)
    update_legacy_info(doc, info)?;

    // 2. Update XMP Metadata in Catalog
    update_xmp_metadata(doc, info, None, Identity::New(stamped_at))?;

    // 3. The catalogue's own /Lang, which is not metadata about the document but a
    //    statement about its text (14.9.2.1), and so lives outside the XMP packet.
    if let Some(language) = &info.language {
        set_document_language(doc, language)?;
    }

    Ok(())
}

/// Sets the catalogue's `/Lang`.
///
/// # Errors
/// If the catalogue is not a dictionary.
fn set_document_language(doc: &crate::Document, language: &str) -> crate::PdfResult<()> {
    let arena = doc.arena();
    let Some(Object::Dictionary(dh)) = arena.get_object(*doc.root_handle()) else {
        return Err(crate::error::PdfError::violation("7.7.2", "Invalid Catalog"));
    };
    let mut dict = arena.get_dict(dh).unwrap_or_default();
    dict.insert(arena.name("Lang"), Object::Text(language.to_string()));
    arena.set_dict(dh, dict);
    Ok(())
}

fn update_legacy_info(doc: &crate::Document, info: &MetadataInfo) -> crate::PdfResult<()> {
    let arena = doc.arena();
    if let Some(info_handle) = doc.info_handle()
        && let Some(Object::Dictionary(dh)) = arena.get_object(info_handle)
    {
        let mut dict = arena.get_dict(dh).unwrap_or_default();
        // Remove deprecated keys in PDF 2.0
        dict.remove(&arena.name("Title"));
        dict.remove(&arena.name("Author"));
        dict.remove(&arena.name("Subject"));
        dict.remove(&arena.name("Keywords"));
        dict.remove(&arena.name("Creator"));
        dict.remove(&arena.name("Producer"));

        // The settled value is the metadata stream's spelling, `2024-11-08T09:05:36+09:00`,
        // and `/Info` takes 7.9.4's, `D:20241108090536+09'00`. Written as it was, every
        // save carried a date no reader of `/Info` parses (ROADMAP Y-F23).
        for (key, value) in [("CreationDate", &info.creation_date), ("ModDate", &info.mod_date)] {
            let Some(text) = value else { continue };
            match pdf_date(text) {
                Some(date) => {
                    dict.insert(arena.name(key), Object::String(bytes::Bytes::from(date)));
                }
                None => {
                    dict.remove(&arena.name(key));
                    doc.record(crate::interpretation::Decision::violation(
                        "7.9.4",
                        format!("/Info /{key} is {text:?}, which is no date"),
                        "left it out of /Info; the metadata stream keeps what it says",
                    ));
                }
            }
        }
        arena.set_dict(dh, dict);
    }
    Ok(())
}

/// States `description` — an `rdf:Description` — in the catalogue's packet, in place of
/// whatever the packet said under the names it holds: a standard's identification, or a
/// declaration of conformance. What else the packet says is kept.
///
/// # Errors
/// If the catalogue is not a dictionary.
pub fn state_in_packet(doc: &crate::Document, description: &str) -> crate::PdfResult<()> {
    update_xmp_metadata(doc, &extract_metadata(doc), Some(description), Identity::Kept)
}

/// Whose identity a rewritten packet states.
#[derive(Clone, Copy)]
enum Identity {
    /// The packet in place's: the document is still the file it was read from.
    Kept,
    /// A new document's, made by a save stamped at this moment (ADR-0012).
    New(u64),
}

/// The packet `info` renders to, with `stated` beside it and what the packet in place says
/// besides carried over — with the packet's identity too when `identity` keeps it.
fn rendered_packet(
    doc: &crate::Document,
    catalog: &BTreeMap<Handle<crate::object::PdfName>, Object>,
    info: &MetadataInfo,
    stated: Option<&str>,
    identity: Identity,
) -> String {
    let refined_map = build_refined_metadata_map(info);
    let mut raw_xmp = match identity {
        Identity::Kept => crate::metadata::info_xmp::info_to_xmp_kept(&refined_map),
        Identity::New(stamped_at) => crate::metadata::info_xmp::info_to_xmp_derived(
            &refined_map,
            &doc.provenance,
            stamped_at,
        ),
    };
    if let (Some(stated), Some(at)) = (stated, raw_xmp.rfind("</rdf:RDF>")) {
        raw_xmp.insert_str(at, stated);
    }
    // What the packet in place says that the generator does not write is kept.
    match (current_packet(doc, catalog), identity) {
        (Some(original), Identity::Kept) => {
            crate::metadata::xmp_carry::carry_identity(&original, raw_xmp)
        }
        (Some(original), Identity::New(_)) => crate::metadata::xmp_carry::carry(&original, raw_xmp),
        (None, _) => raw_xmp,
    }
}

/// Writes the catalogue's packet from `info`, with `stated` beside it, carrying what the
/// packet in place says besides.
fn update_xmp_metadata(
    doc: &crate::Document,
    info: &MetadataInfo,
    stated: Option<&str>,
    identity: Identity,
) -> crate::PdfResult<()> {
    let arena = doc.arena();
    let root_handle = *doc.root_handle();
    if let Some(Object::Dictionary(catalog_dh)) = arena.get_object(root_handle) {
        let mut catalog_dict = arena
            .get_dict(catalog_dh)
            .ok_or_else(|| crate::error::PdfError::internal("Invalid Catalog"))?;

        let raw_xmp = rendered_packet(doc, &catalog_dict, info, stated, identity);

        // Append 2KB space padding and replace the read-only flag end="r" with writable flag end="w"
        let trimmed = raw_xmp.trim_end();
        let suffix = "<?xpacket end=\"r\"?>";
        let xmp_str = if let Some(base) = trimmed.strip_suffix(suffix) {
            let mut padded = String::with_capacity(base.len() + 2048 + 32);
            padded.push_str(base);
            // Append 20 lines of 100-character spaces as padding (2000 spaces)
            for _ in 0..20 {
                padded.push_str("                                                                                                    \n");
            }
            padded.push_str("<?xpacket end=\"w\"?>");
            padded
        } else {
            raw_xmp
        };

        let xmp_refined = crate::metadata::info_xmp::create_metadata_stream(xmp_str);

        if let crate::object::refined::RefinedObject::Stream(dict, data) = xmp_refined {
            let metadata_handle = commit_metadata_stream(arena, dict, data);
            catalog_dict.insert(arena.name("Metadata"), Object::Reference(metadata_handle));
            arena.set_dict(catalog_dh, catalog_dict);
        }
    }
    Ok(())
}

/// The catalogue's metadata stream, as text.
fn current_packet(
    doc: &crate::Document,
    catalog: &BTreeMap<Handle<crate::object::PdfName>, Object>,
) -> Option<String> {
    let arena = doc.arena();
    let stream = catalog.get(&arena.name("Metadata"))?.resolve(arena);
    let bytes = doc.decode_stream(&stream).ok()?;
    String::from_utf8(bytes.to_vec()).ok()
}

/// The catalogue's metadata stream, as text, if it has one.
pub(crate) fn catalog_packet(doc: &crate::Document) -> Option<String> {
    let arena = doc.arena();
    let Some(Object::Dictionary(dh)) = arena.get_object(*doc.root_handle()) else { return None };
    current_packet(doc, &arena.get_dict(dh)?)
}

fn insert_text_if_present(
    map: &mut BTreeMap<crate::object::PdfName, crate::object::refined::RefinedObject>,
    key: &str,
    val: &Option<String>,
) {
    if let Some(v) = val {
        map.insert(
            crate::object::PdfName::new(key),
            crate::object::refined::RefinedObject::Text(v.clone()),
        );
    }
}

/// The document-information entries `info` carries, as the refined values
/// [`info_xmp::info_to_xmp_derived`] writes an XMP packet from.
#[must_use]
pub fn build_refined_metadata_map(
    info: &MetadataInfo,
) -> BTreeMap<crate::object::PdfName, crate::object::refined::RefinedObject> {
    let mut refined_map = BTreeMap::new();
    insert_text_if_present(&mut refined_map, "Title", &info.title);
    insert_text_if_present(&mut refined_map, "Author", &info.author);
    insert_text_if_present(&mut refined_map, "Subject", &info.subject);
    insert_text_if_present(&mut refined_map, "Keywords", &info.keywords);
    insert_text_if_present(&mut refined_map, "Creator", &info.creator);
    insert_text_if_present(&mut refined_map, "Producer", &info.producer);
    insert_text_if_present(&mut refined_map, "CreationDate", &info.creation_date);
    insert_text_if_present(&mut refined_map, "ModDate", &info.mod_date);
    insert_text_if_present(&mut refined_map, "Rights", &info.rights);
    insert_text_if_present(&mut refined_map, "Trapped", &info.trapped);
    refined_map
}

fn commit_metadata_stream(
    arena: &PdfArena,
    dict: BTreeMap<crate::object::PdfName, crate::object::refined::RefinedObject>,
    data: bytes::Bytes,
) -> Handle<Object> {
    let mut stream_dict = BTreeMap::new();
    for (k, v) in dict {
        if let crate::object::refined::RefinedObject::Name(n) = v {
            stream_dict.insert(arena.intern_name(k), Object::Name(arena.intern_name(n)));
        }
    }
    let sdh = arena.alloc_dict(stream_dict);
    arena.alloc_object(Object::Stream(
        sdh,
        std::sync::Arc::new(crate::object::SublimatedData::Raw(data)),
    ))
}

/// The RDF namespace, whose containers wrap almost every XMP value.
const RDF_LI: (&str, &str) = ("http://www.w3.org/1999/02/22-rdf-syntax-ns#", "li");

/// The text of an XMP property.
///
/// XMP wraps language alternatives and ordered values in `rdf:Alt`, `rdf:Seq` and
/// `rdf:Bag`, so `dc:title` is never a bare string — it is an `rdf:Alt` holding one
/// `rdf:li` per language. This used to take the first text node among the descendants,
/// which in a packet written with indentation is the newline and spaces between
/// `<dc:title>` and `<rdf:Alt>`. That is not nothing, so it overwrote the value read
/// from `/Info`, and `dc:title` and `dc:description` came out empty on every file whose
/// packet was indented — two of the nine corpus files lost their title on save.
/// Whitespace around a value is layout; a value that *is* whitespace is a value. The
/// two are told apart by the node, not the characters: a node with element children is
/// a container, and text between its children is the pretty-printer's. A leaf's text is
/// what the property says, even when every character of it is a space —
/// `samples/fy05.pdf` titles itself with one ideographic space, and dropping it would
/// make writing then reading the packet lose what it holds.
///
/// **A simple property may be an attribute of its `rdf:Description`** (XMP Part 1, 7.9.2.2),
/// and veraPDF's packets write `xmp:CreatorTool`, `pdf:Producer` and the dates that way.
/// Read only as elements, they were not read, and the rebuilt packet did not have them.
fn find_tag_text(doc: &roxmltree::Document, ns: &str, tag: &str) -> Option<String> {
    let Some(node) = doc.descendants().find(|n| n.has_tag_name((ns, tag))) else {
        return doc.descendants().find_map(|n| n.attribute((ns, tag))).map(str::to_string);
    };
    // A container yields its first item; a bare property yields its own text.
    let source = node.descendants().find(|n| n.has_tag_name(RDF_LI)).unwrap_or(node);
    let text: String = source.children().filter(|n| n.is_text()).filter_map(|n| n.text()).collect();
    let trimmed = text.trim();
    if !trimmed.is_empty() {
        return Some(trimmed.to_string());
    }
    let is_container = source.children().any(|n| n.is_element());
    (!is_container && !text.is_empty()).then_some(text)
}

fn apply_xmp_metadata(doc: &roxmltree::Document, info: &mut MetadataInfo) {
    let dc_ns = "http://purl.org/dc/elements/1.1/";
    let xmp_ns = "http://ns.adobe.com/xap/1.0/";
    let pdf_ns = "http://ns.adobe.com/pdf/1.3/";

    if let Some(text) = find_tag_text(doc, dc_ns, "title") {
        info.title = Some(text);
    }
    if let Some(node) = doc.descendants().find(|n| n.has_tag_name((dc_ns, "creator"))) {
        let creators: Vec<String> = node
            .descendants()
            .filter(|n| n.has_tag_name("li"))
            .filter_map(|li| li.text().map(|t| t.to_string()))
            .collect();
        if !creators.is_empty() {
            info.author = Some(creators.join(", "));
        }
    }
    if let Some(text) = find_tag_text(doc, dc_ns, "description") {
        info.subject = Some(text);
    }
    if let Some(text) = find_tag_text(doc, pdf_ns, "Keywords") {
        info.keywords = Some(text);
    }
    if let Some(text) = find_tag_text(doc, xmp_ns, "CreatorTool") {
        info.creator = Some(text);
    }
    if let Some(text) = find_tag_text(doc, pdf_ns, "Producer") {
        info.producer = Some(text);
    }
    if let Some(text) = find_tag_text(doc, xmp_ns, "CreateDate") {
        info.creation_date = Some(text);
    }
    if let Some(text) = find_tag_text(doc, xmp_ns, "ModifyDate") {
        info.mod_date = Some(text);
    }
    // Written from `rights` and never read back, so a file's notice was lost at ingest.
    if let Some(text) = find_tag_text(doc, dc_ns, "rights") {
        info.rights = Some(text);
    }
    if let Some(text) = find_tag_text(doc, pdf_ns, "Trapped") {
        info.trapped = matches!(text.as_str(), "True" | "False").then_some(text);
    }
}

/// What stripping the metadata streams removed.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StripReport {
    /// `/Metadata` entries removed, at the catalogue and on individual objects.
    pub entries: usize,
    /// Distinct streams those entries pointed at, which no longer have a referrer.
    pub streams: usize,
}

/// Removes every metadata stream the document carries (14.3.2).
///
/// `--strip` used to remove the catalogue's `/Metadata` and nothing else. On
/// `samples/fy05.pdf` that left 198 of the file's 199 metadata streams in place,
/// carrying a personal name in `dc:creator`, `xmpMM:History` with timestamps and
/// software agents, the names of the fonts used, and thumbnail images of the artwork.
/// A flag that says it strips descriptive metadata and removes one packet in 199 is the
/// shape ADR-0007 hid other flags for, made harder to notice by doing something.
///
/// Removing the entries is enough to remove the streams: the writer traces from the
/// catalogue, so a stream nothing refers to is not written. Measured on the corpus, no
/// XMP packet survives `--strip` in any of the nine files, before or after inflating
/// every stream in the output.
///
/// An earlier version of this also counted packets it believed were embedded inside
/// other streams' payloads and reported them as beyond reach. They were not: they were
/// metadata streams that omit the `/Type` "Table 347" requires, and they go with the
/// rest. The count was an artifact of classifying objects by a search of their first
/// 400 bytes, and it cost a decode of every stream in the file to compute.
pub fn strip_metadata_streams(
    doc: &Document,
    decisions: &mut crate::interpretation::DecisionLog,
) -> StripReport {
    let arena = doc.arena();
    let key = arena.name("Metadata");
    let mut targets = std::collections::BTreeSet::new();
    let mut report = StripReport::default();

    for dh in arena.all_dict_handles() {
        let Some(mut dict) = arena.get_dict(dh) else { continue };
        let Some(value) = dict.remove(&key) else { continue };
        arena.set_dict(dh, dict);
        report.entries += 1;
        if let Object::Reference(h) = value {
            targets.insert(h);
        }
    }
    report.streams = targets.len();
    if report.entries > 0 {
        decisions.push(crate::interpretation::Decision::repaired(
            "14.3.2",
            format!(
                "{} /Metadata entries pointed at {} metadata streams",
                report.entries, report.streams
            ),
            "removed every entry, at the catalogue and on individual objects; the streams              they named are left with no referrer and are not written"
                .to_string(),
        ));
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The spellings differ on every file that carries both, so comparing the strings
    /// would report a disagreement where there is none. Injecting a string comparison
    /// puts two false ambiguities on `samples/print_sample.pdf`, which has none.
    #[test]
    fn the_two_spellings_of_one_instant_are_not_a_disagreement() {
        assert!(same_date("D:20240620213357Z", "2024-06-20T21:33:57Z"));
        // And `/Info` is written in 7.9.4's spelling, whichever it was settled from.
        assert_eq!(
            pdf_date("2024-11-08T09:05:36+09:00").as_deref(),
            Some("D:20241108090536+09'00")
        );
        assert_eq!(
            pdf_date("2024-06-21T09:22:30-07:00").as_deref(),
            Some("D:20240621092230-07'00")
        );
        assert_eq!(pdf_date("2024-06-20T21:33:57Z").as_deref(), Some("D:20240620213357Z"));
        assert_eq!(pdf_date("D:20031003221948").as_deref(), Some("D:20031003221948"));
        assert_eq!(pdf_date("yesterday"), None);
        assert!(same_date("D:20241108090536+09'00'", "2024-11-08T09:05:36+09:00"));
        // fy05.pdf: six days apart, and a real disagreement.
        assert!(!same_date("D:20241114200008+09'00'", "2024-11-08T09:08:18+09:00"));
        // Neither parses, so the strings are all there is to go on.
        assert!(same_date("not a date", "not a date"));
        assert!(!same_date("not a date", "something else"));
    }

    /// XMP indents. `dc:title` is an `rdf:Alt` of `rdf:li`, so the first text node
    /// inside it is the whitespace before `<rdf:Alt>` — reading that and calling it the
    /// title emptied the title of every file whose packet was written with indentation.
    #[test]
    fn an_indented_language_alternative_yields_its_value_not_its_indentation() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"
            xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
            xmlns:dc="http://purl.org/dc/elements/1.1/">
          <rdf:RDF><rdf:Description>
            <dc:title>
               <rdf:Alt>
                  <rdf:li xml:lang="x-default">Intel 64 Manual</rdf:li>
               </rdf:Alt>
            </dc:title>
          </rdf:Description></rdf:RDF>
        </x:xmpmeta>"#;
        let doc = roxmltree::Document::parse(xml).expect("well formed");
        let dc = "http://purl.org/dc/elements/1.1/";
        assert_eq!(find_tag_text(&doc, dc, "title").as_deref(), Some("Intel 64 Manual"));
    }

    /// A leaf whose text is entirely whitespace is holding that whitespace as its
    /// value. `samples/fy05.pdf` titles itself with a single ideographic space, and
    /// once `/Info` has handed its copy over at ingest the packet is the only place it
    /// lives — so reading it back has to return what was written.
    #[test]
    fn a_whitespace_only_alternative_keeps_its_value() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"
            xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
            xmlns:dc="http://purl.org/dc/elements/1.1/">
          <rdf:RDF><rdf:Description>
            <dc:title><rdf:Alt><rdf:li xml:lang="x-default">   </rdf:li></rdf:Alt></dc:title>
          </rdf:Description></rdf:RDF>
        </x:xmpmeta>"#;
        let doc = roxmltree::Document::parse(xml).expect("well formed");
        let got = find_tag_text(&doc, "http://purl.org/dc/elements/1.1/", "title");
        assert_eq!(got.as_deref(), Some("   "));
    }

    /// A bare property still works: not every XMP value is wrapped in a container.
    #[test]
    fn a_bare_property_yields_its_own_text() {
        let xml = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"
            xmlns:pdf="http://ns.adobe.com/pdf/1.3/">
          <pdf:Producer>Acrobat Distiller 24.0</pdf:Producer>
        </x:xmpmeta>"#;
        let doc = roxmltree::Document::parse(xml).expect("well formed");
        let ns = "http://ns.adobe.com/pdf/1.3/";
        assert_eq!(find_tag_text(&doc, ns, "Producer").as_deref(), Some("Acrobat Distiller 24.0"));
    }

    #[test]
    fn test_metadata_info_default() {
        let info = MetadataInfo::default();
        assert!(info.title.is_none());
        assert!(info.author.is_none());
    }

    #[test]
    fn test_build_refined_metadata_map() {
        let info = MetadataInfo {
            title: Some("ISO 32000-2 Specification".to_string()),
            author: Some("ISO/TC 171".to_string()),
            ..Default::default()
        };
        let map = build_refined_metadata_map(&info);
        assert!(map.contains_key(&fepdf_model::object::PdfName::new("Title")));
        assert!(map.contains_key(&fepdf_model::object::PdfName::new("Author")));
    }
}
