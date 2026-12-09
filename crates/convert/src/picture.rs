//! Pictures to PNG, JPG or WebP with the `image` crate. JPG has no transparency, so a picture
//! with some is laid on white first. WebP is lossless (`image` writes no lossy WebP). An animated
//! GIF becomes its first frame.

use crate::{Error, Format, Result};
use image::codecs::jpeg::JpegEncoder;
use image::{DynamicImage, ExtendedColorType, ImageEncoder, ImageFormat, Rgb, RgbImage};
use std::io::Cursor;

/// JPEG quality of a converted picture: visually the same, much smaller than a PNG.
const JPG_QUALITY: u8 = 92;

pub(crate) fn convert(bytes: Vec<u8>, format: Format) -> Result<Vec<u8>> {
    let target = match format {
        Format::Png => ImageFormat::Png,
        Format::Jpg => ImageFormat::Jpeg,
        Format::WebP => ImageFormat::WebP,
        _ => return Ok(bytes),
    };
    if image::guess_format(&bytes).ok() == Some(target) {
        return Ok(bytes);
    }
    let picture = image::load_from_memory(&bytes).map_err(|e| Error::Decode(e.to_string()))?;
    let bad = |e: image::ImageError| Error::Encode(e.to_string());
    let mut out = Cursor::new(Vec::new());
    match format {
        Format::Jpg => {
            let rgb = on_white(&picture);
            JpegEncoder::new_with_quality(&mut out, JPG_QUALITY)
                .write_image(
                    rgb.as_raw(),
                    rgb.width(),
                    rgb.height(),
                    ExtendedColorType::Rgb8,
                )
                .map_err(bad)?;
        }
        Format::WebP => {
            // 8-bit colour with or without transparency is what the WebP writer takes.
            let plain = if picture.color().has_alpha() {
                DynamicImage::ImageRgba8(picture.to_rgba8())
            } else {
                DynamicImage::ImageRgb8(picture.to_rgb8())
            };
            plain.write_to(&mut out, target).map_err(bad)?;
        }
        _ => picture.write_to(&mut out, target).map_err(bad)?,
    }
    Ok(out.into_inner())
}

/// The picture with its transparent parts blended onto white.
fn on_white(picture: &DynamicImage) -> RgbImage {
    let rgba = picture.to_rgba8();
    let mut out = RgbImage::new(rgba.width(), rgba.height());
    for (x, y, p) in rgba.enumerate_pixels() {
        let alpha = p[3] as u32;
        let blend = |c: u8| ((c as u32 * alpha + 255 * (255 - alpha) + 127) / 255) as u8;
        out.put_pixel(x, y, Rgb([blend(p[0]), blend(p[1]), blend(p[2])]));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    /// A 24 x 16 picture, half red and half blue, as `format` (opaque unless `alpha` is below 255).
    fn picture(format: ImageFormat, alpha: u8) -> Vec<u8> {
        let img = RgbaImage::from_fn(24, 16, |x, _| {
            if x < 12 {
                Rgba([255, 0, 0, alpha])
            } else {
                Rgba([0, 0, 255, alpha])
            }
        });
        let mut out = Cursor::new(Vec::new());
        // JPEG takes no alpha channel.
        let img = match format {
            ImageFormat::Jpeg => DynamicImage::ImageRgb8(DynamicImage::ImageRgba8(img).to_rgb8()),
            _ => DynamicImage::ImageRgba8(img),
        };
        img.write_to(&mut out, format).unwrap();
        out.into_inner()
    }

    fn pixel(bytes: &[u8], x: u32, y: u32) -> [u8; 4] {
        image::load_from_memory(bytes)
            .unwrap()
            .to_rgba8()
            .get_pixel(x, y)
            .0
    }

    #[test]
    fn a_png_becomes_a_jpg_and_a_webp_that_decode_back() {
        let png = picture(ImageFormat::Png, 255);
        for (format, kind) in [
            (Format::Jpg, ImageFormat::Jpeg),
            (Format::WebP, ImageFormat::WebP),
        ] {
            let out = convert(png.clone(), format).unwrap();
            assert_eq!(image::guess_format(&out).unwrap(), kind);
            let img = image::load_from_memory(&out).unwrap();
            assert_eq!((img.width(), img.height()), (24, 16));
            let red = pixel(&out, 2, 2);
            assert!(red[0] > 200 && red[1] < 60 && red[2] < 60, "{red:?}");
            let blue = pixel(&out, 20, 2);
            assert!(blue[2] > 200 && blue[0] < 60, "{blue:?}");
        }
    }

    #[test]
    fn a_jpg_and_a_webp_become_a_png() {
        for source in [
            ImageFormat::Jpeg,
            ImageFormat::WebP,
            ImageFormat::Gif,
            ImageFormat::Bmp,
        ] {
            let out = convert(picture(source, 255), Format::Png).unwrap();
            assert_eq!(
                image::guess_format(&out).unwrap(),
                ImageFormat::Png,
                "{source:?}"
            );
            let img = image::load_from_memory(&out).unwrap();
            assert_eq!((img.width(), img.height()), (24, 16), "{source:?}");
        }
    }

    #[test]
    fn a_picture_already_in_the_format_is_kept_byte_for_byte() {
        let png = picture(ImageFormat::Png, 255);
        assert_eq!(convert(png.clone(), Format::Png).unwrap(), png);
        let jpg = picture(ImageFormat::Jpeg, 255);
        assert_eq!(convert(jpg.clone(), Format::Jpg).unwrap(), jpg);
    }

    #[test]
    fn transparency_goes_onto_white_in_a_jpg_and_stays_in_a_webp() {
        let clear = picture(ImageFormat::Png, 0);
        let jpg = convert(clear.clone(), Format::Jpg).unwrap();
        let p = pixel(&jpg, 2, 2);
        assert!(p[0] > 245 && p[1] > 245 && p[2] > 245, "{p:?}");
        let webp = convert(clear, Format::WebP).unwrap();
        assert_eq!(pixel(&webp, 2, 2)[3], 0);
    }

    #[test]
    fn a_file_that_is_not_a_picture_is_an_error() {
        assert!(convert(b"%PDF-1.7 not a picture".to_vec(), Format::Png).is_err());
    }
}
