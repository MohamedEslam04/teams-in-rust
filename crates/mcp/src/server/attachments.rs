//! What `read_attachment` hands to the AI, from bytes the gateway fetched (docs/designs/
//! mcp-attachments-and-transcripts.md, slice A2): an image decoded under fixed limits, scaled down
//! to [`MAX_SIDE`] and encoded again as PNG or JPEG, never larger than [`MAX_OUTPUT_BYTES`]. Pure:
//! no network, no policy.

use crate::gateway::AttachmentFailure;
use base64::Engine as _;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageError, ImageFormat, ImageReader, Limits};
use std::io::Cursor;

/// The longest side of a picture the AI gets, in pixels. Larger ones are scaled down, keeping the
/// aspect ratio: AI apps scale a picture to about this size anyway (Claude's vision guidance names
/// 1568), so more pixels only cost tokens.
pub const MAX_SIDE: u32 = 1568;
/// The most bytes of one encoded picture the AI gets (before base64). Below the 5 MB per image
/// that AI apps accept, with room for the base64 overhead.
pub const MAX_OUTPUT_BYTES: usize = 3 * 1024 * 1024;
/// The largest picture that is decoded at all, per side, and the memory its decoder may take: a
/// small file that unpacks to a huge picture (a decompression bomb) is refused, not decoded.
const MAX_DECODE_SIDE: u32 = 12_000;
const MAX_DECODE_ALLOC: u64 = 192 * 1024 * 1024;
/// JPEG quality: for photos, and the fallback when a PNG is over [`MAX_OUTPUT_BYTES`].
const JPEG_QUALITY: u8 = 85;
const JPEG_FALLBACK_QUALITY: u8 = 70;

/// A picture ready for an MCP image block.
#[derive(Debug, Clone)]
pub struct PreparedImage {
    pub bytes: Vec<u8>,
    /// `image/png` or `image/jpeg`.
    pub mime: &'static str,
    /// The pixel size of the picture as it was sent.
    pub width: u32,
    pub height: u32,
    /// The pixel size the AI gets (the same unless it was scaled down).
    pub out_width: u32,
    pub out_height: u32,
}

impl PreparedImage {
    /// The picture as base64, for the image block.
    pub fn base64(&self) -> String {
        base64::engine::general_purpose::STANDARD.encode(&self.bytes)
    }

    /// `800x600`, or `4000x3000, scaled to 1568x1176`.
    pub fn size_text(&self) -> String {
        if (self.width, self.height) == (self.out_width, self.out_height) {
            format!("{}x{}", self.width, self.height)
        } else {
            format!(
                "{}x{}, scaled to {}x{}",
                self.width, self.height, self.out_width, self.out_height
            )
        }
    }
}

// `Limits` is non-exhaustive: it can only be built from its default.
#[allow(clippy::field_reassign_with_default)]
fn decode_limits() -> Limits {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_DECODE_SIDE);
    limits.max_image_height = Some(MAX_DECODE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC);
    limits
}

fn encode(img: &DynamicImage, format: ImageFormat, quality: u8) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let done = match format {
        ImageFormat::Jpeg => {
            img.write_with_encoder(JpegEncoder::new_with_quality(&mut out, quality))
        }
        _ => img.write_to(Cursor::new(&mut out), ImageFormat::Png),
    };
    done.inspect_err(|err| tracing::warn!(%err, "mcp: encoding an image failed"))
        .ok()
        .map(|()| out)
}

/// Decodes an image (PNG, JPEG, GIF or WebP; a GIF gives its first frame), scales it down to
/// [`MAX_SIDE`] and encodes it again: a JPEG stays JPEG, anything else becomes PNG (sharp text in
/// screenshots), and a PNG over [`MAX_OUTPUT_BYTES`] becomes JPEG. Bytes that are not such an image
/// are [`AttachmentFailure::Unreadable`]; a picture over the decode limits, or still over the
/// output cap as JPEG, is [`AttachmentFailure::TooLarge`]. The picture itself is not changed
/// otherwise.
pub fn prepare_image(raw: &[u8]) -> Result<PreparedImage, AttachmentFailure> {
    let mut reader = ImageReader::new(Cursor::new(raw))
        .with_guessed_format()
        .map_err(|_| AttachmentFailure::Unreadable)?;
    let format = match reader.format() {
        Some(f @ (ImageFormat::Png | ImageFormat::Jpeg | ImageFormat::Gif | ImageFormat::WebP)) => {
            f
        }
        _ => return Err(AttachmentFailure::Unreadable),
    };
    reader.limits(decode_limits());
    let img = reader.decode().map_err(|e| match e {
        ImageError::Limits(_) => AttachmentFailure::TooLarge,
        _ => AttachmentFailure::Unreadable,
    })?;
    let first = if format == ImageFormat::Jpeg {
        ImageFormat::Jpeg
    } else {
        ImageFormat::Png
    };
    finish(img, first)
}

/// A picture from raw RGB pixels, `width` x `height` (a frame of a video): scaled down to
/// [`MAX_SIDE`] and encoded as JPEG, never larger than [`MAX_OUTPUT_BYTES`]. Pixels that do not
/// fill that size are [`AttachmentFailure::Unreadable`].
pub fn prepare_rgb(
    width: u32,
    height: u32,
    rgb: Vec<u8>,
) -> Result<PreparedImage, AttachmentFailure> {
    let img = image::RgbImage::from_raw(width, height, rgb).ok_or(AttachmentFailure::Unreadable)?;
    finish(DynamicImage::ImageRgb8(img), ImageFormat::Jpeg)
}

/// Scales a decoded picture down to [`MAX_SIDE`] and encodes it, `first` (PNG or JPEG) first,
/// then JPEG when that is over [`MAX_OUTPUT_BYTES`].
fn finish(img: DynamicImage, first: ImageFormat) -> Result<PreparedImage, AttachmentFailure> {
    let (width, height) = (img.width(), img.height());
    if width == 0 || height == 0 {
        return Err(AttachmentFailure::Unreadable);
    }
    let img = if width.max(height) > MAX_SIDE {
        img.resize(MAX_SIDE, MAX_SIDE, FilterType::Triangle)
    } else {
        img
    };
    let mut attempts = vec![
        (first, JPEG_QUALITY),
        (ImageFormat::Jpeg, JPEG_FALLBACK_QUALITY),
    ];
    if first == ImageFormat::Png {
        attempts.insert(1, (ImageFormat::Jpeg, JPEG_QUALITY));
    }
    for (format, quality) in attempts {
        let Some(bytes) = encode(&img, format, quality) else {
            return Err(AttachmentFailure::Unreadable);
        };
        if bytes.len() <= MAX_OUTPUT_BYTES {
            return Ok(PreparedImage {
                bytes,
                mime: if format == ImageFormat::Jpeg {
                    "image/jpeg"
                } else {
                    "image/png"
                },
                width,
                height,
                out_width: img.width(),
                out_height: img.height(),
            });
        }
    }
    Err(AttachmentFailure::TooLarge)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgb, RgbImage, Rgba, RgbaImage};

    fn png(img: DynamicImage) -> Vec<u8> {
        let mut out = Vec::new();
        img.write_to(Cursor::new(&mut out), ImageFormat::Png)
            .unwrap();
        out
    }

    fn solid(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgb8(RgbImage::from_pixel(w, h, Rgb([200, 30, 30])))
    }

    fn decoded(p: &PreparedImage) -> DynamicImage {
        image::load_from_memory(&p.bytes).unwrap()
    }

    #[test]
    fn a_small_png_stays_a_png_of_the_same_size() {
        let p = prepare_image(&png(solid(800, 600))).unwrap();
        assert_eq!(p.mime, "image/png");
        assert_eq!(
            (p.width, p.height, p.out_width, p.out_height),
            (800, 600, 800, 600)
        );
        assert_eq!(p.size_text(), "800x600");
        let back = decoded(&p);
        assert_eq!((back.width(), back.height()), (800, 600));
    }

    #[test]
    fn a_large_picture_is_scaled_down_to_the_cap_keeping_its_shape() {
        let p = prepare_image(&png(solid(4000, 2000))).unwrap();
        assert_eq!((p.out_width, p.out_height), (MAX_SIDE, MAX_SIDE / 2));
        assert_eq!(p.size_text(), "4000x2000, scaled to 1568x784");
        let back = decoded(&p);
        assert_eq!((back.width(), back.height()), (MAX_SIDE, MAX_SIDE / 2));
        let tall = prepare_image(&png(solid(1000, 3136))).unwrap();
        assert_eq!((tall.out_width, tall.out_height), (500, MAX_SIDE));
    }

    #[test]
    fn a_jpeg_stays_jpeg() {
        let mut jpeg = Vec::new();
        solid(640, 480)
            .write_with_encoder(JpegEncoder::new_with_quality(&mut jpeg, 90))
            .unwrap();
        let p = prepare_image(&jpeg).unwrap();
        assert_eq!(p.mime, "image/jpeg");
        assert_eq!((p.out_width, p.out_height), (640, 480));
    }

    #[test]
    fn a_png_too_big_for_the_output_cap_becomes_jpeg_and_the_output_is_always_under_it() {
        // Noise does not compress: as PNG this is far over the cap.
        let mut seed: u32 = 1;
        let noise = RgbaImage::from_fn(1200, 1200, |_, _| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [a, b, c, d] = seed.to_le_bytes();
            Rgba([a, b, c, d])
        });
        let raw = png(DynamicImage::ImageRgba8(noise));
        assert!(
            raw.len() > MAX_OUTPUT_BYTES,
            "the fixture must be over the cap"
        );
        match prepare_image(&raw) {
            Ok(p) => {
                assert_eq!(p.mime, "image/jpeg");
                assert!(p.bytes.len() <= MAX_OUTPUT_BYTES);
            }
            Err(e) => assert_eq!(e, AttachmentFailure::TooLarge),
        }
    }

    #[test]
    fn bytes_that_are_not_a_picture_are_unreadable() {
        for raw in [
            &b""[..],
            &b"not an image at all"[..],
            &b"%PDF-1.7 a file"[..],
            // A PNG signature with nothing after it.
            &[0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a][..],
        ] {
            assert_eq!(
                prepare_image(raw).unwrap_err(),
                AttachmentFailure::Unreadable,
                "{raw:?}"
            );
        }
    }

    #[test]
    fn a_picture_over_the_decode_limit_is_refused_before_it_is_decoded() {
        // 12001 pixels wide: a header says it, and the decoder refuses before unpacking.
        let raw = png(solid(MAX_DECODE_SIDE + 1, 1));
        assert_eq!(
            prepare_image(&raw).unwrap_err(),
            AttachmentFailure::TooLarge
        );
    }

    #[test]
    fn base64_is_the_standard_alphabet_with_padding() {
        let p = PreparedImage {
            bytes: vec![0xfb, 0xff],
            mime: "image/png",
            width: 1,
            height: 1,
            out_width: 1,
            out_height: 1,
        };
        assert_eq!(p.base64(), "+/8=");
    }
}
