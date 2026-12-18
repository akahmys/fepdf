//! FDF files (12.7.8): read into an arena of their own, and written from one.
//!
//! **What an FDF file carries, and nothing about a document.** Reading gives back the
//! file's annotations, still in the file's arena, and its fields as values; writing takes
//! annotations already made into FDF annotations and a field tree. Choosing what to
//! export, and putting what was read onto a document, are operations, `fepdf_ops`' `fdf`
//! (ROADMAP AA-3, AA-3b, AF-6).

use crate::form_data::{FieldNode, Flags, Given, Incoming};
use fepdf_model::access::text_of;
use fepdf_model::interpretation::Decision;
use fepdf_model::{DictHandle, Handle, Object, PdfArena, PdfError, PdfName, PdfResult};
use std::collections::BTreeMap;

type Dict = BTreeMap<Handle<PdfName>, Object>;

/// What Table 246 keeps out of an FDF's `/Annots`.
pub const NOT_IN_FDF: &[&str] = &["Link", "Movie", "Widget", "PrinterMark", "Screen", "TrapNet"];

/// An annotation of a document chosen for export: its page, its place in that page's
/// `/Annots`, and the object it is.
pub struct Chosen {
    /// Its page, counted from 0.
    pub page: usize,
    /// Its place in that page's `/Annots`.
    pub index: usize,
    /// The annotation's object.
    pub handle: Handle<Object>,
}

/// An FDF file, read.
pub struct FdfFile {
    /// The file's objects.
    pub arena: PdfArena,
    /// `/Annots`, in the order the file lists them.
    pub annots: Vec<Handle<Object>>,
    /// `/Fields`, by fully qualified name: each that carries a value or a flag.
    pub fields: Vec<Incoming>,
    /// What reading it decided: what it carries that is not read.
    pub findings: Vec<Decision>,
}

/// Reads the FDF file `fdf`.
///
/// # Errors
/// When the file is not an FDF file with an `/FDF` dictionary, or its `/Encoding` names
/// one Table 246 does not.
pub fn read(fdf: &[u8]) -> PdfResult<FdfFile> {
    let raw = crate::reader::load_document(&bytes::Bytes::copy_from_slice(fdf))?;
    let catalog = catalog(&raw)?;
    let source = raw.arena;
    let fdf = source
        .dict_entry(catalog, source.name("FDF"))
        .and_then(|f| f.resolve(&source).as_dict_handle());
    let annots: Vec<Handle<Object>> = fdf
        .and_then(|f| source.dict_entry(f, source.name("Annots")))
        .and_then(|a| a.resolve(&source).as_array())
        .and_then(|a| source.get_array(a))
        .unwrap_or_default()
        .iter()
        .filter_map(Object::as_reference)
        .collect();
    let fields = fdf.map(|f| incoming_fields(&source, f)).transpose()?.unwrap_or_default();
    let findings = fdf.and_then(|f| embedded(&source, f)).into_iter().collect();
    Ok(FdfFile { arena: source, annots, fields, findings })
}

/// The catalogue of an FDF file: the trailer's `/Root`, or else the dictionary that holds
/// `/FDF`. 12.7.8.1 makes the cross-reference optional, and the trailer is found through
/// it, so a file without one is read by what its catalogue must contain.
fn catalog(raw: &crate::reader::RawDocument) -> PdfResult<DictHandle> {
    let arena = &raw.arena;
    let fdf = arena.name("FDF");
    let from_trailer = raw
        .trailer
        .and_then(|t| arena.dict_entry(t, arena.name("Root")))
        .and_then(|r| r.resolve(arena).as_dict_handle());
    from_trailer
        .filter(|d| arena.dict_entry(*d, fdf).is_some())
        .or_else(|| {
            arena.all_dict_handles().into_iter().find(|d| arena.dict_entry(*d, fdf).is_some())
        })
        .ok_or_else(|| {
            PdfError::refused("ImportFdf", "this is not an FDF file: no /FDF dictionary")
        })
}

/// Says that the FDF file's `/EmbeddedFDFs` (Table 245) are not read, and how many of
/// them are encrypted, which 2.0 deprecates (12.7.8.3.1; ROADMAP AB-9). An embedded FDF
/// file is not opened here, encrypted or not, so what it carries is left out — and said,
/// rather than left out unseen.
fn embedded(source: &PdfArena, fdf: DictHandle) -> Option<Decision> {
    let embedded = source
        .dict_entry(fdf, source.name("EmbeddedFDFs"))
        .and_then(|e| e.resolve(source).as_array())
        .and_then(|e| source.get_array(e))
        .unwrap_or_default();
    if embedded.is_empty() {
        return None;
    }
    let encrypted = embedded
        .iter()
        .filter(|spec| {
            use fepdf_model::access::entry;
            entry(source, spec, "EF")
                .and_then(|ef| entry(source, &ef, "F"))
                .and_then(|file| entry(source, &file, "EncryptionRevision"))
                .is_some()
        })
        .count();
    Some(Decision::violation(
        "12.7.8.3.1",
        format!(
            "the FDF file embeds {} FDF files in /EmbeddedFDFs, {encrypted} of them encrypted, \
             which 2.0 deprecates",
            embedded.len()
        ),
        "left them out of the import: this engine does not open an embedded FDF file",
    ))
}

/// An FDF file whose `/Annots` are `annots`, objects of `arena`, which each carry
/// `/Page` as Table 254 requires.
///
/// # Errors
/// When the file will not write.
pub fn write_annotations(arena: &PdfArena, annots: Vec<Object>) -> PdfResult<Vec<u8>> {
    let mut fdf = Dict::new();
    fdf.insert(arena.name("Annots"), Object::Array(arena.alloc_array(annots)));
    write_catalog(arena, fdf)
}

/// A form's values as an FDF file: `/Fields`, each a root field with its kids, a terminal
/// field's value in `/V` (12.7.8.3.2).
///
/// # Errors
/// When the file will not write.
pub fn write_fields(roots: &[FieldNode]) -> PdfResult<Vec<u8>> {
    let target = PdfArena::new();
    let fields: Vec<Object> = roots.iter().map(|node| field_object(node, &target, 0)).collect();
    let mut fdf = Dict::new();
    fdf.insert(target.name("Fields"), Object::Array(target.alloc_array(fields)));
    write_catalog(&target, fdf)
}

/// `fdf` as an FDF file's `/FDF` dictionary, under a catalogue that says the version.
fn write_catalog(arena: &PdfArena, fdf: Dict) -> PdfResult<Vec<u8>> {
    let mut catalog = Dict::new();
    catalog.insert(arena.name("FDF"), Object::Dictionary(arena.alloc_dict(fdf)));
    // The version of the specification it conforms to, which the header cannot say
    // (Table 245): this engine writes 2.0.
    catalog.insert(arena.name("Version"), Object::Name(arena.name("2.0")));
    let root = arena.alloc_object(Object::Dictionary(arena.alloc_dict(catalog)));
    let mut out = Vec::new();
    let mut writer = crate::PdfWriter::new(&mut out, arena);
    // A classic cross-reference table: 12.7.8.1 makes it optional, and FDF readers older
    // than object streams read this one.
    writer.set_pack_objects(false);
    writer.write_fdf_header()?;
    writer.finish(root, None)?;
    drop(writer);
    Ok(out)
}

/// A field as an FDF field dictionary.
///
/// Its kids are direct, which Table 249 allows, and go as deep as a field tree is read
/// (Rule 6).
fn field_object(node: &FieldNode, arena: &PdfArena, depth: usize) -> Object {
    let mut dict = Dict::new();
    dict.insert(arena.name("T"), Object::Text(node.name.clone()));
    match &node.value {
        Some(Given::Text(text)) => {
            dict.insert(arena.name("V"), Object::Text(text.clone()));
        }
        Some(Given::Name(state)) => {
            dict.insert(arena.name("V"), Object::Name(arena.name(state)));
        }
        Some(Given::Several(all)) => {
            let items = all.iter().map(|t| Object::Text(t.clone())).collect();
            dict.insert(arena.name("V"), Object::Array(arena.alloc_array(items)));
        }
        None => {}
    }
    if !node.kids.is_empty() && depth < 64 {
        let kids = node.kids.iter().map(|kid| field_object(kid, arena, depth + 1)).collect();
        dict.insert(arena.name("Kids"), Object::Array(arena.alloc_array(kids)));
    }
    Object::Dictionary(arena.alloc_dict(dict))
}

/// Entries of Table 249 this does not import.
const NOT_IMPORTED: [&str; 7] = ["AP", "APRef", "IF", "Opt", "A", "AA", "RV"];

/// The fields of the FDF dictionary `fdf`, by fully qualified name: each that carries a
/// value or a flag, read down `/Kids` as far as a field tree is read (Rule 6).
///
/// # Errors
/// Refused when `/Encoding` names one Table 246 does not: its names and values would be
/// read as the wrong characters.
fn incoming_fields(source: &PdfArena, fdf: DictHandle) -> PdfResult<Vec<Incoming>> {
    let encoding = source
        .dict_entry(fdf, source.name("Encoding"))
        .and_then(|e| e.as_name())
        .and_then(|e| source.get_name_str(e));
    let strings = Strings::declared(encoding.as_deref()).ok_or_else(|| {
        PdfError::refused(
            "ImportFdf",
            format!("its strings are in {encoding:?}, which Table 246 does not name"),
        )
    })?;
    let roots = source
        .dict_entry(fdf, source.name("Fields"))
        .and_then(|f| f.resolve(source).as_array())
        .and_then(|f| source.get_array(f))
        .unwrap_or_default();
    let mut found = Vec::new();
    let mut pending: Vec<(Object, Option<String>, usize)> =
        roots.into_iter().rev().map(|f| (f, None, 0)).collect();
    while let Some((field, parent, depth)) = pending.pop() {
        let Some(dict) = field.resolve(source).as_dict_handle() else { continue };
        let own =
            source.dict_entry(dict, source.name("T")).and_then(|t| fdf_text(source, &t, strings));
        let name = match (parent, own) {
            (Some(parent), Some(own)) => format!("{parent}.{own}"),
            (Some(parent), None) => parent,
            (None, Some(own)) => own,
            (None, None) => continue,
        };
        if let Some(field) = incoming_field(source, dict, &name, strings) {
            found.push(field);
        }
        let kids = source
            .dict_entry(dict, source.name("Kids"))
            .and_then(|k| k.resolve(source).as_array())
            .and_then(|k| source.get_array(k))
            .unwrap_or_default();
        if depth < 64 {
            pending.extend(kids.into_iter().rev().map(|k| (k, Some(name.clone()), depth + 1)));
        }
    }
    Ok(found)
}

/// One FDF field dictionary, where it carries a value or a flag.
fn incoming_field(
    source: &PdfArena,
    dict: DictHandle,
    name: &str,
    strings: Strings,
) -> Option<Incoming> {
    let integer =
        |key: &str| source.dict_entry(dict, source.name(key)).and_then(|v| v.as_integer());
    let flags = Flags {
        ff: integer("Ff"),
        set_ff: integer("SetFf"),
        clr_ff: integer("ClrFf"),
        f: integer("F"),
        set_f: integer("SetF"),
        clr_f: integer("ClrF"),
    };
    let value = source.dict_entry(dict, source.name("V")).map(|v| v.resolve(source)).and_then(
        |v| match v {
            Object::Name(n) => source.get_name_str(n).map(Given::Name),
            Object::Array(items) => Some(Given::Several(
                source
                    .get_array(items)?
                    .iter()
                    .filter_map(|i| fdf_text(source, i, strings))
                    .collect(),
            )),
            other => fdf_text(source, &other, strings).map(Given::Text),
        },
    );
    if value.is_none() && flags == Flags::default() {
        return None;
    }
    let unread = NOT_IMPORTED
        .iter()
        .filter(|key| source.dict_entry(dict, source.name(key)).is_some())
        .map(|key| format!("/{key}"))
        .collect();
    Some(Incoming { name: name.to_owned(), value, flags, unread })
}

/// How an FDF file's field names, values and options are decoded: its `/Encoding`
/// (Table 246), for every string that does not begin with U+FEFF.
#[derive(Debug, Clone, Copy)]
enum Strings {
    /// PDFDocEncoding, the default, or `utf_16`: a PDF text string either way.
    Pdf,
    /// `utf_8`.
    Utf8,
    /// `Shift_JIS`, `BigFive`, `GBK` or `UHC`, decoded as the WHATWG Encoding Standard
    /// decodes them — Shift_JIS with Windows' extensions, as Windows writes it, and UHC as
    /// the superset of EUC-KR that the standard calls EUC-KR.
    Legacy(&'static encoding_rs::Encoding),
}

impl Strings {
    /// The decoding `/Encoding` names; none where Table 246 does not name it.
    fn declared(name: Option<&str>) -> Option<Self> {
        Some(match name {
            None | Some("PDFDocEncoding" | "utf_16") => Self::Pdf,
            Some("utf_8") => Self::Utf8,
            Some("Shift_JIS") => Self::Legacy(encoding_rs::SHIFT_JIS),
            Some("BigFive") => Self::Legacy(encoding_rs::BIG5),
            Some("GBK") => Self::Legacy(encoding_rs::GBK),
            Some("UHC") => Self::Legacy(encoding_rs::EUC_KR),
            Some(_) => return None,
        })
    }
}

/// A string of an FDF file as text, decoded as `/Encoding` says, or as a PDF text string
/// where it begins with U+FEFF or the encoding is PDFDocEncoding. A string not valid in
/// its encoding is no text, rather than one with replacement characters in it.
fn fdf_text(source: &PdfArena, object: &Object, strings: Strings) -> Option<String> {
    let object = object.resolve(source);
    let bytes = match &object {
        Object::String(bytes) | Object::Hex(bytes) if !bytes.starts_with(&[0xFE, 0xFF]) => bytes,
        _ => return text_of(source, &object),
    };
    match strings {
        Strings::Pdf => text_of(source, &object),
        Strings::Utf8 => String::from_utf8(bytes.to_vec()).ok(),
        Strings::Legacy(encoding) => encoding
            .decode_without_bom_handling_and_without_replacement(bytes)
            .map(std::borrow::Cow::into_owned),
    }
}
