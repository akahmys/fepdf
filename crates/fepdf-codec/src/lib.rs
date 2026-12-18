//! The stream filters of clause 7.4: bytes and parameters in, bytes out.
//!
//! Below the object model on purpose ([ADR-0144](../../../docs/adr/0144-file-io-leaves-the-model-once-its-dependencies-point-one-way.md)).
//! The model decodes a stream when one is first asked for, so a codec that reached back
//! into the arena for its `/DecodeParms` tied decoding to the model and the model to
//! file I/O. A codec here sees only [`Params`], which the model resolves out of the arena
//! before it calls one; what a stream's dictionary says and where its parameters live is
//! the model's business.

use bytes::Bytes;
use std::borrow::Cow;
use std::collections::BTreeMap;

pub mod ascii;
pub mod bilevel;
pub mod ccitt;
pub mod flate;
pub mod jbig2;
pub mod jpeg;
pub mod jpx;
pub mod lzw;
pub mod predictor;
pub mod runlength;

/// Why a filter refused its input.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("{filter}: {message}")]
pub struct CodecError {
    /// Name of the filter that failed, such as `FlateDecode`.
    pub filter: Cow<'static, str>,
    /// What went wrong while decoding.
    pub message: Cow<'static, str>,
}

/// What a codec returns.
pub type CodecResult<T> = Result<T, CodecError>;

/// One value of a filter's `/DecodeParms`, resolved.
///
/// The three kinds Table 7's to Table 13's parameters take, and nothing for the rest:
/// a codec that finds a real where it reads an integer reads it as absent, which is
/// what it did when it asked the arena.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Param {
    /// An integer, such as `/Predictor` or `/Columns`.
    Integer(i64),
    /// A boolean, such as `/BlackIs1`.
    Boolean(bool),
    /// A stream, already decoded: `/JBIG2Globals` is the only one (Table 13).
    Stream(Bytes),
    /// Anything else.
    Other,
}

/// A filter's `/DecodeParms` (7.4.1, Table 5), resolved out of the document.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Params {
    /// A dictionary, by its keys spelt out.
    Dictionary(BTreeMap<String, Param>),
    /// Something that is not a dictionary. The predictor refuses it; the codecs that only
    /// look a value up find nothing in it.
    #[default]
    NotADictionary,
}

impl Params {
    /// The value under `key`, when this is a dictionary that has one.
    #[must_use]
    pub fn get(&self, key: &str) -> Option<&Param> {
        match self {
            Self::Dictionary(entries) => entries.get(key),
            Self::NotADictionary => None,
        }
    }

    /// The integer under `key`.
    #[must_use]
    pub fn integer(&self, key: &str) -> Option<i64> {
        match self.get(key)? {
            Param::Integer(i) => Some(*i),
            Param::Boolean(_) | Param::Stream(_) | Param::Other => None,
        }
    }

    /// The boolean under `key`.
    #[must_use]
    pub fn boolean(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Param::Boolean(b) => Some(*b),
            Param::Integer(_) | Param::Stream(_) | Param::Other => None,
        }
    }

    /// The decoded stream under `key`.
    #[must_use]
    pub fn stream(&self, key: &str) -> Option<&Bytes> {
        match self.get(key)? {
            Param::Stream(bytes) => Some(bytes),
            Param::Integer(_) | Param::Boolean(_) | Param::Other => None,
        }
    }
}

/// What a filter is given besides its bytes.
///
/// The parameters were enough while every filter was a byte transformation.
/// `CCITTFaxDecode` is not: `/Rows` defaults to the *image dictionary's* `/Height`
/// (Table 12), which is a fact about the object the stream belongs to rather than about
/// the filter. A context keeps the contract single.
#[derive(Clone, Copy, Default)]
pub struct FilterContext<'a> {
    /// The stream's `/DecodeParms` for this filter, when it has any.
    pub params: Option<&'a Params>,
    /// The image dictionary's `/Height`, when the stream is an image's.
    pub image_rows: Option<u32>,
}

impl<'a> FilterContext<'a> {
    /// A context for a stream that is not an image's.
    #[must_use]
    pub fn new(params: Option<&'a Params>) -> Self {
        Self { params, image_rows: None }
    }

    /// The same context, told how tall the image is.
    #[must_use]
    pub fn in_image(self, rows: Option<u32>) -> Self {
        Self { image_rows: rows, ..self }
    }
}

/// One filter of clause 7.4.
///
/// Every filter this engine decodes implements this, image codecs included, and
/// [`filter_for`] is the only place a name is turned into one. That single mapping is
/// what makes a codec swappable: replacing `CCITTFaxDecode` means writing another unit
/// and changing one arm, with nothing outside this crate aware that it happened.
pub trait DecodingFilter {
    /// Decodes the input bytes according to the filter logic.
    ///
    /// # Errors
    /// Fails when the input is not what this filter decodes.
    fn decode(&self, input: &[u8], cx: &FilterContext<'_>) -> CodecResult<Bytes>;
}

/// The unit that decodes `filter_name`, or `None` when this engine has no decoder for it.
///
/// **The one list.** [`is_decoded`] is derived from it, so the census of filters a file
/// uses and the decoder cannot disagree.
#[must_use]
pub fn filter_for(filter_name: &str) -> Option<&'static dyn DecodingFilter> {
    Some(match filter_name {
        "FlateDecode" | "Fl" => &flate::FlateFilter,
        "LZWDecode" | "LZW" => &lzw::LzwFilter,
        "ASCIIHexDecode" | "AHx" => &ascii::AsciiHexFilter,
        "ASCII85Decode" | "A85" => &ascii::Ascii85Filter,
        "RunLengthDecode" | "RL" => &runlength::RunLengthFilter,
        "DCTDecode" | "DCT" => &jpeg::JpegFilter,
        "CCITTFaxDecode" | "CCF" => &ccitt::CcittFilter,
        "JBIG2Decode" => &jbig2::Jbig2Filter,
        "JPXDecode" => &jpx::JpxFilter,
        _ => return None,
    })
}

/// Whether this engine decodes a filter of this name.
#[must_use]
pub fn is_decoded(filter_name: &str) -> bool {
    filter_for(filter_name).is_some()
}

/// Decodes one filter in the context the stream sits in.
///
/// # Errors
/// Fails when no filter of that name is decoded, and propagates whatever the filter says
/// about data it cannot decode.
pub fn decode_with(filter_name: &str, input: &[u8], cx: &FilterContext<'_>) -> CodecResult<Bytes> {
    // Table 6 gives every filter an abbreviation for use in inline images (7.8.6), and
    // producers use them: `/AHx` appears seven times in one external file and `/A85` and
    // `/LZW` once each. Only `Fl` and `DCT` were matched once, so a stream naming any
    // of the others by its short name was refused for the wrong reason.
    filter_for(filter_name)
        .ok_or_else(|| CodecError {
            filter: filter_name.to_string().into(),
            message: format!("Unsupported filter: {filter_name}").into(),
        })?
        .decode(input, cx)
}
