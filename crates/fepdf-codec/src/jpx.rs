//! `/JPXDecode` (7.4.9) — JPEG 2000, the codec of archived and high-compression scans.
//!
//! **This is the one filter whose output layout is in the data rather than in the image
//! dictionary**, and the standard says so: 7.4.9 makes `/ColorSpace` *optional* for a
//! JPX image, and where it is present it overrides whatever the codestream declares.
//! Every other image in a PDF describes itself in its dictionary; this one may not.
//!
//! So this module answers two questions rather than one. [`JpxFilter`] decodes, like any
//! other filter. [`layout`] reads the codestream's header and reports how many components
//! a sample has, which is what the interpreter needs when the dictionary is silent — and
//! without it a greyscale JPX would be read three bytes at a time, which is the defect
//! `DCTDecode` was found committing on 160 images.
//!
//! Both the raw codestream and the JP2 container occur in PDF, and `hayro-jpeg2000`
//! reads both.
//!
//! **`/SMaskInData` (Table 89) decides what happens to a fourth channel.** Its default is
//! 0 — *ignore any alpha the codestream carries* — and for as long as that was the only
//! behaviour, a file asking for 1 or 2 got the default silently and a transparent image
//! was drawn opaque. [`decode_keeping_alpha`] is the other answer: the alpha comes back
//! beside the colour, and the model's `filters::decode_image` turns it into
//! the soft mask the image dictionary said was in there.
//!
//! The two are one function with a flag rather than two decoders, because the split is
//! the same work either way — `data_u8` interleaves every component, so an alpha channel
//! is dropped or kept at the same place.

use crate::CodecError;
use crate::CodecResult;
use crate::{DecodingFilter, FilterContext};
use bytes::Bytes;
use hayro_jpeg2000::{ColorSpace, DecodeSettings, DecoderContext, Image};

/// How a JPEG 2000 image's samples are laid out: one byte per component, in the colour
/// space the component count implies. The model maps it to its own pixel format.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Layout {
    /// One component: grey.
    Gray8,
    /// Three components: RGB.
    Rgb8,
    /// Four components: CMYK.
    Cmyk8,
}

/// The unit [`crate::filter_for`] hands `/JPXDecode` to.
pub struct JpxFilter;

impl DecodingFilter for JpxFilter {
    fn decode(&self, input: &[u8], _cx: &FilterContext<'_>) -> CodecResult<Bytes> {
        decode(input).map(|(samples, _)| samples)
    }
}

/// Decodes a JPEG 2000 image, returning its samples and the layout they are in.
///
/// Any alpha the codestream carries is dropped, which is what `/SMaskInData` 0 — the
/// default — asks for. [`decode_keeping_alpha`] is the same decode for a file that asks
/// for 1 or 2.
///
/// # Errors
/// Fails when the codestream does not parse or decode.
pub fn decode(input: &[u8]) -> CodecResult<(Bytes, Layout)> {
    decode_keeping_alpha(input, false).map(|(samples, format, _)| (samples, format))
}

/// Decodes a JPEG 2000 image, keeping the extra channel as a soft mask.
///
/// Returns the colour samples, their layout, and the alpha — `None` when the codestream
/// has no channel beyond its colour space's, which is a file claiming a mask it did not
/// encode and is the caller's to report.
///
/// `premultiplied` is `/SMaskInData` 2: the colour has already been multiplied by the
/// alpha, and the backends here take straight alpha, so it is divided back out. A pixel
/// whose alpha is zero has no colour to recover — every product is zero — and stays
/// black rather than being invented.
///
/// # Errors
/// Fails when the codestream does not parse or decode.
pub fn decode_keeping_alpha(
    input: &[u8],
    premultiplied: bool,
) -> CodecResult<(Bytes, Layout, Option<Bytes>)> {
    let image =
        Image::new(input, &DecodeSettings::default()).map_err(|e| refuse(&format!("{e:?}")))?;
    let colours = usize::from(image.color_space().num_channels());
    let format = format_of(image.color_space())
        .ok_or_else(|| refuse(&format!("{colours} components is not a layout PDF describes")))?;

    let mut context = DecoderContext::default();
    let decoded = image.decode(&mut context).map_err(|e| refuse(&format!("{e:?}")))?;

    let stride = decoded.components().len();
    if stride <= colours {
        return Ok((Bytes::from(decoded.data_u8()), format, None));
    }

    // `data_u8` interleaves every component, so the split is one pass whether the alpha
    // is being kept or thrown away.
    let interleaved = decoded.data_u8();
    let mut samples = Vec::with_capacity(interleaved.len() / stride * colours);
    let mut alpha = Vec::with_capacity(interleaved.len() / stride);
    for pixel in interleaved.chunks_exact(stride) {
        let (Some(channels), Some(&opacity)) = (pixel.get(..colours), pixel.get(colours)) else {
            continue;
        };
        for channel in channels {
            samples.push(if premultiplied { unmultiply(*channel, opacity) } else { *channel });
        }
        alpha.push(opacity);
    }
    Ok((Bytes::from(samples), format, Some(Bytes::from(alpha))))
}

/// One channel of a premultiplied pixel, divided back out (`/SMaskInData` 2).
fn unmultiply(channel: u8, opacity: u8) -> u8 {
    if opacity == 0 {
        return 0;
    }
    let recovered = u32::from(channel) * 255 / u32::from(opacity);
    u8::try_from(recovered.min(255)).unwrap_or(255)
}

/// How many components a sample of this codestream has, without decoding it.
///
/// What the interpreter needs when the image dictionary omits `/ColorSpace`, which
/// 7.4.9 permits for this filter and no other. Reading the header is cheap; decoding
/// the image to find out how to read the image is not.
#[must_use]
pub fn layout(input: &[u8]) -> Option<Layout> {
    let image = Image::new(input, &DecodeSettings::default()).ok()?;
    format_of(image.color_space())
}

/// The layout PDF describes for a JPEG 2000 colour space.
///
/// An ICC-based or unknown space is taken by its *channel count*, because that is what
/// decides how the samples are read — the same reasoning `[/ICCBased …]` gets in an
/// image dictionary, where `/N` answers and the family name does not.
fn format_of(space: &ColorSpace) -> Option<Layout> {
    match space.num_channels() {
        1 => Some(Layout::Gray8),
        3 => Some(Layout::Rgb8),
        4 => Some(Layout::Cmyk8),
        _ => None,
    }
}

fn refuse(why: &str) -> CodecError {
    CodecError { filter: "JPXDecode".into(), message: why.to_string().into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Data that is not a codestream is refused by name, not decoded into noise.
    #[test]
    fn a_stream_that_is_not_jpeg_2000_is_refused() {
        let err = decode(&[0xDE, 0xAD, 0xBE, 0xEF]).expect_err("not jpx");
        let CodecError { filter, .. } = err;
        assert_eq!(filter, "JPXDecode");
        assert!(layout(&[0xDE, 0xAD, 0xBE, 0xEF]).is_none());
    }

    /// The layout is a question about the header, so it costs no decode and answers for
    /// a codestream the image dictionary says nothing about.
    #[test]
    fn the_layout_comes_from_the_codestream() {
        // A minimal SIZ: three components makes an RGB layout, one makes grey.
        assert_eq!(format_of(&ColorSpace::Gray), Some(Layout::Gray8));
        assert_eq!(format_of(&ColorSpace::RGB), Some(Layout::Rgb8));
        assert_eq!(format_of(&ColorSpace::CMYK), Some(Layout::Cmyk8));
        assert_eq!(
            format_of(&ColorSpace::Icc { profile: Vec::new(), num_channels: 1 }),
            Some(Layout::Gray8),
            "an ICC space is read by its channel count, as `[/ICCBased …]` is by its /N"
        );
        assert_eq!(format_of(&ColorSpace::Unknown { num_channels: 2 }), None);
    }
}
