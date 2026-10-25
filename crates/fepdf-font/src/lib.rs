//! Pure Font Format Engine (CFF, TrueType, OpenType, CMap, AGL, Subsetting & Reconstruction)
//!
//! ISO 32000-2 / ISO 14496-22 compliant font engine. Contains ZERO PDF domain concepts.

#![forbid(unsafe_code)]
#![warn(missing_docs)]
#![expect(
    clippy::cast_possible_truncation,
    reason = "AE-1b: 46 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::cast_possible_wrap,
    reason = "AE-1b: 3 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::cast_precision_loss,
    reason = "AE-1b: 3 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::cast_sign_loss,
    reason = "AE-1b: 18 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::collection_is_never_read,
    reason = "AE-1b: 1 site predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::float_cmp,
    reason = "AE-1b: 3 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::many_single_char_names,
    reason = "AE-1b: 2 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::map_unwrap_or,
    reason = "AE-1b: 2 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::redundant_pub_crate,
    reason = "AE-1b: 7 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::suboptimal_flops,
    reason = "AE-1b: 2 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::too_long_first_doc_paragraph,
    reason = "AE-1b: 5 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
#![expect(
    clippy::useless_let_if_seq,
    reason = "AE-1b: 2 sites predate this crate inheriting the workspace lints on 2026-10-25, and are taken in turn"
)]
pub mod agl;
/// The simple-font base encodings of Annex D.
pub mod annex_d;
/// Big-endian integers read out of a font program, bounded.
mod be;
pub mod cff;
/// Standard CFF strings and constants.
pub mod cff_standard;
/// CMap character map parsers and utilities.
pub mod cmap;
/// What a font program permits, from `OS/2.fsType`.
pub mod embedding;
/// The glyph names Annex D's Latin-text encodings give each code.
pub mod latin_names;
/// What a font program states about its own metrics.
pub mod metrics;
/// Which glyphs an embedded program holds, by name or by CID.
pub mod program_glyphs;
/// Surgical font binary reconstructor and SFNT patcher.
pub mod reconstruction;
/// CMap rescue and recovery heuristics.
pub mod rescue;
/// Where the engine looks for the data it does not carry.
pub mod resources;
/// One `cmap` subtable of an SFNT program, asked for a glyph by code.
pub mod sfnt_cmap;
/// Font subsetting utilities.
pub mod subset;

pub use agl::*;
pub use cff_standard::*;
pub use cmap::*;
pub use embedding::*;
pub use metrics::*;
pub use reconstruction::*;
pub use rescue::*;
pub use subset::*;

/// Error type for pure font operations.
#[derive(Debug, thiserror::Error)]
pub enum FontError {
    /// Generic font error with message.
    #[error("{0}")]
    Other(String),
    /// Internal engine error with message.
    #[error("{0}")]
    Internal(String),
}

/// Result type for font operations.
pub type FontResult<T> = Result<T, FontError>;
