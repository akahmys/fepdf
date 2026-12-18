//! Dispatcher and domain modules for applying operations to documents.

/// Annotation, action, and decoration operation handlers.
pub mod annotations;
/// Building a field's appearance from its value (12.7.4.3).
pub mod appearance;
/// Marking tagged content as an artifact (14.8.2.2).
pub mod artifacts;
/// An annotation's appearance, drawn from its own entries (ADR-0119).
pub(crate) mod drawn;
pub use drawn::give_missing as give_missing_appearances;
/// Creating a form field, not only filling one (ADR-0087).
pub mod fields;
/// Flattening a page's annotations into its content (12.5.5, ROADMAP AD-2a).
pub mod flatten;
/// Putting a font program into a document.
pub mod font;
pub(crate) mod image_crop;
pub(crate) mod inline_images;
/// The annotation kinds made beyond the first (ROADMAP AA-4f).
pub(crate) mod kinds;
pub(crate) mod markup;
/// Portfolio, outline, layer, associated file, and metadata operation handlers.
pub mod metadata;
/// Page rotation, reordering, removal, and page label operation handlers.
pub mod page;
pub(crate) mod path_crop;
pub(crate) mod path_redact;
/// Pages made from pictures (ROADMAP AA-5).
pub mod pictures;
/// Radio buttons: a group's field, and a widget per button.
pub(crate) mod radio;
pub mod redact;
pub(crate) mod redact_annots;
pub(crate) mod redact_apply;
pub(crate) mod redact_forms;
pub(crate) mod redact_images;
pub(crate) mod redact_marks;
/// What a reviewer does to an annotation: removes, edits, answers, gives a state.
pub(crate) mod review;
/// Security, unencrypted wrapper, and public-key recipient operation handlers.
pub mod security;
/// Structure element and article thread operation handlers.
pub mod structure;
pub(crate) mod target;
pub mod text;
pub(crate) mod text_layer;
/// Pages made from plain text (ROADMAP AA-6).
pub mod typeset;
/// A new structure element round existing content (14.7.2).
pub mod wrap;
pub mod xobject;

use crate::operation::Operation;
use fepdf_model::{Document, PdfResult};

/// Applies an operation to the document: **all of it, or none of it** (ROADMAP Y-F12).
///
/// The document's arena is unsealed for the operation alone, and what it wrote is put
/// back if it fails ([`Document::change`]).
pub fn apply_operation(doc: &mut Document, op: Operation) -> PdfResult<()> {
    doc.change(|doc| dispatch(doc, op))
}

/// Routes `op` to the module that carries it out.
#[expect(
    clippy::too_many_lines,
    reason = "dispatcher: the vocabulary's one routing table, exhaustive by Rule 5"
)]
fn dispatch(doc: &mut Document, op: Operation) -> PdfResult<()> {
    //
    // Thirty-two arms, each a name and where it goes. It passed fifty when `ResizePages`
    // was added, and the fix is not to split it: half a table is half an answer to "what
    // can this engine do", and the halves would need a wildcard arm between them — which
    // Rule 5 forbids over a domain enum, and rightly, since that arm is where a variant
    // goes to be silently ignored.
    //
    // An edit can rewrite the object a resolved colour space was parsed from, and the
    // cache is keyed by that object's arena handle.
    doc.forget_color_spaces();
    match op {
        Operation::Rotate { pages, mode } => page::apply_rotate(doc, &pages, &mode),
        Operation::Reorder { from, to } => page::apply_reorder(doc, from, to),
        Operation::ReorderBatch { sources, target } => {
            page::apply_reorder_batch(doc, &sources, target).map(|_| ())
        }
        Operation::DuplicatePages(pages) => page::apply_duplicate_pages(doc, &pages),
        Operation::ResizePages(pages, to) => page::apply_resize_pages(doc, &pages, &to),
        Operation::InsertText { text, at, setting } => {
            typeset::apply_insert_text(doc, &text, at, &setting).map(|_| ())
        }
        Operation::InsertImages { images, at, sheet } => {
            pictures::apply_insert_images(doc, &images, at, sheet).map(|_| ())
        }
        Operation::InsertFrom { source, at } => {
            page::apply_insert_from(doc, &source, at).map(|_| ())
        }
        Operation::AddLtvInfo { certificates } => security::apply_add_ltv_info(doc, certificates),
        Operation::Retag => crate::remediation::retag(doc),
        Operation::RetagSelected { candidates } => {
            crate::remediation::retag_selected(doc, &candidates)
        }
        Operation::Upgrade { standard } => page::apply_upgrade(doc, standard),
        Operation::DeclareConformance { conforms_to } => {
            fepdf_model::declarations::declare(doc, &conforms_to)
        }
        Operation::RemovePages(pages) => page::apply_remove_pages(doc, &pages),
        Operation::SetPageLabels(labels) => page::apply_set_page_labels(doc, labels),
        Operation::UpdateStructElem(u) => structure::apply_update_struct(doc, u),
        Operation::DeleteStructElem { handle_index } => {
            structure::apply_delete_struct(doc, handle_index)
        }
        Operation::MoveStructElem(m) => structure::apply_move_struct(doc, m),
        Operation::UpdateArticleThreads(t) => structure::apply_update_article_threads(doc, t),
        Operation::AddUserProperties { target_handle, properties } => {
            structure::apply_add_user_properties(doc, target_handle, properties)
        }
        Operation::SetStructAttribute(a) => structure::apply_set_struct_attribute(doc, a),
        Operation::SetStructRefs { handle_index, targets } => {
            structure::apply_set_struct_refs(doc, handle_index, &targets)
        }
        Operation::WrapStructElem(w) => wrap::apply_wrap_struct(doc, w),
        Operation::MarkArtifact { page, mcid, kind, subtype } => {
            artifacts::apply_mark_artifact(doc, page, mcid, (kind.as_deref(), subtype.as_deref()))
        }
        Operation::AttachStructAssociatedFile { handle_index, file } => {
            structure::apply_attach_struct_file(doc, handle_index, file)
        }
        Operation::SetStructNamespace { handle_index, namespace } => {
            structure::apply_set_struct_namespace(doc, handle_index, &namespace)
        }
        Operation::MapStructType { namespace, from, to, to_namespace } => {
            structure::apply_map_struct_type(doc, &namespace, (&from, &to), to_namespace.as_deref())
        }
        Operation::CreatePortfolio(p) => metadata::apply_create_portfolio(doc, p),
        Operation::UpdateOutlines(o) => metadata::apply_update_outlines(doc, o),
        Operation::UpdateLayers(l) => metadata::apply_update_layers(doc, l),
        Operation::AttachAssociatedFile(f) => metadata::apply_attach_associated_file(doc, f),
        Operation::SetOutputIntent(i) => metadata::apply_set_output_intent(doc, i),
        Operation::SetPronunciationLexicon { lexicon_xml_bytes } => {
            metadata::apply_set_pronunciation_lexicon(doc, lexicon_xml_bytes)
        }
        Operation::AddPageDecoration { pages, text, position, layer } => {
            annotations::apply_add_page_decoration(doc, &pages, &text, &position, layer.as_deref())
        }
        Operation::ApplyBatesNumbering { pages, prefix, start_number, digits, position } => {
            annotations::apply_bates(doc, &pages, &prefix, start_number, digits, &position)
        }
        Operation::AddAnnotation(a) => annotations::apply_add_annotation(doc, a),
        Operation::RemoveAnnotation(at) => review::apply_remove(doc, at),
        Operation::ImportFdf { fdf } => crate::fdf::apply_import(doc, &fdf),
        Operation::ImportXfdf { xfdf } => crate::xfdf::apply_import(doc, &xfdf),
        Operation::EditAnnotation { at, contents, when } => {
            review::apply_edit(doc, at, &contents, when.as_deref())
        }
        Operation::ReplyToAnnotation { at, contents, by } => {
            review::apply_reply(doc, at, &contents, &by)
        }
        Operation::SetAnnotationState { at, state, by } => review::apply_state(doc, at, state, &by),
        Operation::EditRun { page, run, text: to } => text::apply_edit_run(doc, page, run, &to),
        Operation::SplitRun { page, run, after } => text::apply_split_run(doc, page, run, after),
        Operation::DeleteRun { page, run } => text::apply_delete_run(doc, page, run),
        Operation::MergeRuns { page, run } => text::apply_merge_runs(doc, page, run),
        Operation::MoveRun { page, run, to } => text::apply_move_run(doc, page, run, to),
        Operation::RemoveOutside { page, keep } => text::apply_remove_outside(doc, page, keep),
        Operation::Redact(redaction) => redact::apply_redact(doc, &redaction),
        Operation::ApplyRedactAnnotations(pages) => {
            let pages = page::pages_named(&pages, doc.page_count()?)?;
            redact_apply::apply_redact_annotations(doc, &pages)
        }
        Operation::Flatten(pages) => {
            let pages = page::pages_named(&pages, doc.page_count()?)?;
            flatten::apply_flatten(doc, &pages)
        }
        Operation::SplitPage { page, into } => page::apply_split_page(doc, page, &into),
        Operation::CombinePages(pages, onto) => page::apply_combine_pages(doc, &pages, &onto),
        Operation::AddFormField(field) => fields::apply_add_form_field(doc, &field),
        Operation::CropPages(pages, region) => {
            page::apply_crop_pages(doc, &pages, region.keep, region.outside)
        }
        Operation::SetMeasurementScale(s) => annotations::apply_set_measurement_scale(doc, s),
        Operation::SetFormFieldValue(f) => annotations::apply_set_form_field_value(doc, f),
        Operation::SetTabOrder { pages, order } => page::apply_set_tab_order(doc, &pages, order),
        Operation::AddTextLayer { page, items } => {
            text_layer::apply_add_text_layer(doc, page, &items)
        }
        Operation::EditXObject { page, object, edit } => {
            xobject::apply_edit_xobject(doc, page, object, &edit)
        }
        Operation::SetCalculationOrder(order) => fields::apply_set_calculation_order(doc, &order),
        Operation::SetOpenAction(a) => annotations::apply_set_open_action(doc, a),
        Operation::SetGeospatialAnchor(a) => annotations::apply_set_geospatial_anchor(doc, a),
        Operation::SetUnencryptedWrapper(w) => security::apply_set_unencrypted_wrapper(doc, w),
    }
}
