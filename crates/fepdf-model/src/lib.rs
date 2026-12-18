//! fepdf Core: PDF 2.0 Refinery Engine.
//!
//! (ISO 32000-2:2020 Compliance Engine v2.1)
//!
//! This crate provides the high-performance Arena-based object model
//! and the Ingestion Gateway for the fepdf toolkit.

#![expect(
    clippy::cast_possible_truncation,
    reason = "AE-1b: 64 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "AE-1b: 4 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::cast_precision_loss,
    reason = "AE-1b: 12 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "AE-1b: 15 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::elidable_lifetime_names,
    reason = "AE-1b: 5 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::float_cmp,
    reason = "AE-1b: 3 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::format_collect,
    reason = "AE-1b: 2 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::format_push_string,
    reason = "AE-1b: 15 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::implicit_clone,
    reason = "AE-1b: 4 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::manual_midpoint,
    reason = "AE-1b: 2 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::many_single_char_names,
    reason = "AE-1b: 7 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::map_unwrap_or,
    reason = "AE-1b: 10 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::match_bool,
    reason = "AE-1b: 1 site predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::match_wildcard_for_single_variants,
    reason = "AE-1b: 1 site predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::needless_continue,
    reason = "AE-1b: 1 site predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::needless_pass_by_ref_mut,
    reason = "AE-1b: 10 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::redundant_clone,
    reason = "AE-1b: 1 site predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::redundant_pub_crate,
    reason = "AE-1b: 4 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::ref_option,
    reason = "AE-1b: 3 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::return_self_not_must_use,
    reason = "AE-1b: 4 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::significant_drop_tightening,
    reason = "AE-1b: 5 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::struct_excessive_bools,
    reason = "AE-1b: 3 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::suboptimal_flops,
    reason = "AE-1b: 17 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::too_long_first_doc_paragraph,
    reason = "AE-1b: 6 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::tuple_array_conversions,
    reason = "AE-1b: 2 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::uninlined_format_args,
    reason = "AE-1b: 6 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::useless_let_if_seq,
    reason = "AE-1b: 8 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
extern crate self as fepdf_model;

pub mod access;

pub mod actions;
pub mod annotation;
/// Handle-addressed storage for every object in a document.
pub mod arena;
/// Conformance auditing against the published standards.
pub mod audit;
/// The document catalogue (7.7.2), entry by entry, typed or not.
pub mod catalog;
pub mod color;
/// Content stream rewriting.
pub mod content;
/// How much of what a corpus presents the engine reads the contents of.
pub mod coverage;
/// PDF Declarations: a document's claims of conformity, in its XMP metadata.
pub mod declarations;
/// Unlocking an encrypted document (ISO 7.6).
pub mod decrypt;
/// Destinations (12.3.2) and the name tree that holds them (7.9.6).
pub mod destination;
/// The document model: catalogue, page tree, pages.
pub mod document;
/// What protects a document, and how far the engine conforms in handling it (7.6).
pub mod encryption;
/// The error type this engine reports.
pub mod error;
/// A file's layout as clause 7.5 describes it, and the decisions taken reading it.
pub mod file_structure;
pub mod filters;
pub mod font;
/// PDF functions (7.10): the four `/FunctionType`s, parsed and evaluated.
pub mod function;
pub mod graphics;
pub mod handle;
pub mod ingest;
pub mod inline_image;
pub mod interactive;
pub mod interpretation;
pub use fepdf_syntax::cms;
pub use fepdf_syntax::lexer;
/// Document metadata, from XMP or the `/Info` dictionary.
pub mod metadata;
pub mod object;
pub mod optional_content;
pub mod parser;
/// Building objects from the offsets the syntax layer located.
pub mod reader;
pub mod refine;
/// Checking the signatures a file carries (12.8).
pub mod signature;
/// Where documents come from: the bytes-to-`Document` boundary.
pub mod source;
pub use fepdf_syntax::security;
/// PDF physical writer and serialization engine.
pub mod writer;

pub use crate::object::refined::commit_to_arena;
pub use crate::refine::ParallelRefinery;
pub use arena::PdfArena;
pub use document::Document;
pub use document::extensions::*;
pub use document::page::Page;
pub use writer::{PdfWriter, StringEncoding};

pub use fepdf_macros::FromPdfObject;
pub use graphics::{
    AxialShading, BlendMode, Color, ColorStop, LineCap, LineJoin, Matrix, Paint, PatternSpec,
    PixelFormat, RadialShading, ShadingSpec, StrokeStyle, WindingRule,
};
pub use handle::{DictHandle, Handle};
pub use ingest::Ingestor;
pub use object::{FromPdfObject, Object, PdfName, PdfSchema, Reference, SublimatedData};

pub use error::{Missing, PdfError, PdfResult};
pub use interpretation::{Decision, DecisionLog, Severity, Strictness};
pub use source::{DocumentSource, PdfSource};

/// Where the engine looks for the data it does not carry, re-exported so that crates
/// above this one reach one resolver rather than a second copy of the old two.
pub use fepdf_font::resources;
