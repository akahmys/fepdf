//! PDF Stream Decoding Filters (ISO 32000-2:2020 Clause 7.4), as the model asks for them.
//!
//! The codecs are [`fepdf_codec`]'s, and see only bytes and resolved parameters. What is
//! here is the step between a stream in the arena and a codec: reading `/Filter` and
//! `/DecodeParms` out of the stream's dictionary, resolving the parameters through the
//! arena, and decoding `/JBIG2Globals`, which is a stream of its own (ADR-0144).

use crate::PdfResult;
use crate::arena::PdfArena;
use crate::error::PdfError;
use crate::object::Object;
use bytes::Bytes;
use fepdf_codec::{FilterContext, Param, Params};
use std::collections::BTreeMap;

/// An object dictionary, spelt out because the type is otherwise unwieldy.
use crate::access::Dict;

pub use fepdf_codec::{
    DecodingFilter, ascii, ccitt, filter_for, flate, is_decoded, jbig2, jpeg, lzw, predictor,
    runlength,
};

/// JPEG 2000 (7.4.10), with the layout the codestream gives as the model's pixel format.
pub mod jpx {
    use crate::PdfResult;
    use crate::graphics::PixelFormat;
    use bytes::Bytes;
    use fepdf_codec::jpx::Layout;

    /// The model's name for a layout the codec reports.
    const fn pixel_format(layout: Layout) -> PixelFormat {
        match layout {
            Layout::Gray8 => PixelFormat::Gray8,
            Layout::Rgb8 => PixelFormat::Rgb8,
            Layout::Cmyk8 => PixelFormat::Cmyk8,
        }
    }

    /// How a codestream's samples are laid out, without decoding it
    /// ([`fepdf_codec::jpx::layout`]).
    #[must_use]
    pub fn layout(input: &[u8]) -> Option<PixelFormat> {
        fepdf_codec::jpx::layout(input).map(pixel_format)
    }

    /// Decodes a codestream keeping its extra channel as a soft mask
    /// ([`fepdf_codec::jpx::decode_keeping_alpha`]).
    ///
    /// # Errors
    /// Fails when the codestream does not parse or decode.
    pub fn decode_keeping_alpha(
        input: &[u8],
        premultiplied: bool,
    ) -> PdfResult<(Bytes, PixelFormat, Option<Bytes>)> {
        let (samples, layout, mask) = fepdf_codec::jpx::decode_keeping_alpha(input, premultiplied)?;
        Ok((samples, pixel_format(layout), mask))
    }
}

/// One filter's `/DecodeParms`, resolved out of the arena for the codec.
///
/// A dictionary or a stream's dictionary is read key by key, each value resolved; anything
/// else is [`Params::NotADictionary`], which the predictor refuses as it always did. A
/// stream value is decoded only where Table 13 puts one, `/JBIG2Globals` under
/// `/JBIG2Decode`, and only when that filter runs, so a parameter dictionary that names
/// a stream nothing reads costs nothing.
///
/// **Only at the top.** The globals are a stream with filters of their own, and Table 13
/// gives them no globals of theirs; a `/JBIG2Globals` that named a JBIG2 stream whose
/// parameters named it back recursed until the stack ran out, while the codec resolved
/// it and the audit could not see the cycle. At `depth` 1 and below the entry is left
/// unread.
fn params_of(
    filter_name: &str,
    params: Option<&Object>,
    arena: &PdfArena,
    depth: usize,
) -> Option<Params> {
    let resolved = params?.resolve(arena);
    let Some(dict) = resolved.as_dict_handle().and_then(|h| arena.get_dict(h)) else {
        return Some(Params::NotADictionary);
    };
    let mut entries = BTreeMap::new();
    for (key, value) in dict {
        let Some(name) = arena.get_name(key) else { continue };
        let value = value.resolve(arena);
        let param = match value {
            Object::Integer(i) => Param::Integer(i),
            Object::Boolean(b) => Param::Boolean(b),
            Object::Stream(dh, ref data)
                if depth < GLOBALS_DEPTH
                    && filter_name == "JBIG2Decode"
                    && name.as_str() == "JBIG2Globals" =>
            {
                arena
                    .get_stream_bytes(data)
                    .ok()
                    .zip(arena.get_dict(dh))
                    .and_then(|(raw, dict)| decode_filters(&raw, &dict, arena, depth + 1).ok())
                    .map_or(Param::Other, Param::Stream)
            }
            _ => Param::Other,
        };
        entries.insert(name.as_str().to_string(), param);
    }
    Some(Params::Dictionary(entries))
}

/// Decodes one filter, with its parameters as the document wrote them.
fn decode_one(
    filter_name: &str,
    input: &[u8],
    params: Option<&Object>,
    arena: &PdfArena,
    rows: Option<u32>,
    depth: usize,
) -> PdfResult<Bytes> {
    let params = params_of(filter_name, params, arena, depth);
    let cx = FilterContext::new(params.as_ref()).in_image(rows);
    Ok(fepdf_codec::decode_with(filter_name, input, &cx)?)
}

/// Decodes one filter, for a stream that is not an image's.
///
/// # Errors
/// Fails when no filter of that name is decoded, and propagates whatever the filter says
/// about data it cannot decode.
pub fn decode_stream(
    filter_name: &str,
    input: &[u8],
    params: Option<&Object>,
    arena: &PdfArena,
) -> PdfResult<Bytes> {
    decode_one(filter_name, input, params, arena, None, 0)
}

/// Orchestrates multi-filter decoding for a stream dictionary.
pub fn process_arena_filters(data: &[u8], dict: &Dict, arena: &PdfArena) -> PdfResult<Bytes> {
    decode_filters(data, dict, arena, 0)
}

/// How deep a stream's parameters may send decoding into another stream: one level, the
/// `/JBIG2Globals` of the stream being decoded, and none from inside those.
const GLOBALS_DEPTH: usize = 1;

/// [`process_arena_filters`], `depth` streams down from the one first asked for.
fn decode_filters(data: &[u8], dict: &Dict, arena: &PdfArena, depth: usize) -> PdfResult<Bytes> {
    let filter_key = arena.intern_name(crate::object::PdfName::new("Filter"));
    let params_key = arena.intern_name(crate::object::PdfName::new("DecodeParms"));
    let rows = image_rows(dict, arena);

    let mut current_data = Bytes::copy_from_slice(data);

    if let Some(filter_obj) = dict.get(&filter_key) {
        let filter_obj = filter_obj.resolve(arena);
        match filter_obj {
            Object::Name(h) => {
                let name =
                    arena.get_name(h).ok_or_else(|| PdfError::internal("Filter name not found"))?;
                let params = dict.get(&params_key).map(|o| o.resolve(arena));
                current_data =
                    decode_one(name.as_str(), &current_data, params.as_ref(), arena, rows, depth)?;
            }
            Object::Array(h) => {
                current_data = decode_filter_chain(&current_data, h, dict, arena, (rows, depth))?;
            }
            _ => {}
        }
    }

    Ok(current_data)
}

/// A stream filtered more than once (7.4.1): each filter in turn, with the parameters at
/// the same index of `/DecodeParms`.
fn decode_filter_chain(
    data: &[u8],
    filters: crate::handle::Handle<Vec<Object>>,
    dict: &Dict,
    arena: &PdfArena,
    (rows, depth): (Option<u32>, usize),
) -> PdfResult<Bytes> {
    let params_key = arena.intern_name(crate::object::PdfName::new("DecodeParms"));
    let filters =
        arena.get_array(filters).ok_or_else(|| PdfError::internal("Filter array not found"))?;
    let params_arr = dict.get(&params_key).and_then(|o| {
        if let Object::Array(ah) = o.resolve(arena) { arena.get_array(ah) } else { None }
    });

    let mut current_data = Bytes::copy_from_slice(data);
    for (i, f_obj) in filters.iter().enumerate() {
        if let Object::Name(fh) = f_obj.resolve(arena) {
            let name =
                arena.get_name(fh).ok_or_else(|| PdfError::internal("Filter name not found"))?;
            let p = params_arr.as_ref().and_then(|a| a.get(i));
            current_data = decode_one(name.as_str(), &current_data, p, arena, rows, depth)?;
        }
    }
    Ok(current_data)
}

/// What `/SMaskInData` (8.9.5.2, Table 89) says about a `/JPXDecode` image's fourth
/// channel.
///
/// Only this filter can carry one: every other image in a PDF describes its transparency
/// in a separate `/SMask` stream, and this one may have it inside the codestream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SoftMaskInData {
    /// 0, the default: whatever alpha the data carries is not part of the image.
    #[default]
    Ignored,
    /// 1: the data carries a soft mask, and the colour is not premultiplied by it.
    Present,
    /// 2: the data carries a soft mask, and the colour **is** premultiplied by it.
    Premultiplied,
}

impl SoftMaskInData {
    /// Whether the image claims to carry its own mask.
    #[must_use]
    pub const fn expects_a_mask(self) -> bool {
        matches!(self, Self::Present | Self::Premultiplied)
    }
}

/// Reads `/SMaskInData` from an image dictionary.
///
/// # Errors
/// Returns the value the file wrote when it is not one of Table 89's three. The caller
/// records it: 8.9.5.2 defines 0, 1 and 2 and nothing else, and reading a `3` as the
/// default is a choice about non-conforming input rather than a fact about the file.
pub fn soft_mask_in_data(dict: &Dict, arena: &PdfArena) -> Result<SoftMaskInData, i64> {
    let key = arena.intern_name(crate::object::PdfName::new("SMaskInData"));
    match dict.get(&key).and_then(|entry| entry.resolve(arena).as_integer()) {
        None | Some(0) => Ok(SoftMaskInData::Ignored),
        Some(1) => Ok(SoftMaskInData::Present),
        Some(2) => Ok(SoftMaskInData::Premultiplied),
        Some(other) => Err(other),
    }
}

/// An image's samples, with the soft mask its own data carried.
pub struct DecodedImage {
    /// The colour samples, in the layout the dictionary or the codestream gives.
    pub samples: Bytes,
    /// One byte of opacity per pixel, when `/SMaskInData` asked for it **and** the
    /// codestream had a channel to give. `None` for both "not asked for" and "asked for
    /// and not there" — the caller knows which it asked and reports the second.
    pub soft_mask: Option<Bytes>,
}

/// Decodes an image stream, keeping the soft mask `/SMaskInData` asks for.
///
/// The same chain [`process_arena_filters`] runs, with one difference: where the last
/// filter is `/JPXDecode` and `in_data` asks for a mask, that step keeps the alpha
/// instead of dropping it. Last, because 7.4.9 puts `/JPXDecode` there — it produces
/// image samples, so nothing can follow it — and because a filter in the middle of a
/// chain has no alpha to speak of.
///
/// # Errors
/// Fails for the reasons the chain does: a filter this engine cannot decode, or data
/// that will not decode with it.
pub fn decode_image(
    data: &[u8],
    dict: &Dict,
    arena: &PdfArena,
    in_data: SoftMaskInData,
) -> PdfResult<DecodedImage> {
    let chain = named_filters(dict, arena);
    if !in_data.expects_a_mask() || chain.last().map(|(name, _)| name.as_str()) != Some("JPXDecode")
    {
        return Ok(DecodedImage {
            samples: process_arena_filters(data, dict, arena)?,
            soft_mask: None,
        });
    }
    let rows = image_rows(dict, arena);
    let mut current = Bytes::copy_from_slice(data);
    let last = chain.len().saturating_sub(1);
    for (i, (name, params)) in chain.iter().enumerate() {
        if i == last {
            let premultiplied = in_data == SoftMaskInData::Premultiplied;
            let (samples, _, mask) = jpx::decode_keeping_alpha(&current, premultiplied)?;
            return Ok(DecodedImage { samples, soft_mask: mask });
        }
        current = decode_one(name, &current, params.as_ref(), arena, rows, 0)?;
    }
    Ok(DecodedImage { samples: current, soft_mask: None })
}

/// The filters a stream names, in order, each with the `/DecodeParms` at its index.
///
/// Both of 7.4.1's forms — one name with one parameter dictionary, or an array of each —
/// flattened to the same shape. An element that is not a name is skipped rather than
/// failing the stream, which is what [`decode_filter_chain`] does with it too.
fn named_filters(dict: &Dict, arena: &PdfArena) -> Vec<(String, Option<Object>)> {
    let filter_key = arena.intern_name(crate::object::PdfName::new("Filter"));
    let params_key = arena.intern_name(crate::object::PdfName::new("DecodeParms"));
    let named = |handle| arena.get_name(handle).map(|n| n.as_str().to_string());
    let Some(filters) = dict.get(&filter_key).map(|o| o.resolve(arena)) else { return Vec::new() };
    let params = dict.get(&params_key).map(|o| o.resolve(arena));
    match filters {
        Object::Name(h) => named(h).map(|name| vec![(name, params)]).unwrap_or_default(),
        Object::Array(ah) => {
            let at = |i: usize| match params.as_ref() {
                Some(Object::Array(ph)) => arena.get_array(*ph).and_then(|a| a.get(i).cloned()),
                _ => None,
            };
            arena
                .get_array(ah)
                .unwrap_or_default()
                .iter()
                .enumerate()
                .filter_map(|(i, item)| Some((named(item.resolve(arena).as_name()?)?, at(i))))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// The image's `/Height`, which only `/CCITTFaxDecode` reads and only without its own.
fn image_rows(dict: &Dict, arena: &PdfArena) -> Option<u32> {
    dict.get(&arena.intern_name(crate::object::PdfName::new("Height")))
        .and_then(|o| o.resolve(arena).as_integer())
        .and_then(|h| u32::try_from(h).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_flate_decode_stream() {
        use flate2::Compression;
        use flate2::write::ZlibEncoder;
        use std::io::Write;

        let arena = PdfArena::new();
        let raw_data = b"Hello fepdf PDF 2.0 Engine!";
        let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(raw_data).unwrap();
        let compressed = encoder.finish().unwrap();

        let decoded = decode_stream("FlateDecode", &compressed, None, &arena).unwrap();
        assert_eq!(&decoded[..], raw_data);
    }

    #[test]
    fn test_unknown_filter_error() {
        let arena = PdfArena::new();
        let result = decode_stream("NonExistentFilter", b"data", None, &arena);
        assert!(result.is_err());
    }

    /// A grey JPEG decodes to **one** component, not three.
    ///
    /// The image dictionary says `/DeviceGray`, `detect_pixel_format` picks `Gray8`, and
    /// the backend then reads one byte per pixel. While this returned RGB it read the
    /// red channel of every third pixel and ran out of buffer two thirds of the way
    /// down — a visible defect on any grey scan, which is most of them.
    #[test]
    fn a_grey_jpeg_decodes_to_one_component_per_pixel() {
        let arena = PdfArena::new();
        let (w, h) = (8_u32, 4_u32);
        let samples: Vec<u8> = (0..w * h).map(|i| (i * 8) as u8).collect();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100)
            .encode(&samples, w, h, image::ExtendedColorType::L8)
            .expect("encodes");

        let decoded = decode_stream("DCTDecode", &jpeg, None, &arena).expect("decodes");
        assert_eq!(
            decoded.len(),
            (w * h) as usize,
            "one byte per pixel, not three: {} bytes for {w}×{h}",
            decoded.len()
        );
        // Lossy at any quality, so the check is that the ramp survived, not that the
        // bytes are identical.
        assert!(decoded[0] < decoded[decoded.len() - 1], "the gradient is still a gradient");
    }

    /// A colour JPEG still decodes to three, which is what `/DeviceRGB` describes.
    #[test]
    fn a_colour_jpeg_still_decodes_to_three() {
        let arena = PdfArena::new();
        let (w, h) = (8_u32, 4_u32);
        let samples: Vec<u8> = (0..w * h * 3).map(|i| (i % 251) as u8).collect();
        let mut jpeg = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 100)
            .encode(&samples, w, h, image::ExtendedColorType::Rgb8)
            .expect("encodes");

        let decoded = decode_stream("DCTDecode", &jpeg, None, &arena).expect("decodes");
        assert_eq!(decoded.len(), (w * h * 3) as usize);
    }

    /// Every name the dispatch table answers to is decoded, and the two questions are
    /// now the same question.
    ///
    /// `is_decoded` used to be a hand-written second list beside the dispatch, and this
    /// test compared them by asking the decoder itself about nineteen names. It is
    /// derived from `filter_for` now, so what is left to check is that a name the table
    /// does not know is refused *by name* — the defect that made `/AHx` unreadable was a
    /// dispatch that had not heard of it, not one that could not decode it.
    #[test]
    fn a_filter_the_table_does_not_know_is_refused_by_name() {
        let arena = PdfArena::new();
        for name in ["XXXDecode", "Crypt", "NoSuchDecode"] {
            assert!(!is_decoded(name), "{name} has no unit");
            let Err(crate::error::PdfError::Filter { message, filter }) =
                decode_stream(name, b"\x01\x02\x03\x04", None, &arena)
            else {
                panic!("{name} must be refused");
            };
            assert_eq!(filter, name, "refused by its own name");
            assert!(message.starts_with("Unsupported filter"), "{message}");
        }
        for name in ["FlateDecode", "Fl", "AHx", "A85", "RL", "CCF", "DCT", "JBIG2Decode"] {
            assert!(is_decoded(name), "{name} has a unit");
        }
    }
}
