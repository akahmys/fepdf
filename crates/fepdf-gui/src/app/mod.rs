//! Central state container and egui UI dispatch loop for `fepdf-gui`.

pub mod icons;
mod layout;
mod modals;
mod page_ops;
pub use page_ops::{is_text_file, opening_dialog};
mod recovering;
mod side_panels;
mod status_bar;
pub mod theme;
mod view_controls;
mod view_panel;

use crate::interaction::{SelectionManager, TextSpan};
use crate::redaction::RedactionManager;
use crate::sidebar::{SidebarPanel, USTRegistry};
use crate::vello_egui::VelloRenderer;
use crate::view::{Act, PDFView, PageLayout};
use crate::worker::{WorkerRequest, WorkerResponse, run_worker};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use vello::Scene;

/// A document that opened encrypted, waiting for the password that unlocks it.
///
/// The bytes are kept rather than the path: a file the reader chose through a dialog may
/// not be re-openable by path, and reading it twice to answer one question is work the
/// worker already did.
pub struct LockedDocument {
    pub data: bytes::Bytes,
    pub name: Option<String>,
    /// The handler that locked it, as the engine names it — "Password Security (AES-256)".
    pub method: String,
    /// What the reader has typed, not yet tried.
    pub attempt: String,
    /// Whether a password has already been refused, which is a different thing to say.
    pub refused: bool,
}

/// How loudly the window has to say something.
///
/// **A success and a failure cannot share a type, because they did.** One
/// `error: Option<String>` carried both — a save reported through it, a tag creation
/// reported through it, and the reader saw the same red text over an emptied canvas
/// either way. The compiler now refuses to confuse them, which is the only kind of
/// enforcement this rule can have (`CODING.md` UI-3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// It worked.
    Done,
    /// It worked, and something about it is worth looking at.
    Check,
    /// It did not work.
    Failed,
}

/// One line the window owes the reader, and how loudly to say it.
///
/// **A key and a detail, not a sentence.** The worker thread has no locale and cannot
/// have one usefully — it is where the document is, not where the reader is — so it used
/// to format its own English: "Failed to load PDF: …", six times over, inside a window
/// that is otherwise entirely translated. The frame is a key the window resolves; the
/// detail is the part that has no translation, which is the engine's own sentence naming
/// an ISO clause.
pub struct Notice {
    /// How loudly.
    pub level: Level,
    /// The locale key of what to say, with `{}` where the detail goes.
    pub key: &'static str,
    /// What the engine said, when it said anything.
    pub detail: Option<String>,
}

impl Notice {
    /// It worked.
    pub const fn done(key: &'static str) -> Self {
        Self { level: Level::Done, key, detail: None }
    }

    /// It worked, and there is something to look at.
    pub const fn check(key: &'static str) -> Self {
        Self { level: Level::Check, key, detail: None }
    }

    /// It did not work.
    pub const fn failed(key: &'static str) -> Self {
        Self { level: Level::Failed, key, detail: None }
    }

    /// The same notice, carrying what the engine said about it.
    #[must_use]
    pub fn about(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    /// What to put on the bar, in the reader's language.
    pub fn say(&self, locale: &crate::locale::LocaleManager, lang: &str) -> String {
        let frame = locale.tr(lang, self.key);
        self.detail.as_ref().map_or_else(|| frame.clone(), |d| frame.replace("{}", d))
    }

    /// The colour this level is said in.
    pub fn colour(&self) -> egui::Color32 {
        match self.level {
            Level::Done => theme::colors::note::PASS,
            Level::Check => theme::colors::note::WARN,
            Level::Failed => theme::colors::note::FAIL,
        }
    }
}

pub struct FepdfApp {
    pub tx_worker: Sender<WorkerRequest>,
    pub rx_worker: Receiver<WorkerResponse>,
    /// Set while a document waits for its password; `None` the rest of the time.
    pub locked: Option<LockedDocument>,
    pub survey: crate::sidebar::what_it_does::Survey,
    pub tools: crate::document_tools::ToolState,
    /// Sessions a window left behind, offered back at start (ADR-0114).
    offers: recovering::Offers,

    pub total_pages: usize,
    pub page_layouts: Vec<PageLayout>,

    pub view: PDFView,
    /// The one line this window has to say, until the reader dismisses it.
    pub notice: Option<Notice>,
    pub pdf_name: Option<String>,

    pub vello_renderer: Option<VelloRenderer>,
    pub scenes: BTreeMap<usize, Arc<Scene>>,
    pub request_queue: BTreeSet<usize>,

    pub selection_manager: SelectionManager,
    pub page_spans: BTreeMap<usize, Vec<TextSpan>>,
    /// The runs of each page, which are what a text edit names.
    pub page_runs: BTreeMap<usize, Vec<crate::interaction::RunBox>>,
    /// The run the reader has named, as a page and a number on it.
    pub selected_run: Option<(usize, usize)>,
    /// The run being dragged to a new place, while one is.
    pub dragging_run: Option<crate::interaction::DraggingRun>,
    /// What the text runs drawer is holding between frames.
    pub text_runs_panel: crate::sidebar::text_runs::TextRunsPanel,
    /// The document's form, as the worker last read it.
    pub form: fepdf::FormFields,
    /// What the form drawer is holding between frames.
    pub form_panel: crate::sidebar::form::FormPanel,
    /// Every annotation in the document, as the engine reads them for review.
    pub comments: Vec<fepdf::comments::Comment>,
    pub comments_panel: crate::sidebar::comments::CommentsPanel,
    /// The name put on what the reader writes (`/T`). Empty until they type one, and then
    /// nothing is put (ADR-0116).
    pub author: String,
    /// The snapshot tool: whether it is on, the drag, and the resolution.
    pub snapshot_tool: crate::snapshot::SnapshotTool,
    /// The annotation tool: its pen, what the pen draws with, and the drag.
    pub annotate_tool: crate::annotate::AnnotateTool,
    /// Reading aloud: what is being read, and the synthesiser reading it.
    pub read_aloud: crate::read_aloud::ReadAloud,
    /// The compare drawer: the other document, and how the two differ.
    pub compare: crate::comparing::CompareState,
    /// The print drawer's form.
    pub print: crate::printing::PrintForm,

    pub ust_registry: USTRegistry,
    pub sidebar_panel: SidebarPanel,

    pub redaction_manager: RedactionManager,
    pub redaction_studio_panel: crate::redaction_studio::RedactionStudioPanel,
    pub show_export_wizard: bool,
    /// Whether the saved document is encrypted, and with what (7.6.4).
    ///
    /// **Empty is not the same as absent.** A `/U` password of "" is a real encryption
    /// with an empty user password, which is what most "encrypted" PDFs on the web are;
    /// this is `None` when the reader asked for no protection at all.
    pub export_password: Option<String>,
    /// `/O`, which restricts what a reader who has only the user password may do.
    pub export_owner_password: Option<String>,
    /// Certificates to encrypt to (7.6.5). `Some` when the reader chose that protection,
    /// even before they have picked one, so the choice and its contents are one field.
    pub export_recipients: Option<Vec<PathBuf>>,
    /// The permissions the reader took away, as `fepdf::permission_keywords` names them.
    /// Empty grants everything, which is what encrypting says on its own.
    pub export_denied: std::collections::BTreeSet<&'static str>,
    /// Take the descriptive metadata out of the output.
    pub export_strip: bool,
    pub export_compress: bool,
    pub export_linearize: bool,
    pub export_flatten: bool,
    pub export_burn_redactions: bool,
    /// What the redaction regions are filled with when written: an RGB colour, or `None`
    /// for no fill. Black until the reader picks another.
    pub export_redaction_fill: Option<[f32; 3]>,
    pub raw_texts: BTreeMap<usize, String>, // page_index -> raw extracted text

    // Digital Signature & Placement
    pub cert_path: Option<PathBuf>,
    pub key_path: Option<PathBuf>,
    pub signature_position: Option<(usize, egui::Rect)>, // (page_index, rect in PDF user space)
    pub is_placing_signature: bool,

    // CAD snappers & Inspector
    pub cad_snap_engine: crate::cad_canvas::CadSnapEngine,
    pub caliper_tool: crate::cad_canvas::CaliperTool,
    pub active_drawer: crate::sidebar::ActiveDrawer,

    // Selection management
    pub selected_pages: BTreeSet<usize>,
    pub last_selected_page: Option<usize>,
    pub clear_thumbnails_pending: bool,
    pub invalidated_thumbnails: BTreeSet<usize>,
    pub is_loading: bool,
    pub loading_message: String,
    pub show_reading_order: bool,
    /// Whether the view controls stay on screen rather than coming and going.
    pub controls_pinned: bool,
    pub show_command_palette: bool,
    pub command_palette_search: String,
    pub last_viewport_rect: Option<egui::Rect>,
    pub show_about_modal: bool,
    pub locale_mgr: crate::locale::LocaleManager,
    pub active_language: String,
    pub show_settings_modal: bool,
    pub doc_metadata: Option<fepdf::MetadataInfo>,
    pub doc_file_size: Option<usize>,
    pub doc_version: Option<String>,
    pub doc_security_method: Option<String>,
    pub doc_permissions: Option<i32>,
    pub doc_page_frames: Vec<crate::interaction::PageFrame>,
    pub doc_fonts: Vec<fepdf::FontSummary>,
    /// What to present for optional content (6.3.2.3), refreshed whenever a layer is
    /// toggled so the checkboxes show the state actually in force.
    pub layers: Vec<fepdf::LayerRow>,
    /// Reading decisions recorded by the engine while opening or repairing the document (6.3.2.3).
    pub doc_decisions: Vec<fepdf::Decision>,
    /// The bookmark tree, and the draft the reader is making of it (12.3.3).
    pub bookmarks: crate::sidebar::bookmarks::BookmarkPanel,
    /// Whether the extraction now running takes every page, and so takes the document.
    pub close_after_extract: bool,
    /// Whether there is an operation to take back, and one to put back.
    pub can_undo: bool,
    /// See [`Self::can_undo`].
    pub can_redo: bool,
    /// Whether the document differs from the file it was opened from.
    ///
    /// **Derived from the worker's journal rather than kept here.** A second count of
    /// what has been applied is a second thing to get wrong, and this one would be the
    /// copy that is not the document.
    pub edited: bool,
    /// Set while the window is asking whether to close with edits outstanding.
    pub confirming_close: bool,
    /// The locale key for whatever long thing is running, while it runs.
    ///
    /// **Set by the worker as well as by an undo.** It held only the history at first,
    /// which meant the one action that said it was working was the one that had needed
    /// saying least — a save and a `PDF/UA` audit both take longer and both said nothing
    /// (UI-7).
    pub busy: Option<&'static str>,
    /// Set once the reader has said to close anyway, so the guard lets the next request
    /// through.
    pub close_confirmed: bool,
    /// The plan driving this window, when one was given on the command line.
    pub capture: Option<crate::capture::Plan>,
    /// Visible pages the last frame left undrawn against the renderer's bin-data budget.
    ///
    /// **Not a `Decision`.** Every severity in that list describes the *document* — the
    /// sidebar would badge this one `規格違反 [ISO 32000-2]` — and nothing is wrong with a
    /// file that happens to have more pages on screen than one vello scene can hold. It is
    /// the engine's own limit, so it is reported as the engine's own state.
    pub pages_left_out: usize,
}

/// What the window is called, given the document it holds.
///
/// **The title was the literal `fepdf`**, set once when the viewport was built and never
/// touched again — so every window of this product said the same thing, and a reader with
/// three open had nothing but their contents to tell them apart. The file's name was on
/// the status bar, which is inside the window you are trying to identify.
///
/// A free function because a `ViewportCommand` cannot be read back: what the window ends
/// up displaying is the operating system's business, and the string handed over is the
/// only part of this that can be held to anything.
fn window_title(document: Option<&str>) -> String {
    match document {
        Some(name) if !name.trim().is_empty() => format!("{name} — fepdf"),
        // The product's own name, which is what a window with nothing open is.
        _ => "fepdf".to_string(),
    }
}

impl FepdfApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        // RR-15 Limit: GUI - App state creation and initialization
        let vello_renderer =
            cc.wgpu_render_state.as_ref().and_then(|rs| VelloRenderer::new(&rs.device));
        let (tx_req, rx_req) = channel();
        let (tx_res, rx_res) = channel();

        // Configure system fonts, icon font, and visual theme
        theme::configure_fonts_and_styles(&cc.egui_ctx);

        // `Cmd +`, `Cmd -` and `Cmd 0` belong to the document, not to egui's own interface
        // scaling. Left on, egui's default did **both** on every press: it stepped the
        // document zoom through `handle_zoom_shortcuts` and separately shrank the whole
        // interface by changing `pixels_per_point`, so the sidebar and the status bar
        // scaled with the page and a labelled 67% drew nothing like 67%.
        //
        // It also inflated the viewport measured in logical points, which is how one frame
        // came to report 1,960 visible pages of `intel_sdm.pdf` where the layout accounts
        // for 253 (ADR-0054). That figure was recorded as unexplained; this is the cause.
        cc.egui_ctx.options_mut(|o| o.zoom_with_keyboard = false);
        // eframe persists the interface scale, so a window shrunk by the old behaviour
        // would stay shrunk after the shortcut was taken away from it.
        cc.egui_ctx.set_zoom_factor(1.0);

        // Found before this window's own session exists, which it does not until the
        // first act: nothing this window writes can be offered back to it.
        let recovery_root = crate::recovery::root();
        let offers = recovering::Offers::at(recovery_root.as_deref());
        let session = recovery_root.map(|root| root.join(crate::recovery::session_name()));
        let egui_ctx = cc.egui_ctx.clone();
        std::thread::spawn(move || {
            run_worker(rx_req, tx_res, egui_ctx, session);
        });

        Self {
            tx_worker: tx_req,
            rx_worker: rx_res,
            total_pages: 0,
            page_layouts: Vec::new(),
            view: PDFView::new(),
            notice: None,
            pdf_name: None,
            vello_renderer,
            scenes: BTreeMap::new(),
            request_queue: BTreeSet::new(),
            selection_manager: SelectionManager::new(),
            page_spans: BTreeMap::new(),
            page_runs: BTreeMap::new(),
            selected_run: None,
            dragging_run: None,
            text_runs_panel: crate::sidebar::text_runs::TextRunsPanel::default(),
            form: fepdf::FormFields::default(),
            form_panel: crate::sidebar::form::FormPanel::default(),
            comments: Vec::new(),
            comments_panel: crate::sidebar::comments::CommentsPanel::default(),
            author: String::new(),
            snapshot_tool: crate::snapshot::SnapshotTool::default(),
            annotate_tool: crate::annotate::AnnotateTool::default(),
            read_aloud: crate::read_aloud::ReadAloud::default(),
            compare: crate::comparing::CompareState::default(),
            print: crate::printing::PrintForm::default(),
            ust_registry: USTRegistry::new(),
            sidebar_panel: SidebarPanel::new(),
            redaction_manager: RedactionManager::new(),
            redaction_studio_panel: crate::redaction_studio::RedactionStudioPanel::new(),
            show_export_wizard: false,
            export_password: None,
            export_owner_password: None,
            export_recipients: None,
            export_denied: std::collections::BTreeSet::new(),
            export_strip: false,
            export_compress: true,
            export_linearize: true,
            export_flatten: false,
            export_burn_redactions: true,
            export_redaction_fill: Some([0.0, 0.0, 0.0]),
            raw_texts: BTreeMap::new(),

            // Signature Defaults
            cert_path: None,
            key_path: None,
            signature_position: None,
            is_placing_signature: false,

            // CAD & Inspector Defaults
            cad_snap_engine: crate::cad_canvas::CadSnapEngine::new(),
            caliper_tool: crate::cad_canvas::CaliperTool::new(),
            active_drawer: crate::sidebar::ActiveDrawer::None,

            // Selection Defaults
            selected_pages: BTreeSet::new(),
            last_selected_page: None,
            clear_thumbnails_pending: false,
            invalidated_thumbnails: BTreeSet::new(),
            is_loading: false,
            loading_message: String::new(),
            can_undo: false,
            can_redo: false,
            edited: false,
            confirming_close: false,
            busy: None,
            close_confirmed: false,
            capture: None,
            show_reading_order: false,
            controls_pinned: false,
            show_command_palette: false,
            command_palette_search: String::new(),
            last_viewport_rect: None,
            show_about_modal: false,
            locale_mgr: crate::locale::LocaleManager::new(),
            active_language: "ja".to_string(),
            show_settings_modal: false,
            doc_metadata: None,
            doc_file_size: None,
            doc_version: None,
            doc_security_method: None,
            doc_permissions: None,
            doc_page_frames: Vec::new(),
            doc_fonts: Vec::new(),
            layers: Vec::new(),
            doc_decisions: Vec::new(),
            bookmarks: crate::sidebar::bookmarks::BookmarkPanel::new(),
            close_after_extract: false,
            pages_left_out: 0,
            locked: None,
            offers,
            survey: crate::sidebar::what_it_does::Survey::default(),
            tools: crate::document_tools::ToolState::default(),
        }
    }

    /// A document came back locked: the prompt goes up for it.
    ///
    /// Not an error: the file is fine and the reader has not been asked yet. `retried`
    /// says whether a password was already refused, which the prompt says differently.
    fn ask_for_password(
        &mut self,
        (data, name, method): (bytes::Bytes, Option<String>, String),
        retried: bool,
        ctx: &egui::Context,
    ) {
        self.is_loading = false;
        self.locked =
            Some(LockedDocument { data, name, method, attempt: String::new(), refused: retried });
        ctx.request_repaint();
    }

    fn process_worker_messages(&mut self, ctx: &egui::Context) {
        // RR-15 Limit: GUI - Handle asynchronous background messages
        while let Ok(msg) = self.rx_worker.try_recv() {
            match msg {
                WorkerResponse::NeedsPassword { data, name, method, retried } => {
                    self.ask_for_password((data, name, method), retried, ctx);
                }
                WorkerResponse::LoadingProgress { message } => {
                    self.loading_message = message;
                    ctx.request_repaint();
                }
                WorkerResponse::StructTreeChanged { root } => {
                    // The selection is kept only if the element it names is still there:
                    // ids are assigned by the walk, so the same number means a different
                    // element once the tree has changed shape.
                    self.ust_registry.root = root.map(|boxed| *boxed);
                    if let Some(id) = self.ust_registry.selected_node_id
                        && self.ust_registry.find_placement_by_id(id).is_none()
                    {
                        self.ust_registry.selected_node_id = None;
                    }
                }
                WorkerResponse::LayersChanged { layers } => {
                    // The page must be drawn again: a layer's state decides what the
                    // interpreter paints, and every cached scene predates the toggle.
                    self.layers = layers;
                    self.forget_the_pages();
                }
                WorkerResponse::PagesExtracted { path } => self.pages_extracted(&path, ctx),
                WorkerResponse::PagesChanged { page_frames } => {
                    self.total_pages = page_frames.len();
                    self.doc_page_frames = page_frames;
                    self.selected_pages.clear();
                    self.last_selected_page = None;
                    self.view.keep_page_inside(self.total_pages);
                    self.forget_the_pages();
                    self.clear_thumbnails_pending = true;
                    self.compute_layouts();
                    ctx.request_repaint();
                }
                WorkerResponse::OutlinesChanged { tree, report } => {
                    self.bookmarks.filed(*tree, report);
                }
                WorkerResponse::DocumentLoaded(loaded) => {
                    self.offers.answered();
                    let crate::worker::LoadedDocument {
                        name,
                        num_pages,
                        page_frames,
                        ust_root,
                        file_size,
                        version,
                        metadata,
                        security_method,
                        permissions,
                        fonts,
                        viewer_direction,
                        layers,
                        decisions,
                        outlines,
                    } = *loaded;
                    self.bookmarks.filed(outlines.0, outlines.1);
                    self.layers = layers;
                    self.doc_decisions = decisions;
                    if name.is_some() {
                        self.pdf_name = name;
                        self.name_the_window(ctx);
                    }
                    self.total_pages = num_pages;
                    self.forget_the_pages();
                    self.clear_thumbnails_pending = true;
                    if let Some(ref dir) = viewer_direction {
                        if dir.eq_ignore_ascii_case("R2L") {
                            self.view.binding_direction =
                                crate::view::BindingDirection::RightToLeft;
                        } else {
                            self.view.binding_direction =
                                crate::view::BindingDirection::LeftToRight;
                        }
                    } else {
                        self.view.binding_direction = crate::view::BindingDirection::LeftToRight;
                    }
                    self.doc_page_frames = page_frames;
                    // The first page, in the middle — the same landing a double-click on
                    // the bench gives, answered by the first layout that has a window to
                    // centre in.
                    self.view.open_page(0);
                    self.compute_layouts();

                    self.doc_file_size = Some(file_size);
                    self.doc_version = Some(version);
                    self.doc_metadata = Some(metadata);
                    self.doc_security_method = Some(security_method);
                    self.doc_permissions = permissions;
                    self.doc_fonts = fonts;

                    // Load parsed accessibility tag tree
                    self.ust_registry.root = ust_root;

                    // Kick off Matterhorn compliance audit asynchronously in the background
                    let _ = self.tx_worker.send(WorkerRequest::Audit);

                    self.is_loading = false;
                    self.busy = None;
                    ctx.request_repaint();
                }
                WorkerResponse::SnapshotTaken { pixels, width, height } => {
                    let size = [width as usize, height as usize];
                    ctx.copy_image(egui::ColorImage::from_rgba_unmultiplied(size, &pixels));
                    self.notice =
                        Some(Notice::done("snapshot_copied").about(format!("{width}×{height}")));
                    ctx.request_repaint();
                }
                WorkerResponse::FormChanged { form } => {
                    self.form = *form;
                    ctx.request_repaint();
                }
                WorkerResponse::CommentsChanged { comments } => {
                    self.comments = comments;
                    ctx.request_repaint();
                }
                WorkerResponse::PageRendered { index, scene, text, spans, runs, .. } => {
                    self.scenes.insert(index, scene);
                    self.request_queue.remove(&index);
                    self.invalidated_thumbnails.insert(index);

                    if let Some(text) = text {
                        self.raw_texts.insert(index, text);
                    }

                    if let Some(runs) = runs {
                        self.page_runs.insert(index, runs);
                    }
                    // A page extraction could not read has no spans, and nothing stands in
                    // for them: words laid onto an invented grid could be selected and
                    // redacted, and a reader cannot tell invented geometry from measured.
                    if let Some(spans) = spans {
                        self.page_spans.insert(index, spans);
                    }

                    ctx.request_repaint();
                }
                WorkerResponse::RedactionPreview { page, going } => {
                    self.redaction_manager.show_going(page, &going, ctx);
                }
                WorkerResponse::Found { search, found } => {
                    self.redaction_studio_panel.found(search, found);
                    ctx.request_repaint();
                }
                WorkerResponse::Busy { key } => {
                    self.busy = Some(key);
                    ctx.request_repaint();
                }
                WorkerResponse::Idle => {
                    self.busy = None;
                    ctx.request_repaint();
                }
                WorkerResponse::HistoryChanged { can_undo, can_redo, edited } => {
                    self.can_undo = can_undo;
                    self.can_redo = can_redo;
                    self.edited = edited;
                    ctx.request_repaint();
                }
                WorkerResponse::AuditFindings { findings } => {
                    self.ust_registry.audit_findings = findings;
                    ctx.request_repaint();
                }
                WorkerResponse::AuditScope { checked, left_to_a_person, in_protocol } => {
                    self.ust_registry.audit_checked = checked;
                    self.ust_registry.audit_left_to_a_person = left_to_a_person;
                    self.ust_registry.audit_in_protocol = in_protocol;
                    ctx.request_repaint();
                }
                WorkerResponse::Reading { reading } => self.reading_arrived(*reading, ctx),
                WorkerResponse::Compared { comparison, why } => self.compared(comparison, why),
                WorkerResponse::Printed { notice } => {
                    self.print.waiting = false;
                    self.notice = Some(notice);
                }
                WorkerResponse::Scales { page, scales, user_unit } => {
                    self.caliper_tool.scales_arrived(page, scales, user_unit);
                }
                WorkerResponse::Surveyed { actions, coverage, signatures } => {
                    self.survey.actions = Some(actions);
                    self.survey.coverage = coverage;
                    self.survey.signatures = signatures;
                    ctx.request_repaint();
                }
                WorkerResponse::OperationApplied { message } => {
                    self.notice = Some(Notice::done("notice_attach_failed").about(message));
                    // The pages the operation moved are on screen, and every cached scene
                    // predates it.
                    self.forget_the_pages();
                    ctx.request_repaint();
                }
                WorkerResponse::DocumentSaved { path, notices } => {
                    let name = path.file_name().unwrap_or(path.as_os_str()).display();
                    self.notice = Some(if notices.is_empty() {
                        Notice::done("notice_exported").about(name.to_string())
                    } else {
                        Notice::check("notice_exported_with_notices")
                            .about(format!("{name} — {}", notices.join("; ")))
                    });
                    ctx.request_repaint();
                }
                WorkerResponse::RecoveryLocked { retried } => {
                    self.is_loading = false;
                    self.offers.locked(retried);
                }
                WorkerResponse::Failed { key, detail } => {
                    self.offers.answered();
                    self.is_loading = false;
                    self.busy = None;
                    let notice = Notice::failed(key);
                    self.notice = Some(detail.map_or(notice, |d| Notice::failed(key).about(d)));
                }
            }
        }
    }

    fn update_vello(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // RR-15 Limit: Dispatcher
        let ctx = ui.ctx().clone();
        self.process_worker_messages(&ctx);

        if !self.check_gpu_support(ui, frame) {
            return;
        }

        let rs = match frame.wgpu_render_state() {
            Some(state) => state,
            None => return,
        };

        if self.clear_thumbnails_pending {
            if let Some(ref mut r) = self.vello_renderer {
                r.clear_thumbnails(rs);
            }
            self.clear_thumbnails_pending = false;
        }

        if !self.invalidated_thumbnails.is_empty()
            && let Some(ref mut r) = self.vello_renderer
        {
            for page_idx in std::mem::take(&mut self.invalidated_thumbnails) {
                r.invalidate_thumbnail(rs, page_idx);
            }
        }

        self.queue_visible_pages();

        egui::CentralPanel::default().frame(egui::Frame::NONE).show_inside(ui, |ui| {
            let bg_color = crate::app::theme::colors::paper::CANVAS;
            ui.painter().rect_filled(ui.max_rect(), theme::radius::FLAT, bg_color);

            // **A notice no longer replaces the document.** Every one of them — a save
            // that worked included — used to be drawn here, centred and red, over a
            // canvas emptied of the pages it was reporting on; the reader's thirteen-page
            // document vanished behind "Successfully exported". Notices belong on the
            // status bar, which is where a window says what it is doing.
            if !self.page_layouts.is_empty() {
                let viewport_rect = ui.max_rect();
                self.last_viewport_rect = Some(viewport_rect);
                self.render_document_panel(ui, rs, viewport_rect);
            } else if self.is_loading {
                ui.centered_and_justified(|ui| {
                    ui.label(&self.loading_message);
                });
            }
        });
    }

    fn handle_file_and_edit_shortcuts(&mut self, ui: &egui::Ui) {
        let ctx = ui.ctx();
        let dropped_file = ui.input(|i| i.raw.dropped_files.iter().find_map(|f| f.path.clone()));
        if let Some(path) = dropped_file
            && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("pdf"))
        {
            if self.total_pages > 0 {
                self.open_in_new_window(&path);
            } else {
                self.open_file(path, ctx);
            }
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::O))
            && let Some(p) = page_ops::opening_dialog().pick_file()
        {
            if self.total_pages > 0 {
                self.open_in_new_window(&p);
            } else {
                self.open_file(p, ctx);
            }
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::E)) && self.total_pages > 0
        {
            self.open_export_wizard();
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::K)) {
            self.show_command_palette = !self.show_command_palette;
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::C))
            && !self.selection_manager.selected_text.is_empty()
        {
            ctx.copy_text(self.selection_manager.selected_text.clone());
        }
    }

    /// `Cmd+Z` and `Cmd+Shift+Z`, which is the platform's pair.
    ///
    /// **Both are refused rather than queued when the history has nothing at that end**,
    /// so a held key cannot outrun the worker and ask for more undo than there is. The
    /// flag is cleared here as well as by the worker's answer, because the answer takes
    /// as long as the rebuild does.
    fn handle_history_shortcuts(&mut self, ui: &egui::Ui) {
        let pressed = |shift: bool| {
            ui.input(|i| {
                i.modifiers.command && i.modifiers.shift == shift && i.key_pressed(egui::Key::Z)
            })
        };
        if pressed(false) && self.can_undo {
            self.can_undo = false;
            self.begin_rebuild("history_undoing");
            let _ = self.tx_worker.send(WorkerRequest::Undo);
        }
        if pressed(true) && self.can_redo {
            self.can_redo = false;
            self.begin_rebuild("history_redoing");
            let _ = self.tx_worker.send(WorkerRequest::Redo);
        }
    }

    /// Says that the document is being rebuilt, and drops everything drawn from the old
    /// one.
    ///
    /// **Undo re-opens the file and replays what is left**, because the engine has no
    /// inverse for an operation — see `worker::History`. On the samples that is 28ms for
    /// `constitution.pdf` and 1.7s for `intel_sdm.pdf` at 24MB, which makes this the one
    /// action in this window long enough to owe the reader a word while it runs (UI-7).
    /// A user-facing string, by its key.
    ///
    /// **The shorthand is the point.** Thirty-nine sentences were written into the source
    /// in Japanese — every tooltip on the status bar and the whole page context menu —
    /// and `self.locale_mgr.tr(&self.active_language, key)` at each of them is what made
    /// the literal look like the cheaper option (UI-5).
    pub fn tr(&self, key: &str) -> String {
        self.locale_mgr.tr(&self.active_language, key)
    }

    /// Opens a drawer, closes one, or swaps between them.
    ///
    /// **One home, because the overlay follows it.** Eight places set `active_drawer` —
    /// the rail, its close button, three commands in the palette and three capture steps
    /// — and the reading-order overlay is on while the structure is being looked at and
    /// off otherwise. Syncing that at each of the eight is seven chances to forget.
    pub(crate) fn show_drawer(&mut self, drawer: crate::sidebar::ActiveDrawer) {
        // **The overlay used to be on when a document opened.** Every element of a tagged
        // document came up outlined and labelled with nothing on screen saying what the
        // frames were; the one control that turned them off was at the far end of the
        // status bar, with nothing tying it to them. `print_sample.pdf` opens with about
        // sixty of them.
        //
        // It is a real thing to want to see, so it comes with the drawer that is about
        // it: opening `Accessibility` turns it on, leaving turns it off, and the status
        // bar still switches it either way in between.
        self.show_reading_order = drawer == crate::sidebar::ActiveDrawer::Accessibility;
        // **A drawer that draws on the page turns its tool with it**, and one tool at a
        // time: opening the snapshot puts the caliper down. The rail said this and the
        // command palette said it again, which is two places for the same rule and one of
        // them to forget a tool when a tenth drawer arrives (UI-12).
        self.caliper_tool.is_active = drawer == crate::sidebar::ActiveDrawer::Caliper;
        self.snapshot_tool.is_active = drawer == crate::sidebar::ActiveDrawer::Snapshot;
        self.annotate_tool.is_active = drawer == crate::sidebar::ActiveDrawer::Annotate;
        // The redaction drawer's brush with it (owner, 2026-10-06): a drag on the page with
        // the drawer open selected text, and the brush's one door was the palette.
        self.redaction_manager.is_active = drawer == crate::sidebar::ActiveDrawer::Redaction;
        self.active_drawer = drawer;
    }

    /// Forgets everything drawn or read from the pages, which have changed: the scenes,
    /// their text, and the scales the caliper measures in.
    fn forget_the_pages(&mut self) {
        self.scenes.clear();
        self.caliper_tool.forget_scales();
        self.raw_texts.clear();
        self.page_spans.clear();
    }

    /// Keeps what the worker found comparing, or says why it found nothing.
    fn compared(
        &mut self,
        comparison: Option<Box<fepdf::compare::Comparison>>,
        why: Option<String>,
    ) {
        self.compare.waiting = false;
        self.compare.result = comparison.map(|c| *c);
        if let Some(why) = why {
            self.notice = Some(Notice::failed("compare_failed").about(why));
        }
    }

    /// Starts reading what the worker assembled, from the page the reader was on.
    fn reading_arrived(&mut self, reading: fepdf::reading::Reading, ctx: &egui::Context) {
        if let Some(from) = self.read_aloud.waiting_from.take()
            && let Err((key, detail)) = self.read_aloud.start(reading, from)
        {
            self.notice = Some(Notice { level: Level::Failed, key, detail });
        }
        ctx.request_repaint();
    }

    /// Moves the reading on when a passage has been read, and keeps looking while it is.
    fn follow_the_reading(&mut self, ctx: &egui::Context) {
        if !self.read_aloud.is_reading() {
            return;
        }
        if let Err(why) = self.read_aloud.poll() {
            self.read_aloud.stop();
            self.notice = Some(Notice::failed("speech_failed").about(why.to_string()));
        }
        // Nothing arrives to say a process ended, so the window looks again shortly.
        ctx.request_repaint_after(std::time::Duration::from_millis(150));
    }

    /// Puts the open document's name on the window.
    fn name_the_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Title(window_title(self.pdf_name.as_deref())));
    }

    /// Opens `path` in a window of its own.
    ///
    /// **One home, because there were three.** Dropping a file on an open document,
    /// `Cmd+O` with one open, and the rail's open button each spawned the executable
    /// themselves, and extraction wanted a fourth (UI-12). A window holds one document —
    /// that is this product's shape — so a second document means a second process.
    /// Opens the pages an extraction wrote in a window of their own, and closes this one
    /// where they were every page it had.
    fn pages_extracted(&mut self, path: &std::path::Path, ctx: &egui::Context) {
        self.open_in_new_window(path);
        // Every page left, so there is no document here to go back to. The
        // file on disk is untouched — nothing was applied to it — which is
        // why this closes rather than emptying itself out.
        if self.close_after_extract {
            self.close_after_extract = false;
            // **The close warning is answered, not raised.** Extraction reads
            // the document as it stands, so every page *and every edit made
            // to it* is in the window that just opened; asking "you have
            // unsaved changes" about work that is on screen in the other
            // window would be a false alarm.
            self.close_confirmed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    pub(crate) fn open_in_new_window(&mut self, path: &std::path::Path) {
        match std::env::current_exe() {
            Ok(exe) => {
                if let Err(why) = std::process::Command::new(exe).arg(path).spawn() {
                    // Not a log line only: the reader asked for a window and did not get
                    // one, which is exactly the kind of silence Rule 13 is about.
                    self.notice =
                        Some(Notice::check("notice_window_failed").about(why.to_string()));
                }
            }
            Err(why) => {
                self.notice = Some(Notice::check("notice_window_failed").about(why.to_string()));
            }
        }
    }

    /// Opens the export wizard.
    ///
    /// **One place, reached from more than one control.** The rail's button, `Cmd+E`, the
    /// palette and the warning shown when a document with edits is closed all want the
    /// same thing to happen; each setting the flag itself is four copies of one act, which
    /// is what UI-12 is about. Two of them existed before the warning asked for a third.
    pub(crate) fn open_export_wizard(&mut self) {
        self.show_export_wizard = true;
    }

    /// Stops a close that would take unexported edits with it.
    ///
    /// **The window had no idea it had been edited.** `dirty`, `unsaved`, `on_close` and
    /// `CloseRequested` appeared nowhere in this crate: thirty pages could be deleted and
    /// the window closed on them without a word. `History::edited` is the answer to the
    /// question and this is the only place that asks it.
    fn guard_close(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) {
            return;
        }
        if self.edited && !self.close_confirmed {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.confirming_close = true;
        }
    }

    pub(crate) fn begin_rebuild(&mut self, key: &'static str) {
        self.busy = Some(key);
        self.forget_the_pages();
        self.request_queue.clear();
        self.clear_thumbnails_pending = true;
    }

    fn handle_zoom_shortcuts(&mut self, ui: &egui::Ui) {
        let viewport_rect = self.last_viewport_rect.unwrap_or_else(|| ui.max_rect());
        let cursor_pos = ui.input(|i| {
            i.pointer
                .hover_pos()
                .or(i.pointer.latest_pos())
                .filter(|p| viewport_rect.contains(*p))
                .unwrap_or_else(|| viewport_rect.center())
        });

        if ui.input(|i| (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::Num0))
        {
            self.view.zoom_at(1.0, cursor_pos, viewport_rect, &self.page_layouts);
        }
        if ui.input(|i| {
            (i.modifiers.command || i.modifiers.ctrl)
                && (i.key_pressed(egui::Key::Plus) || i.key_pressed(egui::Key::Equals))
        }) {
            self.view.zoom_at(
                self.view.zoom_step_up(),
                cursor_pos,
                viewport_rect,
                &self.page_layouts,
            );
        }
        if ui
            .input(|i| (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(egui::Key::Minus))
        {
            self.view.zoom_at(
                self.view.zoom_step_down(),
                cursor_pos,
                viewport_rect,
                &self.page_layouts,
            );
        }
    }

    fn handle_page_and_selection_shortcuts(&mut self, ui: &egui::Ui) {
        // **The key stays with the selection, though the menu entry does not.** Taking
        // pages out is answered in both views now — the right-click menu offers the page
        // being read — but a keystroke is not a menu entry: `Delete` is one finger from
        // `Backspace` and reaches no dialogue, and the page a reader is looking at is the
        // one they would least expect to lose to a stray key. A selection survives the trip
        // into the page view, which is why the key is held rather than the selection thrown
        // away: checking a page before deleting it is the ordinary reason to zoom in.
        if ui.input(|i| i.key_pressed(egui::Key::Delete) || i.key_pressed(egui::Key::Backspace))
            && self.view.does(Act::SelectPages)
            && !self.selected_pages.is_empty()
            && self.total_pages > 1
        {
            self.remove_selected_pages();
        }
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.selected_pages.clear();
            self.selection_manager.clear();
        }
        if ui.input(|i| i.modifiers.command && i.key_pressed(egui::Key::A))
            && self.view.does(Act::SelectPages)
            && self.total_pages > 0
        {
            self.select_run(crate::app::page_ops::Run::Every);
        }
        if self.total_pages == 0 {
            return;
        }
        let prev_key =
            ui.input(|i| i.key_pressed(egui::Key::ArrowLeft) || i.key_pressed(egui::Key::ArrowUp));
        let next_key = ui
            .input(|i| i.key_pressed(egui::Key::ArrowRight) || i.key_pressed(egui::Key::ArrowDown));
        let page = self.view.active_page;
        let asked = if prev_key && page > 0 {
            Some(page - 1)
        } else if next_key && page + 1 < self.total_pages {
            Some(page + 1)
        } else {
            None
        };
        let Some(asked) = asked else { return };

        // **In the page view an arrow key turns the page, and turns it the way every other
        // route does.** It used to move `active_page` by hand: the window's contents were
        // swapped for the next page's where a pull would have brought it in, and the page
        // it swapped in kept the pan of the page it replaced — so at any zoom where a page
        // does not fit, the reader arrived half way down a page they had not started.
        if self.view.does(Act::TurnPages) {
            let viewport = self.last_viewport_rect.unwrap_or_else(|| ui.max_rect());
            self.view.turn_to(asked, viewport, &self.page_layouts);
            return;
        }

        // In the tiles it moves which page is picked out, and Shift keeps the ones before.
        self.view.active_page = asked;
        if !ui.input(|i| i.modifiers.shift) {
            self.selected_pages.clear();
        }
        self.selected_pages.insert(asked);
        self.last_selected_page = Some(asked);
    }

    fn handle_keyboard_shortcuts(&mut self, ui: &egui::Ui) {
        self.handle_file_and_edit_shortcuts(ui);
        self.handle_history_shortcuts(ui);
        self.handle_zoom_shortcuts(ui);
        self.handle_page_and_selection_shortcuts(ui);
    }
}

impl eframe::App for FepdfApp {
    fn on_exit(&mut self) {
        self.end_session();
    }

    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        self.feed_capture_input(raw_input);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        // RR-15 Limit: Dispatcher - Main application UI shell layout routing layout panels and windows
        let ctx = ui.ctx().clone();
        theme::apply_global_styles(&ctx);

        // `apply_global_styles` above is the only place these are set. The block that
        // stood here re-set five of them on the root `Ui` every frame, and one of the
        // five discarded `rust::wash()` for a grey — so the palette held a selection
        // colour that rustc counted as used and the screen never showed.

        let entire_rect = ui.max_rect();
        ui.painter().rect_filled(entire_rect, theme::radius::FLAT, ui.visuals().window_fill);

        self.guard_close(&ctx);
        self.handle_keyboard_shortcuts(ui);

        // **The window, outside in.** Each of these takes what it needs from the space
        // that is left, so the order is the layout — and the order is the whole of it:
        // the rail runs the height of the window because it claims its edge first, and
        // the status bar begins where the rail ends because it claims what is left. Swap
        // these two lines and the corner between them changes hands.
        //
        // The drawer then takes a column beside the rail, and the canvas is what remains.
        // The last three float over all of it.
        //
        // The numbers went 1, 2, 3, 4, 5, 5, 6 for as long as it took to notice — which
        // is what a hand-kept list does, and why the floating ones are named rather than
        // counted.
        self.render_left_icon_bar(ui);
        self.render_status_bar(ui);
        self.render_side_drawer(ui);
        self.update_vello(ui, frame);

        // Over the canvas: the view's own controls, then anything modal over those.
        self.render_view_controls(ui);
        self.render_overlay_windows(&ctx);

        self.follow_the_reading(&ctx);
        if self.caliper_tool.is_active
            && let Some(page) = self.caliper_tool.scales_wanted()
        {
            let read = crate::worker::Read::Scales { page };
            let _ = self.tx_worker.send(crate::worker::WorkerRequest::Read(read));
        }

        // Last of all, so a screenshot catches what everything above drew.
        self.drive_capture(&ctx);
    }
}

#[cfg(test)]
mod notices {
    use super::{Level, Notice, theme::colors};

    /// **A success and a failure must not arrive at the same colour**, which is the
    /// visible half of what the type separation is for. The other half — that a save
    /// cannot be reported as a failure — is held by the compiler and needs no test:
    /// `Notice::done` is the only way to say a thing worked.
    #[test]
    fn each_level_says_a_different_thing() {
        let done = Notice::done("notice_exported");
        let check = Notice::check("notice_exported_with_notices");
        let failed = Notice::failed("notice_open_failed");

        assert_eq!(done.colour(), colors::note::PASS);
        assert_eq!(check.colour(), colors::note::WARN);
        assert_eq!(failed.colour(), colors::note::FAIL);
        assert_ne!(done.colour(), failed.colour());
        assert_ne!(check.colour(), failed.colour());
    }

    /// **The frame is translated and the detail is not**, which is the split the type
    /// exists for: the engine's sentence names an ISO clause and has no other wording.
    #[test]
    fn a_notice_frames_a_detail_it_does_not_translate() {
        let locale = crate::locale::LocaleManager::new();
        let plain = Notice::done("notice_exported").about("out.pdf");
        assert_eq!(plain.say(&locale, "en"), "Exported to out.pdf");
        assert_eq!(plain.say(&locale, "ja"), "out.pdf に書き出しました");

        let engine = Notice::failed("notice_open_failed")
            .about("the file has no document catalogue (ISO 7.7.2)");
        assert_eq!(engine.level, Level::Failed);
        for lang in ["en", "ja"] {
            assert!(
                engine.say(&locale, lang).contains("ISO 7.7.2"),
                "the engine's own sentence survives every language"
            );
        }
    }

    /// A notice with nothing to say about takes the frame alone.
    #[test]
    fn a_notice_without_a_detail_is_its_frame() {
        let locale = crate::locale::LocaleManager::new();
        let n = Notice::failed("notice_save_nothing");
        assert_eq!(n.say(&locale, "en"), "There is no document to write.");
        assert!(!n.say(&locale, "ja").contains("{}"));
    }
}

#[cfg(test)]
mod tests {
    use super::window_title;

    /// The title says which document the window holds.
    #[test]
    fn the_window_is_named_after_what_it_holds() {
        assert_eq!(window_title(Some("report.pdf")), "report.pdf — fepdf");
        assert_eq!(
            window_title(Some("print_sampleから抽出したページ.pdf")),
            "print_sampleから抽出したページ.pdf — fepdf"
        );
        // Nothing open, and a name that is nothing, are the same window.
        assert_eq!(window_title(None), "fepdf");
        assert_eq!(window_title(Some("   ")), "fepdf");
    }
}
