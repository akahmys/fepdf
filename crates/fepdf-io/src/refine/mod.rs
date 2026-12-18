//! Refinery 2.1 Concurrent Normalization Pipeline.
//!
//! This module implements the parallel refinement strategy,
//! where objects are refined using `rayon` before being sequentially
//! integrated into the `PdfArena`.

use fepdf_model::arena::PdfArena;
use fepdf_model::font::FontResource;
use fepdf_model::handle::Handle;
use fepdf_model::object::{Object, PdfName};

use bytes::Bytes;
use rayon::prelude::*;
use std::collections::BTreeMap;
use std::sync::Arc;

pub mod color;

use fepdf_model::object::refined::RefinedObject;

/// Runs the refinement passes across objects in parallel.
pub struct ParallelRefinery;

const UI_TEXT_FIELDS: &[&str] = &["Title", "Author", "Subject", "Keywords", "Creator", "Producer"];

/// Everything refinement needs besides the object itself, kept together so the
/// recursive walk stays within the argument limits.
pub struct RefineContext<'a> {
    /// The arena holding the objects being refined.
    pub arena: &'a PdfArena,
    /// Fonts already discovered, keyed by the handle of their dictionary.
    pub fonts: &'a BTreeMap<u32, Arc<FontResource>>,
    /// Per-stream font context, keyed by the stream's handle.
    pub contexts: &'a BTreeMap<u32, BTreeMap<String, Arc<FontResource>>>,
    /// Subsetted font programs to substitute, keyed by the stream's handle.
    pub distilled: &'a BTreeMap<Handle<Object>, Arc<Vec<u8>>>,
    /// How strictly color spaces and palettes are validated.
    pub color_policy: crate::ingest::ColorPolicy,
}

impl ParallelRefinery {
    /// Refines every object in the arena, returning the refined tree.
    pub fn refine_all(
        context: &RefineContext<'_>,
    ) -> Vec<(u32, RefinedObject, Vec<fepdf_model::interpretation::Decision>)> {
        (0..context.arena.object_count())
            .into_par_iter()
            .filter_map(|number| {
                let object = context.arena.get_object(Handle::new(number))?;
                if matches!(object, Object::Null) {
                    return None;
                }
                let mut issues = Vec::new();
                let refined = Self::refine_recursive(context, number, &object, 0, &mut issues);
                Some((number, refined, issues))
            })
            .collect()
    }

    fn refine_recursive(
        context: &RefineContext<'_>,
        number: u32,
        object: &Object,
        depth: usize,
        issues: &mut Vec<fepdf_model::interpretation::Decision>,
    ) -> RefinedObject {
        // Hardening: Recursion depth limit (ISO 32000-2 Clause 7.1)
        if depth > 128 {
            issues.push(fepdf_model::interpretation::Decision::violation(
                "7.3.10",
                format!("object {number} nests past the resolution limit"),
                "stopped resolving; the object is left unrefined",
            ));
            return RefinedObject::from_arena(context.arena, object, depth);
        }
        match object {
            Object::Dictionary(h) => Self::refine_dict(context, number, *h, depth, issues),
            Object::Stream(h, data) => {
                Self::refine_stream(context, number, *h, data, depth, issues)
            }
            other => RefinedObject::from_arena(context.arena, other, depth),
        }
    }

    fn refine_dict_entry(
        context: &RefineContext<'_>,
        number: u32,
        key: &PdfName,
        value: &Object,
        depth: usize,
        issues: &mut Vec<fepdf_model::interpretation::Decision>,
    ) -> RefinedObject {
        let is_text_field = matches!(
            key.as_str(),
            "Title" | "Author" | "Subject" | "Creator" | "Producer" | "Keywords"
        );
        match value {
            Object::String(s) if is_text_field => {
                RefinedObject::Text(fepdf_model::object::text::recover_string(s))
            }
            other => Self::refine_recursive(context, number, other, depth + 1, issues),
        }
    }

    fn normalize_ui_text_fields(refined_dict: &mut BTreeMap<PdfName, RefinedObject>) {
        for field in UI_TEXT_FIELDS {
            let field_key = PdfName::new(field);
            let recovered = match refined_dict.get(&field_key) {
                Some(RefinedObject::String(s) | RefinedObject::Hex(s)) => {
                    Some(fepdf_model::object::text::recover_string(s))
                }
                _ => None,
            };
            if let Some(val) = recovered {
                refined_dict.insert(field_key, RefinedObject::Text(val));
            }
        }
    }

    fn refine_dict(
        context: &RefineContext<'_>,
        number: u32,
        handle: Handle<BTreeMap<Handle<PdfName>, Object>>,
        depth: usize,
        issues: &mut Vec<fepdf_model::interpretation::Decision>,
    ) -> RefinedObject {
        let mut refined_dict = Self::refine_entries(context, number, handle, depth, issues);

        Self::normalize_ui_text_fields(&mut refined_dict);
        RefinedObject::Dictionary(refined_dict)
    }

    /// Refines every value of a dictionary, leaving its keys as written.
    fn refine_entries(
        context: &RefineContext<'_>,
        number: u32,
        handle: Handle<BTreeMap<Handle<PdfName>, Object>>,
        depth: usize,
        issues: &mut Vec<fepdf_model::interpretation::Decision>,
    ) -> BTreeMap<PdfName, RefinedObject> {
        let mut refined = BTreeMap::new();
        for (key, value) in context.arena.get_dict(handle).unwrap_or_default() {
            let Some(name) = context.arena.get_name(key) else { continue };
            let refined_value =
                Self::refine_dict_entry(context, number, &name, &value, depth, issues);
            refined.insert(name, refined_value);
        }
        color::refine_palette(&mut refined, context.color_policy, issues);
        refined
    }

    fn sublimate_stream_content_static(
        context: &RefineContext<'_>,
        number: u32,
        refined_dict: &BTreeMap<PdfName, RefinedObject>,
        content: &Bytes,
        issues: &mut Vec<fepdf_model::interpretation::Decision>,
    ) -> Option<RefinedObject> {
        let subtype = refined_dict.get(&PdfName::new("Subtype")).and_then(RefinedObject::as_str);
        let is_image = subtype == Some("Image");
        let is_form = subtype == Some("Form");
        let is_likely_content = (subtype.is_none() || is_form) && !is_image;

        if is_likely_content && let Some(fonts) = context.contexts.get(&number) {
            let mut sublimator = fepdf_model::object::sublimation::parser::Sublimator::new(fonts);
            let commands = sublimator.sublimate(content);
            issues.append(&mut sublimator.take_decisions());
            return Some(RefinedObject::Sublimated(
                refined_dict.clone(),
                fepdf_model::object::SublimatedData::Commands { items: commands },
            ));
        }
        None
    }

    fn refine_stream(
        context: &RefineContext<'_>,
        number: u32,
        handle: Handle<BTreeMap<Handle<PdfName>, Object>>,
        data: &Arc<fepdf_model::object::SublimatedData>,
        depth: usize,
        issues: &mut Vec<fepdf_model::interpretation::Decision>,
    ) -> RefinedObject {
        let mut refined_dict = Self::refine_entries(context, number, handle, depth + 1, issues);

        if let Some(distilled) = context.distilled.get(&Handle::new(number)) {
            refined_dict.remove(&PdfName::new("Filter"));
            refined_dict.remove(&PdfName::new("DecodeParms"));
            return RefinedObject::Stream(refined_dict, Bytes::copy_from_slice(distilled));
        }

        let fepdf_model::object::SublimatedData::Raw(raw) = data.as_ref() else {
            return RefinedObject::Sublimated(refined_dict, data.as_ref().clone());
        };

        let (content, was_decompressed) = decode_payload(context.arena, handle, raw, &refined_dict);
        if was_decompressed {
            refined_dict.remove(&PdfName::new("Filter"));
            refined_dict.remove(&PdfName::new("DecodeParms"));
        }

        Self::sublimate_stream_content_static(context, number, &refined_dict, &content, issues)
            .unwrap_or(RefinedObject::Stream(refined_dict, content))
    }
}

/// Decodes a stream's filters, except for images and font programs.
///
/// Those two are preserved exactly as written: re-encoding them loses fidelity that
/// nothing downstream needs, and font programs are handed to the shaper unchanged.
fn decode_payload(
    arena: &PdfArena,
    handle: Handle<BTreeMap<Handle<PdfName>, Object>>,
    raw: &Bytes,
    refined_dict: &BTreeMap<PdfName, RefinedObject>,
) -> (Bytes, bool) {
    let subtype = refined_dict.get(&PdfName::new("Subtype")).and_then(RefinedObject::as_str);
    let is_font = refined_dict.contains_key(&PdfName::new("Length1"))
        || refined_dict.contains_key(&PdfName::new("Length2"))
        || refined_dict.contains_key(&PdfName::new("Length3"));
    if subtype == Some("Image") || is_font {
        return (raw.clone(), false);
    }

    let Some(dict) = arena.get_dict(handle) else { return (raw.clone(), false) };
    arena.process_filters(raw, &dict).map_or((raw.clone(), false), |decoded| (decoded, true))
}
