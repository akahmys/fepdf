//! An object outside the arena, keyed by spelt-out names rather than handles.
//!
//! Refinement works on these in parallel, since an arena handle means nothing off the
//! thread that holds the arena; the metadata a save writes is built as one too. Each is
//! written back with [`commit_to_arena`].

use crate::arena::PdfArena;
use crate::handle::Handle;
use crate::object::{Object, PdfName};

use bytes::Bytes;
use std::collections::BTreeMap;

/// A thread-safe intermediate representation of a refined PDF object.
#[derive(Debug, Clone)]
pub enum RefinedObject {
    /// A boolean.
    Boolean(bool),
    /// An integer.
    Integer(i64),
    /// A real number.
    Real(f64),
    /// A literal string, still as bytes.
    String(Bytes),
    /// A hexadecimal string, still as bytes.
    Hex(Bytes),
    /// A string already decoded to UTF-8.
    Text(String),
    /// A name.
    Name(PdfName),
    /// An array, refined element-wise.
    Array(Vec<RefinedObject>),
    /// A dictionary, refined value-wise.
    Dictionary(BTreeMap<PdfName, RefinedObject>),
    /// A stream: its dictionary and its raw bytes.
    Stream(BTreeMap<PdfName, RefinedObject>, Bytes),
    /// A stream whose payload has already been sublimated.
    Sublimated(BTreeMap<PdfName, RefinedObject>, crate::object::SublimatedData),
    /// The null object.
    Null,
    /// An indirect reference into the arena.
    Reference(Handle<Object>),
}

impl RefinedObject {
    /// The name, if this is a name object.
    pub fn as_name(&self) -> Option<&PdfName> {
        match self {
            Self::Name(n) => Some(n),
            Self::Boolean(_)
            | Self::Integer(_)
            | Self::Real(_)
            | Self::String(_)
            | Self::Hex(_)
            | Self::Text(_)
            | Self::Array(_)
            | Self::Dictionary(_)
            | Self::Stream(..)
            | Self::Sublimated(..)
            | Self::Null
            | Self::Reference(_) => None,
        }
    }

    /// The text, if this object holds a decoded string.
    pub fn as_str(&self) -> Option<&str> {
        self.as_name().map(|n| n.as_str())
    }

    /// Converts an arena object to the refined representation, unchanged.
    ///
    /// References need no remapping: the reader places every object at the slot
    /// matching its number, so a `Handle` built from `n 0 R` already points at it.
    pub fn from_arena(arena: &PdfArena, object: &Object, depth: usize) -> Self {
        if depth > 128 {
            return Self::Null;
        }
        match object {
            Object::Boolean(b) => Self::Boolean(*b),
            Object::Integer(i) => Self::Integer(*i),
            Object::Real(f) => Self::Real(*f),
            Object::String(s) => Self::String(s.clone()),
            Object::Hex(s) => Self::Hex(s.clone()),
            Object::Text(s) => Self::Text(s.clone()),
            Object::Name(n) => arena.get_name(*n).map_or(Self::Null, Self::Name),
            Object::Reference(h) => Self::Reference(*h),
            Object::Null => Self::Null,
            Object::Array(h) => Self::Array(
                arena
                    .get_array(*h)
                    .unwrap_or_default()
                    .iter()
                    .map(|item| Self::from_arena(arena, item, depth + 1))
                    .collect(),
            ),
            Object::Dictionary(h) => Self::Dictionary(named_dict(arena, *h, depth)),
            Object::Stream(h, data) => match data.as_ref() {
                crate::object::SublimatedData::Raw(bytes) => {
                    Self::Stream(named_dict(arena, *h, depth), bytes.clone())
                }
                other @ (crate::object::SublimatedData::Commands { .. }
                | crate::object::SublimatedData::Image { .. }
                | crate::object::SublimatedData::Compressed { .. }) => {
                    Self::Sublimated(named_dict(arena, *h, depth), other.clone())
                }
            },
        }
    }
}

/// Converts a dictionary held in the arena into one keyed by spelt-out names.
fn named_dict(
    arena: &PdfArena,
    handle: Handle<BTreeMap<Handle<PdfName>, Object>>,
    depth: usize,
) -> BTreeMap<PdfName, RefinedObject> {
    let mut out = BTreeMap::new();
    for (key, value) in arena.get_dict(handle).unwrap_or_default() {
        let Some(name) = arena.get_name(key) else { continue };
        out.insert(name, RefinedObject::from_arena(arena, &value, depth + 1));
    }
    out
}

fn commit_stream_to_arena(
    arena: &PdfArena,
    dict: BTreeMap<PdfName, RefinedObject>,
    bytes: Bytes,
    depth: usize,
) -> Object {
    let committed_dict: BTreeMap<Handle<PdfName>, Object> = dict
        .into_iter()
        .map(|(k, v)| (arena.intern_name(k), commit_to_arena(arena, v, depth + 1)))
        .collect();
    // Sublimation Phase 1: Pre-decode Images or compress other large streams
    let is_image = committed_dict
        .get(&arena.name("Subtype"))
        .and_then(|o: &Object| o.resolve(arena).as_name())
        .and_then(|n: Handle<PdfName>| arena.get_name(n))
        .is_some_and(|n: PdfName| n.as_str() == "Image");

    let is_font = committed_dict.contains_key(&arena.name("Length1"))
        || committed_dict.contains_key(&arena.name("Length2"))
        || committed_dict.contains_key(&arena.name("Length3"));

    let sublimated = if is_image || is_font {
        // High-Fidelity Preservation (Phase 2 & 3):
        // Do NOT decode or re-compress images/fonts to internal format during refine.
        crate::object::SublimatedData::Raw(bytes)
    } else if bytes.len() > 4096 {
        let compressed = crate::filters::flate::deflate(&bytes).unwrap_or_else(|_| bytes.to_vec());
        crate::object::SublimatedData::Compressed { original_len: bytes.len(), data: compressed }
    } else {
        crate::object::SublimatedData::Raw(bytes)
    };

    let dh = arena.alloc_dict(committed_dict);
    Object::Stream(dh, std::sync::Arc::new(sublimated))
}

/// Writes a refined object back into the arena, allocating handles as needed.
pub fn commit_to_arena(arena: &PdfArena, refined: RefinedObject, depth: usize) -> Object {
    if depth > 64 {
        return Object::Null;
    } // Rule 6: Stack Safety

    match refined {
        RefinedObject::Boolean(b) => Object::Boolean(b),
        RefinedObject::Integer(i) => Object::Integer(i),
        RefinedObject::Real(f) => Object::Real(f),
        RefinedObject::String(s) => Object::String(s),
        RefinedObject::Hex(s) => Object::Hex(s),
        RefinedObject::Text(s) => Object::Text(s),
        RefinedObject::Name(n) => Object::Name(arena.intern_name(n)),
        RefinedObject::Reference(h) => Object::Reference(h),
        RefinedObject::Array(arr) => {
            let committed =
                arr.into_iter().map(|item| commit_to_arena(arena, item, depth + 1)).collect();
            Object::Array(arena.alloc_array(committed))
        }
        RefinedObject::Dictionary(dict) => {
            let committed = dict
                .into_iter()
                .map(|(k, v)| (arena.intern_name(k), commit_to_arena(arena, v, depth + 1)))
                .collect();
            Object::Dictionary(arena.alloc_dict(committed))
        }
        RefinedObject::Stream(dict, bytes) => commit_stream_to_arena(arena, dict, bytes, depth),
        RefinedObject::Sublimated(dict, data) => {
            let committed_dict: BTreeMap<Handle<PdfName>, Object> = dict
                .into_iter()
                .map(|(k, v)| (arena.intern_name(k), commit_to_arena(arena, v, depth + 1)))
                .collect();
            Object::Stream(arena.alloc_dict(committed_dict), std::sync::Arc::new(data))
        }
        RefinedObject::Null => Object::Null,
    }
}
