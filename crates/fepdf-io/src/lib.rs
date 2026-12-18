//! Bytes to the model, and the model to bytes (ADR-0144).
//!
//! The reader builds objects from the offsets `fepdf-syntax` locates, decryption unlocks
//! them (7.6), ingestion turns them into a [`fepdf_model::Document`], and the writer
//! serialises one back. The surveys that measure a file from its bytes alone —
//! [`file_structure`], [`encryption`], [`signature`], [`coverage`] and the reader's
//! `survey_catalog` and `survey_interactive` — are here for the same reason: they start
//! from bytes. What a value *means* is the model's, and nothing in `fepdf-model` names
//! this crate.
#![expect(
    clippy::cast_possible_truncation,
    reason = "AE-1b: 10 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "AE-1b: 2 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::cast_precision_loss,
    reason = "AE-1b: 2 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::elidable_lifetime_names,
    reason = "AE-1b: 4 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::format_collect,
    reason = "AE-1b: 2 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::format_push_string,
    reason = "AE-1b: 5 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::implicit_clone,
    reason = "AE-1b: 3 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::map_unwrap_or,
    reason = "AE-1b: 1 site came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::needless_pass_by_ref_mut,
    reason = "AE-1b: 9 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::redundant_clone,
    reason = "AE-1b: 1 site came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::too_long_first_doc_paragraph,
    reason = "AE-1b: 2 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]
#![expect(
    clippy::uninlined_format_args,
    reason = "AE-1b: 6 sites came from fepdf-model with these modules in AF-5 (2026-12-18), and are taken in turn"
)]

/// How much of what a corpus presents the engine reads the contents of.
pub mod coverage;
/// Unlocking an encrypted document (ISO 7.6).
pub mod decrypt;
/// What protects a document, and how far the engine conforms in handling it (7.6).
pub mod encryption;
/// FDF files, read and written (12.7.8).
pub mod fdf;
/// A file's layout as clause 7.5 describes it, and the decisions taken reading it.
pub mod file_structure;
/// A form's values, as FDF and XFDF carry them (ROADMAP AA-3b).
pub mod form_data;
pub mod ingest;
/// Building objects from the offsets the syntax layer located.
pub mod reader;
pub mod refine;
/// Checking the signatures a file carries (12.8).
pub mod signature;
/// Where documents come from: the bytes-to-`Document` boundary.
pub mod source;
/// PDF physical writer and serialization engine.
pub mod writer;
/// XFDF files, read and written (ISO 19444-1).
pub mod xfdf;

pub use ingest::{Ingestor, open, open_repair};
pub use source::{DocumentSource, PdfSource};
pub use writer::{PdfWriter, StringEncoding};
