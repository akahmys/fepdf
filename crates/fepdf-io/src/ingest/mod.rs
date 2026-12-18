//! Ingestion: turning the objects the reader placed in an arena into a document.

use crate::reader::RawDocument;
use crate::refine::{ParallelRefinery, RefineContext};
use fepdf_model::Document;
use fepdf_model::arena::PdfArena;
use fepdf_model::error::PdfResult;
use fepdf_model::font::FontResource;
use fepdf_model::handle::DictHandle;
use fepdf_model::handle::Handle;
use fepdf_model::object::Object;
use std::collections::BTreeMap;
use std::sync::Arc;

/// What a file says that ISO 32000-2 deprecates or puts elsewhere, made 2.0's at load.
pub mod conform;
pub(crate) mod discovery;
/// A form XObject with no `/Resources`, given the ones it names from what draws it.
pub mod form_resources;
/// Dictionaries written in place where the reader needs an object, given one at load.
pub(crate) mod indirect;
pub use discovery::*;

/// Policy for color validation (ISO 32000-2 Clause 8.6).
///
/// Controls whether malformed colour space definitions (e.g. unknown names,
/// missing parameter dictionaries, or missing profile streams) are rejected
/// as violations (`Strict`) or repaired with standard fallbacks (`Relaxed`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorPolicy {
    /// Reject colour definitions that violate the specification.
    Strict,
    /// Accept malformed colour definitions, substituting a usable value.
    Relaxed,
}

/// Options for document ingestion.
#[derive(Clone)]
pub struct IngestionOptions {
    /// Run the refinement passes (Pass 2) during ingestion.
    pub active_refinement: bool,
    /// Settle `/Info` and the metadata stream into one state at ingest (ADR-0013).
    ///
    /// With this off the document keeps both, disagreements and all, and nothing is
    /// recorded about them — which is what every reading did before ADR-0013. Requires
    /// `active_refinement`, since settling runs after it.
    pub sublime_metadata: bool,
    /// How strictly colour definitions are validated.
    pub color_policy: ColorPolicy,
    /// Substitute bundled fonts when an embedded program fails to parse.
    pub force_fallback: bool,
    /// Password used to decrypt an encrypted document.
    pub password: Option<String>,
    /// The DER certificate and PKCS#8 private key a public-key encrypted document
    /// (7.6.5) was addressed to. A password will not open one of those, and this will
    /// not open a password-protected one; a document takes exactly one kind.
    pub recipient: Option<(Vec<u8>, Vec<u8>)>,
    /// A PKCS#12 (`.p12` / `.pfx`) identity and its password for a public-key encrypted
    /// document (7.6.5, ROADMAP AD-3).
    pub recipient_pkcs12: Option<(Vec<u8>, String)>,
    /// Invoked with progress messages during a long ingestion.
    pub progress_callback: Option<std::sync::Arc<dyn Fn(String) + Send + Sync>>,
}

impl std::fmt::Debug for IngestionOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("IngestionOptions")
            .field("active_refinement", &self.active_refinement)
            .field("sublime_metadata", &self.sublime_metadata)
            .field("color_policy", &self.color_policy)
            .field("force_fallback", &self.force_fallback)
            .field("password", &self.password.is_some())
            .field("recipient", &self.recipient.is_some())
            .field("recipient_pkcs12", &self.recipient_pkcs12.is_some())
            .field("progress_callback", &self.progress_callback.is_some())
            .finish()
    }
}

impl Default for IngestionOptions {
    fn default() -> Self {
        Self {
            active_refinement: true,
            sublime_metadata: true,
            color_policy: ColorPolicy::Strict,
            force_fallback: false,
            password: None,
            recipient: None,
            recipient_pkcs12: None,
            progress_callback: None,
        }
    }
}

/// Fonts resolved during ingestion, keyed by object number.
type FontCache = BTreeMap<u32, Arc<FontResource>>;
/// For each stream, the fonts its resource dictionary names.
type StreamContexts = BTreeMap<u32, BTreeMap<String, Arc<FontResource>>>;

/// Brings a source document into a [`PdfArena`].
pub struct Ingestor;

/// Result of a document ingestion.
pub struct IngestedDocument {
    /// The populated arena.
    pub arena: PdfArena,
    /// Handle of the document catalogue (`/Root`).
    pub root: Handle<Object>,
    /// Handle of the document information dictionary (`/Info`).
    pub info: Option<Handle<Object>>,
    /// Non-fatal problems encountered while ingesting.
    pub issues: Vec<fepdf_model::interpretation::Decision>,
    /// Fonts already resolved, keyed by object number.
    pub font_cache: BTreeMap<u32, Arc<FontResource>>,
    /// Description of the encryption that was in force, if any.
    pub security_method: String,
    /// Permission flags recovered from the encryption dictionary.
    pub permissions: Option<i32>,
    /// Which password authenticated, when the document was encrypted.
    pub access: Option<fepdf_syntax::security::Access>,
    /// What the source document was, for the output to record as its origin.
    pub provenance: fepdf_model::document::Provenance,
}

impl Ingestor {
    /// Ingests a document that the reader has already placed into an arena.
    ///
    fn execute_active_refinement_pass(
        temp_doc: &Document,
        handle_font_cache: &BTreeMap<u32, Arc<FontResource>>,
        stream_contexts: &BTreeMap<u32, BTreeMap<String, Arc<FontResource>>>,
        options: &IngestionOptions,
        decisions: &mut fepdf_model::interpretation::DecisionLog,
    ) {
        if options.active_refinement {
            let extra = Self::perform_active_refinement(
                temp_doc.arena(),
                handle_font_cache,
                stream_contexts,
                options.color_policy,
            );
            for issue in extra {
                decisions.push(issue);
            }
            if options.sublime_metadata {
                fepdf_model::metadata::settle(temp_doc, decisions);
            }
        }
    }

    /// Ingests a document that the reader has already placed into an arena.
    ///
    /// The remaining passes are:
    /// 1. **Pass 0 (Normalization)**: decrypts every object and drops `/Encrypt`.
    /// 2. **Pass 1.5 (Context Discovery)**: discovers fonts and maps them to streams.
    /// 3. **Pass 2 (Refinement)**: parallel normalisation of content and metadata.
    ///
    /// Pass 1 no longer exists. The reader writes each object into the slot matching
    /// its number, so there is nothing left to inhale or remap.
    pub fn ingest(
        raw: RawDocument,
        options: &IngestionOptions,
    ) -> fepdf_model::PdfResult<IngestedDocument> {
        let report = |msg: &str| {
            if let Some(c) = &options.progress_callback {
                c(msg.to_string());
            }
        };
        report("1/4: Decrypting and normalizing document...");
        let mut decisions = raw.decisions.clone();
        let identity = recipient_identity(options)?;
        let credentials = credentials(options, identity.as_ref());
        let security = crate::decrypt::unlock_raw(&raw, credentials, &mut decisions)?;

        refuse_if_locked_shut(&security, &raw)?;
        let provenance = capture_provenance(&raw.arena, raw.trailer);

        report("2/4: Mapping objects and loading structure...");
        let arena = raw.arena;
        let (root_handle, info_handle) =
            Self::resolve_root_info(&arena, raw.trailer, &mut decisions)?;
        let temp_doc = Document::new(arena.clone(), root_handle, info_handle);

        report("3/4: Discovering font resources and stream contexts...");
        let (handle_font_cache, stream_contexts) =
            Self::discover_contexts(&arena, &temp_doc, &mut decisions);

        report("4/4: Performing active refinement and layout optimization...");
        Self::execute_active_refinement_pass(
            &temp_doc,
            &handle_font_cache,
            &stream_contexts,
            options,
            &mut decisions,
        );
        let issues = decisions.into_entries();

        Ok(IngestedDocument {
            arena,
            root: root_handle,
            info: info_handle,
            issues,
            font_cache: handle_font_cache,
            security_method: security.method,
            permissions: security.permissions,
            access: security.access,
            provenance,
        })
    }

    /// Resolves every font and maps each stream to the resources it draws with.
    fn discover_contexts(
        arena: &PdfArena,
        temp_doc: &Document,
        decisions: &mut fepdf_model::interpretation::DecisionLog,
    ) -> (FontCache, StreamContexts) {
        indirect::lift_direct_nodes(arena, *temp_doc.root_handle(), decisions);
        lift_direct_fonts(arena);
        require_cid_to_gid_maps(arena, decisions);
        drop_procsets(arena, decisions);
        conform::conform_to_2_0(arena, decisions);
        let (font_indices, page_and_form_indices) = scan_ingested_objects(arena);
        let handle_font_cache = discover_fonts(arena, temp_doc, Some(&font_indices));

        for font in handle_font_cache.values() {
            for decision in &font.decisions {
                decisions.push(decision.clone());
            }
        }

        let global_font_registry = Self::build_global_font_registry(arena, &handle_font_cache);
        let mut stream_contexts =
            map_stream_contexts(arena, &handle_font_cache, Some(&page_and_form_indices));
        merge_global_fonts_into_contexts(&mut stream_contexts, &global_font_registry);
        (handle_font_cache, stream_contexts)
    }

    /// Finds the catalogue and the information dictionary.
    ///
    /// A file recovered by scanning has no trailer to ask, so the catalogue is found by
    /// looking for the object that declares itself one (7.7.2).
    fn resolve_root_info(
        arena: &PdfArena,
        trailer: Option<DictHandle>,
        decisions: &mut fepdf_model::interpretation::DecisionLog,
    ) -> fepdf_model::PdfResult<(Handle<Object>, Option<Handle<Object>>)> {
        let info = trailer.and_then(|t| trailer_reference(arena, t, "Info"));
        if let Some(root) = trailer.and_then(|t| trailer_reference(arena, t, "Root")) {
            return Ok((root, info));
        }
        let Some(root) = find_catalog(arena) else {
            decisions.push(fepdf_model::interpretation::Decision::violation(
                "7.7.2",
                "no /Root in the trailer and no /Type /Catalog object anywhere",
                "cannot open the file as a document; its objects are still readable",
            ));
            return Err(fepdf_model::PdfError::Ingestion {
                context: "Catalogue".into(),
                message: "the file has no document catalogue (ISO 7.7.2); \
                          it may be truncated before the trailer"
                    .into(),
            });
        };
        decisions.push(fepdf_model::interpretation::Decision::repaired(
            "7.7.2",
            "the trailer named no /Root",
            format!("used object {} , which declares /Type /Catalog", root.index()),
        ));
        Ok((root, info))
    }

    fn build_global_font_registry(
        arena: &PdfArena,
        handle_font_cache: &BTreeMap<u32, Arc<FontResource>>,
    ) -> BTreeMap<String, Arc<FontResource>> {
        let mut global_font_registry = BTreeMap::new();
        for (h_idx, font_res) in handle_font_cache {
            if let Some(_dict) = arena.get_dict(Handle::new(*h_idx)) {
                global_font_registry.insert(format!("obj_{h_idx}"), font_res.clone());
                let base_name = font_res.base_font.as_str();
                let is_subset = fepdf_font::subset::subset_tag(base_name).is_some();
                let is_component_cid = font_res.subtype.as_str() == "CIDFontType0"
                    || font_res.subtype.as_str() == "CIDFontType2";

                if !is_subset && !is_component_cid {
                    global_font_registry.insert(base_name.to_string(), font_res.clone());
                }
            }
        }
        global_font_registry
    }

    fn perform_active_refinement(
        arena: &PdfArena,
        handle_font_cache: &BTreeMap<u32, Arc<FontResource>>,
        stream_contexts: &BTreeMap<u32, BTreeMap<String, Arc<FontResource>>>,
        color_policy: ColorPolicy,
    ) -> Vec<fepdf_model::interpretation::Decision> {
        let distilled_fonts = BTreeMap::new();
        let context = RefineContext {
            arena,
            fonts: handle_font_cache,
            contexts: stream_contexts,
            distilled: &distilled_fonts,
            color_policy,
        };
        let refined_results = ParallelRefinery::refine_all(&context);

        let mut all_issues = Vec::new();
        for (number, refined, mut issues) in refined_results {
            let committed = fepdf_model::object::refined::commit_to_arena(arena, refined, 0);
            arena.set_object(Handle::new(number), committed);
            all_issues.append(&mut issues);
        }
        all_issues
    }
}

/// Refuses a document that was not unlocked and keeps its structure encrypted.
///
/// A document whose objects are packed holds its catalogue and page tree *inside* the
/// containers, so failing to unlock one leaves nothing to read at all — not even the
/// structure that `unlock`'s own decision promises is still readable. Saying so beats
/// the symptom the next step raises, which is "Object Handle(1) is not a dictionary":
/// that describes what broke, not why.
fn refuse_if_locked_shut(
    security: &crate::decrypt::Security,
    raw: &RawDocument,
) -> fepdf_model::PdfResult<()> {
    if security.access.is_none() && !raw.deferred_object_streams.is_empty() {
        return Err(fepdf_model::PdfError::Ingestion {
            context: "Encryption".into(),
            message: format!(
                "{} was not unlocked, and this document keeps its structure in object \
                 streams (7.5.7), so there is nothing to read without a key",
                security.method
            )
            .into(),
        });
    }
    Ok(())
}

/// The recipient identity, decoded here rather than carried in the options.
///
/// A malformed certificate is then reported when the document is opened, instead of
/// being silently carried as "no credential" into a report that says the file could not
/// be unlocked — which names the wrong problem.
fn recipient_identity(
    options: &IngestionOptions,
) -> fepdf_model::PdfResult<Option<fepdf_model::cms::RecipientIdentity>> {
    // Both given, the archive was used and the certificate and key ignored (AE-8g).
    if options.recipient_pkcs12.is_some() && options.recipient.is_some() {
        return Err(fepdf_model::PdfError::Ingestion {
            context: "Encryption".into(),
            message: "open with a PKCS#12 archive or with a certificate and key, not both".into(),
        });
    }
    if let Some((pfx, password)) = &options.recipient_pkcs12 {
        return Ok(Some(fepdf_model::cms::RecipientIdentity::from_pkcs12(pfx, password)?));
    }
    options
        .recipient
        .as_ref()
        .map(|(certificate, key)| fepdf_model::cms::RecipientIdentity::from_der(certificate, key))
        .transpose()
        .map_err(Into::into)
}

/// What to offer the document.
///
/// The empty password is the default because that is what every reader starts with: a
/// document whose user password is empty still has to be decrypted.
fn credentials<'a>(
    options: &'a IngestionOptions,
    recipient: Option<&'a fepdf_model::cms::RecipientIdentity>,
) -> crate::decrypt::Credentials<'a> {
    crate::decrypt::Credentials { password: options.password.as_deref().unwrap_or(""), recipient }
}

/// Reads the source's identity and how many signatures it carried.
///
/// `xmpMM:DocumentID` first, since it survives a producer's own edits; the trailer's
/// `/ID[0]` otherwise, which is what a file without XMP has to offer.
fn capture_provenance(
    arena: &PdfArena,
    trailer: Option<DictHandle>,
) -> fepdf_model::document::Provenance {
    let mut signatures = 0;
    // **Ask before copying.** This cloned every dictionary in the arena to read `/Type`
    // — 364,326 of the 1,882,351 `get_dict` calls opening `samples/intel_sdm.pdf`, and
    // every one of them discarded on the next line (ROADMAP W-A4).
    let type_key = arena.name("Type");
    if let Some(sig_val) = arena.get_name_by_str("Sig") {
        for handle in arena.all_dict_handles() {
            if arena.dict_entry(handle, type_key).and_then(|o| o.resolve(arena).as_name())
                == Some(sig_val)
            {
                signatures += 1;
            }
        }
    }

    let (source_id, original_id) = source_identity(arena, trailer);
    fepdf_model::document::Provenance { source_id, original_id, signatures }
}

/// The source's identity: its own id, and the root of the chain it belongs to.
///
/// The root is the source's `xmpMM:OriginalDocumentID` when it has one — it is already
/// part of a chain and the root propagates unchanged — and otherwise its own id,
/// because then the source *is* the root.
///
/// Writing the parent into both is what the first version did, and two saves were
/// enough to lose the beginning of the chain.
fn source_identity(
    arena: &PdfArena,
    trailer: Option<DictHandle>,
) -> (Option<String>, Option<String>) {
    let Some(trailer) = trailer else { return (None, None) };
    if let Some(xmp) = source_xmp(arena, trailer)
        && let Some(id) = between(&xmp, "<xmpMM:DocumentID>", "</xmpMM:DocumentID>")
    {
        let root = between(&xmp, "<xmpMM:OriginalDocumentID>", "</xmpMM:OriginalDocumentID>")
            .unwrap_or_else(|| id.clone());
        return (Some(id), Some(root));
    }
    let id = trailer_file_id(arena, trailer);
    (id.clone(), id)
}

/// The catalogue's metadata stream, as text.
fn source_xmp(arena: &PdfArena, trailer: DictHandle) -> Option<String> {
    let root = trailer_reference(arena, trailer, "Root")?;
    let Object::Dictionary(d) = arena.get_object(root)? else { return None };
    let catalog = arena.get_dict(d)?;
    let Object::Stream(_, payload) = catalog.get(&arena.name("Metadata"))?.resolve(arena) else {
        return None;
    };
    let bytes = arena.get_stream_bytes(&payload).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The trailer's `/ID[0]`, which is what a file without XMP has to offer.
fn trailer_file_id(arena: &PdfArena, trailer: DictHandle) -> Option<String> {
    let Object::Array(h) = arena.get_dict(trailer)?.get(&arena.name("ID")).cloned()? else {
        return None;
    };
    match arena.get_array(h)?.first()? {
        Object::String(b) | Object::Hex(b) => Some(b.iter().map(|x| format!("{x:02x}")).collect()),
        _ => None,
    }
}

fn between(haystack: &str, open: &str, close: &str) -> Option<String> {
    let start = haystack.find(open)? + open.len();
    let end = haystack[start..].find(close)? + start;
    Some(haystack[start..end].to_string())
}

/// An indirect reference held under `key` in the trailer.
fn trailer_reference(arena: &PdfArena, trailer: DictHandle, key: &str) -> Option<Handle<Object>> {
    match arena.get_dict(trailer)?.get(&arena.name(key))? {
        Object::Reference(h) => Some(*h),
        _ => None,
    }
}

/// The first object declaring `/Type /Catalog`, for files with no usable trailer.
fn find_catalog(arena: &PdfArena) -> Option<Handle<Object>> {
    let type_key = arena.name("Type");
    let catalog = arena.name("Catalog");
    for number in 0..arena.object_count() {
        let handle = Handle::new(number);
        let Some(Object::Dictionary(d)) = arena.get_object(handle) else { continue };
        if arena.get_dict(d)?.get(&type_key) == Some(&Object::Name(catalog)) {
            return Some(handle);
        }
    }
    None
}

fn scan_ingested_objects(arena: &PdfArena) -> (Vec<u32>, Vec<u32>) {
    let mut font_indices = Vec::new();
    let mut page_and_form_indices = Vec::new();

    let type_key = arena.name("Type");
    let font_val = arena.name("Font");
    let base_font_key = arena.name("BaseFont");
    let subtype_key = arena.name("Subtype");
    let page_val = arena.name("Page");
    let form_val = arena.name("Form");

    for i in 0..arena.object_count() {
        let obj_h = Handle::new(i);
        if let Some(Object::Dictionary(handle) | Object::Stream(handle, _)) =
            arena.get_object(obj_h)
        {
            // Two entries read, rather than the whole dictionary copied to read two —
            // 341,317 of the 1,882,351 `get_dict` calls opening `samples/intel_sdm.pdf`
            // (ROADMAP W-A4). `/Type` first, because a page needs no second look.
            let type_val_resolved =
                arena.dict_entry(handle, type_key).and_then(|o| o.resolve(arena).as_name());
            let subtype_val_resolved = if type_val_resolved == Some(page_val) {
                None
            } else {
                arena.dict_entry(handle, subtype_key).and_then(|o| o.resolve(arena).as_name())
            };

            if type_val_resolved == Some(page_val) || subtype_val_resolved == Some(form_val) {
                page_and_form_indices.push(i);
            }

            let is_font = if let Some(tv) = type_val_resolved {
                tv == font_val
            } else {
                // Only for a dictionary stating no `/Type`, which is the minority, so
                // two more entry reads are cheaper than the copy they replaced.
                arena.dict_entry(handle, base_font_key).is_some()
                    && arena.dict_entry(handle, subtype_key).is_some()
            };
            // A CIDFont is a Type 0 font's descendant and is read through it (9.7.4): loaded
            // as a font of its own as well, everything it decides was recorded twice — a
            // declined collection's `9.7.3` among them (ROADMAP AB-7).
            let descendant = subtype_val_resolved
                .and_then(|s| arena.get_name_str(s))
                .is_some_and(|s| s == "CIDFontType0" || s == "CIDFontType2");
            if is_font && !descendant {
                font_indices.push(i);
            }
        }
    }
    (font_indices, page_and_form_indices)
}

fn merge_global_fonts_into_contexts(
    stream_contexts: &mut BTreeMap<u32, BTreeMap<String, Arc<FontResource>>>,
    global_font_registry: &BTreeMap<String, Arc<FontResource>>,
) {
    for context in stream_contexts.values_mut() {
        for (name, res) in global_font_registry {
            if !context.contains_key(name) {
                context.insert(name.clone(), Arc::clone(res));
            }
        }
    }
}

/// Opens a document from its bytes: the reader (7.5), Pass 0 and Pass 2, and the model's
/// [`Document`] made of what they produce (`ARCHITECTURE.md` §4.4).
///
/// # Errors
/// Fails when the file cannot be read, cannot be decrypted with `options`' credentials, or
/// has no page tree to rebuild.
pub fn open(data: bytes::Bytes, options: &IngestionOptions) -> PdfResult<Document> {
    let raw = crate::reader::load_document(&data)?;
    let header_version = Some(raw.version.clone());
    let ingested = Ingestor::ingest(raw, options)?;
    let mut doc =
        Document::with_issues(ingested.arena, ingested.root, ingested.info, ingested.issues);
    doc.force_fallback = options.force_fallback;
    doc.security_method = ingested.security_method;
    doc.permissions = ingested.permissions;
    doc.access = ingested.access;
    doc.provenance = ingested.provenance;
    doc.header_version = header_version;

    // Populate font cache from ingestion
    {
        let mut cache = doc.font_cache.write();
        for (idx, res) in ingested.font_cache {
            cache.insert(Handle::new(idx), res);
        }
    }

    doc.load_system_fonts();
    doc.normalize_resources();
    doc.normalize_page_tree();
    doc.index_pages();
    doc.rebuild_page_tree_in_arena()?;
    require_page_resources(&doc);
    form_resources::give_forms_resources(&doc);
    Ok(doc)
}

/// [`open`], under the name a caller who means to repair a file gives it.
///
/// # Errors
/// As [`open`].
pub fn open_repair(data: bytes::Bytes, options: &IngestionOptions) -> PdfResult<Document> {
    // Recovery is not a separate mode: the reader scans for `N G obj` whenever the
    // cross-reference is unusable, and records the substitution as a `Decision`.
    // There is therefore nothing for a repair path to do that `open` does not
    // already do (ADR-0003). Kept as a distinct entry point because callers name
    // their intent with it.
    open(data, options)
}
