//! Flattening a page's annotations into its content (12.5.5, ROADMAP AD-2a).
//!
//! **Each annotation that shows is drawn where 12.5.5 places it, and every annotation on
//! the page goes.** A form XObject drawn by `Do` already applies its own `/Matrix` and
//! clips to its `/BBox` (8.10.1), so the `cm` before `Do` carries step 2 of 12.5.5's
//! algorithm alone ([`fepdf_model::annotation::appearance_box_to_rect`]) and `Do`
//! supplies `Matrix × A`. Putting the full `appearance_placement` in `cm` would apply
//! `/Matrix` twice whenever a form is turned or shifted.
//!
//! **A widget is flattened with its field's value.** If the document has not yet built
//! missing appearances (or `/NeedAppearances` is set), `drawn::give_missing` runs first
//! so no annotation or widget is flattened before its normal appearance shows what its
//! entries or `/V` say.

use fepdf_model::annotation::appearance_box_to_rect;
use fepdf_model::graphics::{Matrix, Rect};
use fepdf_model::interpretation::Decision;
use fepdf_model::optional_content::{Membership, OptionalContentState};
use fepdf_model::{DictHandle, Document, Handle, Object, PdfArena, PdfName, PdfResult};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

type Dict = BTreeMap<Handle<PdfName>, Object>;

/// Flattens every annotation on each of `pages` into the page's content stream.
///
/// Draws the normal appearance of each shown annotation and removes the page's
/// annotations and their places in the field and structure trees.
///
/// # Errors
/// Fails when a page is not there or its content stream cannot be rewritten.
pub fn apply_flatten(doc: &Document, pages: &[usize]) -> PdfResult<()> {
    super::drawn::give_missing(doc);
    let optional_content = OptionalContentState::read(doc);
    let mut gone = BTreeSet::new();
    for &page in pages {
        let annots = super::redact_annots::annotations_on(doc, page)?;
        if annots.is_empty() {
            continue;
        }
        let mut ops = String::new();
        for annot in &annots {
            if let Some(handle) = annot.as_reference() {
                gone.insert(handle);
            }
            let Some(dict_h) = annot.resolve(doc.arena()).as_dict_handle() else { continue };
            let Some(dict) = doc.arena().get_dict(dict_h) else { continue };
            if !is_shown(doc.arena(), &dict, &optional_content) {
                continue;
            }
            if let Some(op) = draw_appearance(doc, page, &dict)? {
                let _ = writeln!(ops, "{op}");
            }
        }
        if !ops.is_empty() {
            super::redact::paint_over(doc, page, &ops)?;
        }
        take_all_off(doc, page)?;
    }
    super::redact_annots::remove_handles(doc, gone)
}

/// Whether `dict` is shown on screen (12.5.3, Table 167): neither `Hidden` (bit 2) nor
/// `NoView` (bit 6), and not hidden by `/OC`.
fn is_shown(arena: &PdfArena, dict: &Dict, optional_content: &OptionalContentState) -> bool {
    let flags = dict.get(&arena.name("F")).and_then(|f| f.resolve(arena).as_integer()).unwrap_or(0);
    if flags & 0b10 != 0 || flags & 0b10_0000 != 0 {
        return false;
    }
    match dict.get(&arena.name("OC")) {
        Some(oc) => !matches!(optional_content.membership(arena, oc), Membership::Hidden),
        None => true,
    }
}

/// Registers `dict`'s normal appearance in `page`'s `/XObject` resources and returns the
/// `q … cm /Name Do Q` operator line that places it onto `/Rect`.
fn draw_appearance(doc: &Document, page: usize, dict: &Dict) -> PdfResult<Option<String>> {
    let arena = doc.arena();
    let Some((stream, a)) = normal_appearance(doc, dict) else { return Ok(None) };
    ensure_form_resources(arena, stream);
    let resources = super::target::Target::Page(page).resources(doc)?;
    let name = super::image_crop::name_in(doc, resources, stream);
    let [m0, m1, m2, m3, m4, m5] = a.0;
    Ok(Some(format!("q {m0} {m1} {m2} {m3} {m4} {m5} cm /{name} Do Q")))
}

/// The annotation's normal appearance stream and the outer matrix `A` that maps its
/// transformed appearance box onto `/Rect` (12.5.5).
fn normal_appearance(doc: &Document, dict: &Dict) -> Option<(Handle<Object>, Matrix)> {
    let arena = doc.arena();
    let ap = arena.get_dict(dict.get(&arena.name("AP"))?.resolve(arena).as_dict_handle()?)?;
    let normal = ap.get(&arena.name("N"))?;
    let stream = state_stream(doc, normal, dict)?;
    let stream_dict = arena.get_object(stream)?.as_dict_handle().and_then(|h| arena.get_dict(h))?;
    let &[b0, b1, b2, b3] = numbers(arena, stream_dict.get(&arena.name("BBox")), 4)?.as_slice()
    else {
        return None;
    };
    let matrix = match numbers(arena, stream_dict.get(&arena.name("Matrix")), 6).as_deref() {
        Some(&[m0, m1, m2, m3, m4, m5]) => Matrix::new(m0, m1, m2, m3, m4, m5),
        _ => Matrix::default(),
    };
    let &[r0, r1, r2, r3] = numbers(arena, dict.get(&arena.name("Rect")), 4)?.as_slice() else {
        return None;
    };
    let a = appearance_box_to_rect([b0, b1, b2, b3], matrix, &Rect::new(r0, r1, r2, r3));
    Some((stream, a))
}

/// Resolves `/N` to a stream handle: directly when `/N` is a stream, or by `/AS` when it
/// is a dictionary of states (12.5.5).
fn state_stream(doc: &Document, normal: &Object, annotation: &Dict) -> Option<Handle<Object>> {
    let arena = doc.arena();
    if let Some(handle) = normal.as_reference()
        && matches!(arena.get_object(handle), Some(Object::Stream(..)))
    {
        return Some(handle);
    }
    if let Object::Stream(..) = normal {
        return Some(arena.alloc_object(normal.clone()));
    }
    let states = arena.get_dict(normal.resolve(arena).as_dict_handle()?)?;
    if let Some(state) = annotation.get(&arena.name("AS")).and_then(|s| s.resolve(arena).as_name())
    {
        return states.get(&state).and_then(Object::as_reference);
    }
    if states.len() == 1 {
        doc.record(Decision::repaired(
            "12.5.5",
            "an annotation's /AP /N is a dictionary of states and it names none in /AS",
            "drew the only appearance it holds, since there was nothing to choose between",
        ));
        return states.values().next().and_then(Object::as_reference);
    }
    doc.record(Decision::violation(
        "12.5.5",
        format!("an annotation's /AP /N holds {} states and /AS names none", states.len()),
        "drew no appearance, because choosing one would be this engine's choice",
    ));
    None
}

/// Gives a form XObject an empty `/Resources` dictionary when it has none, as Table 93
/// requires in PDF 2.0.
fn ensure_form_resources(arena: &PdfArena, stream: Handle<Object>) {
    let Some(dict_h) = arena.get_object(stream).and_then(|o| o.as_dict_handle()) else { return };
    let mut dict: Dict = arena.get_dict(dict_h).unwrap_or_default();
    if let std::collections::btree_map::Entry::Vacant(e) = dict.entry(arena.name("Resources")) {
        e.insert(Object::Dictionary(arena.alloc_dict(Dict::new())));
        arena.set_dict(dict_h, dict);
    }
}

/// Removes `/Annots` from `page`, including any direct dictionary entries.
fn take_all_off(doc: &Document, page: usize) -> PdfResult<()> {
    let arena = doc.arena();
    let page_dh: DictHandle = doc.resolve_to_dict(doc.page_handle(page)?)?;
    let mut dict = arena.get_dict(page_dh).unwrap_or_default();
    if dict.remove(&arena.name("Annots")).is_some() {
        arena.set_dict(page_dh, dict);
    }
    Ok(())
}

/// Reads an array of `expected` numbers.
fn numbers(arena: &PdfArena, obj: Option<&Object>, expected: usize) -> Option<Vec<f64>> {
    let array = obj?.resolve(arena).as_array()?;
    let items = arena.get_array(array)?;
    if items.len() != expected {
        return None;
    }
    items.iter().map(|v| v.resolve(arena).as_f64()).collect()
}
