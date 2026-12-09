//! A BGRA picture (what GDI and Windows Graphics Capture hand back) as an I420 frame of a fixed
//! size, for the Windows screen and window capture (`super::win_capture`): scaled to fit, its
//! shape kept with black borders, as GStreamer's `videoscale add-borders=true` does on the other
//! systems.

use super::{I420Frame, rgb_to_yuv};

/// Where a `source`-sized picture goes in an `out` frame: the largest rectangle of its shape that
/// fits (larger or smaller than the source), centred, as `(x, y, width, height)` with every value
/// even so the 2x2 chroma blocks line up.
pub(crate) fn letterbox(source: (u32, u32), out: (u32, u32)) -> (u32, u32, u32, u32) {
    let (sw, sh) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (ow, oh) = (u64::from(out.0 & !1), u64::from(out.1 & !1));
    let (w, h) = if sw * oh >= sh * ow {
        (ow, ow * sh / sw)
    } else {
        (oh * sw / sh, oh)
    };
    let even = |v: u64, max: u64| (v & !1).clamp(2.min(max), max) as u32;
    let (w, h) = (even(w, ow), even(h, oh));
    (
        (((out.0 & !1) - w) / 2) & !1,
        (((out.1 & !1) - h) / 2) & !1,
        w,
        h,
    )
}

/// `bgra` (`source` wide and high, 4 bytes a pixel, blue first, rows top to bottom with no
/// padding) as an `out`-sized I420 frame: scaled into [`letterbox`]'s rectangle, each output
/// pixel the average of the source pixels it covers, black around it. BT.601, limited range.
/// `out` must be even; a buffer too short for `source` gives a black frame.
#[cfg(test)]
pub(crate) fn to_i420(bgra: &[u8], source: (u32, u32), out: (u32, u32)) -> I420Frame {
    Scaler::default().convert(bgra, source, out)
}

/// [`to_i420`] with what it works out for a pair of sizes kept between frames: a capture
/// converts every frame at the same sizes, so only the frame itself is allocated each time.
#[derive(Debug, Default)]
pub(crate) struct Scaler {
    /// The sizes `cols` and `rows` were made for: (source, out).
    sizes: Option<((u32, u32), (u32, u32))>,
    /// The source columns (rows) each output column (row) averages, as `start..end`.
    cols: Vec<(usize, usize)>,
    rows: Vec<(usize, usize)>,
    /// The RGB sums of each 2x2 block of the row pair being made, for its chroma.
    blocks: Vec<[u32; 3]>,
}

/// The source columns (rows) output column (row) `i` of `n` averages: at least one.
fn spans(n: usize, src: usize) -> Vec<(usize, usize)> {
    (0..n)
        .map(|i| {
            let a = (i * src / n).min(src - 1);
            (a, ((i + 1) * src / n).clamp(a + 1, src))
        })
        .collect()
}

impl Scaler {
    /// `bgra` as an `out`-sized I420 frame, as [`to_i420`] describes.
    pub(crate) fn convert(
        &mut self,
        bgra: &[u8],
        source: (u32, u32),
        out: (u32, u32),
    ) -> I420Frame {
        let (ow, oh) = (out.0 as usize, out.1 as usize);
        let mut data = vec![128u8; I420Frame::len_for(ow, oh)];
        let (luma, chroma) = data.split_at_mut(ow * oh);
        luma.fill(16);
        let (u, v) = chroma.split_at_mut(ow * oh / 4);
        let (sw, sh) = (source.0 as usize, source.1 as usize);
        if sw == 0 || sh == 0 || bgra.len() < sw * sh * 4 {
            return I420Frame {
                width: ow,
                height: oh,
                data,
            };
        }
        let (x0, y0, w, h) = letterbox(source, out);
        let (x0, y0, w, h) = (x0 as usize, y0 as usize, w as usize, h as usize);
        if self.sizes != Some((source, out)) {
            self.sizes = Some((source, out));
            self.cols = spans(w, sw);
            self.rows = spans(h, sh);
            self.blocks = vec![[0u32; 3]; w / 2];
        }
        let (cols, rows, blocks) = (&self.cols, &self.rows, &mut self.blocks);
        for (dy, &(r0, r1)) in rows.iter().enumerate() {
            if dy.is_multiple_of(2) {
                blocks.fill([0; 3]);
            }
            let line = &mut luma[(y0 + dy) * ow + x0..][..w];
            for (dx, (l, &(c0, c1))) in line.iter_mut().zip(cols).enumerate() {
                let mut sum = [0u32; 3];
                for row in bgra[r0 * sw * 4..r1 * sw * 4].chunks_exact(sw * 4) {
                    for &[b, g, r, _] in row[c0 * 4..c1 * 4].as_chunks::<4>().0 {
                        sum[0] += u32::from(r);
                        sum[1] += u32::from(g);
                        sum[2] += u32::from(b);
                    }
                }
                let n = ((r1 - r0) * (c1 - c0)) as u32;
                let rgb = sum.map(|s| ((s + n / 2) / n) as u8);
                *l = rgb_to_yuv(rgb)[0];
                for (b, c) in blocks[dx / 2].iter_mut().zip(rgb) {
                    *b += u32::from(c);
                }
            }
            if !dy.is_multiple_of(2) {
                let at = (y0 + dy) / 2 * (ow / 2) + x0 / 2;
                for (i, b) in blocks.iter().enumerate() {
                    let [_, cu, cv] = rgb_to_yuv(b.map(|s| ((s + 2) / 4) as u8));
                    u[at + i] = cu;
                    v[at + i] = cv;
                }
            }
        }
        I420Frame {
            width: ow,
            height: oh,
            data,
        }
    }
}

/// `bgra` (`source` wide and high, as [`to_i420`] takes it) shrunk to fit within `max`, its shape
/// kept, as RGBA rows top to bottom: a picture for the Share picker. Each output pixel is the
/// average of the source pixels it covers; a picture smaller than `max` keeps its size. `None`
/// for an empty picture or a buffer too short for `source`.
pub(crate) fn thumbnail(
    bgra: &[u8],
    source: (u32, u32),
    max: (u32, u32),
) -> Option<((u32, u32), Vec<u8>)> {
    let (sw, sh) = (source.0 as usize, source.1 as usize);
    if sw == 0 || sh == 0 || max.0 == 0 || max.1 == 0 || bgra.len() < sw * sh * 4 {
        return None;
    }
    let scale = f64::min(
        1.0,
        f64::min(
            f64::from(max.0) / f64::from(source.0),
            f64::from(max.1) / f64::from(source.1),
        ),
    );
    let w = ((f64::from(source.0) * scale) as usize).clamp(1, sw);
    let h = ((f64::from(source.1) * scale) as usize).clamp(1, sh);
    let (cols, rows) = (spans(w, sw), spans(h, sh));
    let mut out = Vec::with_capacity(w * h * 4);
    for &(r0, r1) in &rows {
        for &(c0, c1) in &cols {
            let mut sum = [0u32; 3];
            for row in bgra[r0 * sw * 4..r1 * sw * 4].chunks_exact(sw * 4) {
                for &[b, g, r, _] in row[c0 * 4..c1 * 4].as_chunks::<4>().0 {
                    sum[0] += u32::from(r);
                    sum[1] += u32::from(g);
                    sum[2] += u32::from(b);
                }
            }
            let n = ((r1 - r0) * (c1 - c0)) as u32;
            out.extend(sum.map(|s| ((s + n / 2) / n) as u8));
            out.push(255);
        }
    }
    Some(((w as u32, h as u32), out))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A `w` x `h` BGRA picture, pixel `(x, y)` coloured `rgb(x, y)`.
    fn picture(w: u32, h: u32, rgb: impl Fn(u32, u32) -> [u8; 3]) -> Vec<u8> {
        let mut out = Vec::new();
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = rgb(x, y);
                out.extend([b, g, r, 255]);
            }
        }
        out
    }

    const WHITE: [u8; 3] = [255, 255, 255];
    const BLACK: [u8; 3] = [0, 0, 0];

    #[test]
    fn a_picture_of_the_frames_shape_fills_it() {
        assert_eq!(letterbox((1920, 1080), (1280, 720)), (0, 0, 1280, 720));
        assert_eq!(letterbox((1280, 720), (1280, 720)), (0, 0, 1280, 720));
        // A smaller screen is enlarged to fit.
        assert_eq!(letterbox((640, 360), (1280, 720)), (0, 0, 1280, 720));
    }

    #[test]
    fn another_shape_gets_black_borders_centred() {
        // 4:3 into 16:9: bars left and right.
        assert_eq!(letterbox((1024, 768), (1280, 720)), (160, 0, 960, 720));
        // An ultra-wide screen: bars top and bottom.
        assert_eq!(letterbox((3840, 1080), (1280, 720)), (0, 180, 1280, 360));
        // A portrait screen: 405 wide, rounded down to even, at an even x.
        assert_eq!(letterbox((1080, 1920), (1280, 720)), (438, 0, 404, 720));
    }

    #[test]
    fn the_rectangle_is_even_and_inside_the_frame() {
        for source in [
            (1, 1),
            (3, 7),
            (1366, 768),
            (2560, 1600),
            (7680, 4320),
            (5, 1000),
        ] {
            for out in [(2, 2), (960, 540), (1280, 720), (1278, 718)] {
                let (x, y, w, h) = letterbox(source, out);
                assert!(
                    [x, y, w, h].iter().all(|v| v.is_multiple_of(2)),
                    "{source:?} {out:?}"
                );
                assert!(w >= 2 && h >= 2, "{source:?} {out:?}");
                assert!(x + w <= out.0 && y + h <= out.1, "{source:?} {out:?}");
            }
        }
    }

    #[test]
    fn bgra_becomes_bt601_limited_range() {
        // Blue first in memory: this is red.
        let red = [0u8, 0, 255, 255].repeat(4);
        let f = to_i420(&red, (2, 2), (2, 2));
        assert_eq!(rgb_to_yuv([255, 0, 0]), [82, 90, 240]);
        assert_eq!(f.planes(), (&[82u8; 4][..], &[90u8][..], &[240u8][..]));
        let f = to_i420(&picture(2, 2, |_, _| WHITE), (2, 2), (2, 2));
        assert_eq!(f.planes(), (&[235u8; 4][..], &[128u8][..], &[128u8][..]));
    }

    #[test]
    fn every_output_pixel_and_block_keeps_its_own_colour() {
        // Four 2x2 blocks, each its own colour, at the same size.
        let colours = [[255, 0, 0], [0, 255, 0], [0, 0, 255], WHITE];
        let colour = |x: u32, y: u32| colours[(y / 2 * 2 + x / 2) as usize];
        let f = to_i420(&picture(4, 4, colour), (4, 4), (4, 4));
        let (y, u, v) = f.planes();
        for row in 0..4 {
            for col in 0..4 {
                assert_eq!(
                    y[row * 4 + col],
                    rgb_to_yuv(colour(col as u32, row as u32))[0]
                );
            }
        }
        for (i, c) in colours.iter().enumerate() {
            let [_, cu, cv] = rgb_to_yuv(*c);
            assert_eq!((u[i], v[i]), (cu, cv), "block {i}");
        }
    }

    #[test]
    fn shrinking_averages_what_each_pixel_covers() {
        // Left half black, right half white, 4x4 into 2x2: one black and one white column.
        let f = to_i420(
            &picture(4, 4, |x, _| if x < 2 { BLACK } else { WHITE }),
            (4, 4),
            (2, 2),
        );
        let (y, u, v) = f.planes();
        assert_eq!(y, [16, 235, 16, 235]);
        // The block's chroma is the average grey's: none.
        assert_eq!((u, v), (&[128u8][..], &[128u8][..]));
        // Stripes one pixel wide average to grey, not to every other column.
        let f = to_i420(
            &picture(4, 2, |x, _| if x.is_multiple_of(2) { BLACK } else { WHITE }),
            (4, 2),
            (2, 2),
        );
        assert!(f.planes().0.iter().all(|&l| l == rgb_to_yuv([128; 3])[0]));
    }

    #[test]
    fn the_borders_are_black() {
        // A white 8x2 (4:1) screen in an 8x8 frame: rows 2 and 3 (even y), black elsewhere.
        let f = to_i420(&picture(8, 2, |_, _| WHITE), (8, 2), (8, 8));
        let (y, u, v) = f.planes();
        for (row, line) in y.as_chunks::<8>().0.iter().enumerate() {
            let want = if (2..4).contains(&row) { 235 } else { 16 };
            assert!(line.iter().all(|&l| l == want), "row {row}: {line:?}");
        }
        assert!(u.iter().chain(v).all(|&c| c == 128));
        // A red one: only its chroma row carries red's chroma.
        let f = to_i420(&picture(8, 2, |_, _| [255, 0, 0]), (8, 2), (8, 8));
        let (_, u, _) = f.planes();
        for (row, line) in u.as_chunks::<4>().0.iter().enumerate() {
            let want = if row == 1 { 90 } else { 128 };
            assert!(
                line.iter().all(|&c| c == want),
                "chroma row {row}: {line:?}"
            );
        }
    }

    #[test]
    fn a_scaler_kept_between_frames_follows_a_change_of_size() {
        let mut scaler = Scaler::default();
        let red = picture(4, 4, |_, _| [255, 0, 0]);
        let first = scaler.convert(&red, (4, 4), (4, 4));
        assert_eq!(first, to_i420(&red, (4, 4), (4, 4)));
        assert_eq!(
            scaler.convert(&red, (4, 4), (4, 4)),
            first,
            "the same again"
        );
        // The window was made wider: letterboxed into the same frame, as a new scaler does.
        let wide = picture(8, 2, |_, _| WHITE);
        assert_eq!(
            scaler.convert(&wide, (8, 2), (4, 4)),
            to_i420(&wide, (8, 2), (4, 4))
        );
        assert_eq!(scaler.convert(&red, (4, 4), (4, 4)), first, "and back");
    }

    #[test]
    fn a_thumbnail_shrinks_to_fit_keeping_the_shape_as_rgba() {
        // A 1920x1080 screen into 240x160: 240x135.
        let p = picture(1920, 1080, |_, _| [255, 0, 0]);
        let ((w, h), rgba) = thumbnail(&p, (1920, 1080), (240, 160)).unwrap();
        assert_eq!((w, h), (240, 135));
        assert_eq!(rgba.len(), 240 * 135 * 4);
        // Blue first in, red first out.
        assert_eq!(rgba[..4], [255, 0, 0, 255]);
        // Halves average: left black, right white, 4x2 into 2x1.
        let p = picture(4, 2, |x, _| if x < 2 { BLACK } else { WHITE });
        let (size, rgba) = thumbnail(&p, (4, 2), (2, 2)).unwrap();
        assert_eq!(size, (2, 1));
        assert_eq!(rgba, [0, 0, 0, 255, 255, 255, 255, 255]);
        // A small window keeps its size; a tall one fits the height.
        assert_eq!(thumbnail(&p, (4, 2), (240, 135)).unwrap().0, (4, 2));
        let tall = picture(100, 1000, |_, _| WHITE);
        assert_eq!(
            thumbnail(&tall, (100, 1000), (240, 135)).unwrap().0,
            (13, 135)
        );
        // Nothing to shrink.
        assert_eq!(thumbnail(&[], (0, 0), (240, 135)), None);
        assert_eq!(thumbnail(&[0; 8], (2, 2), (240, 135)), None);
    }

    #[test]
    fn every_frame_is_exactly_the_asked_size() {
        for (source, out) in [
            ((1920, 1080), (1280, 720)),
            ((1366, 768), (1280, 720)),
            ((1024, 768), (960, 540)),
            ((3, 5), (4, 2)),
        ] {
            let f = to_i420(&picture(source.0, source.1, |_, _| WHITE), source, out);
            let f = I420Frame::new(f.width, f.height, f.data).expect("a valid I420 frame");
            assert_eq!((f.width, f.height), (out.0 as usize, out.1 as usize));
        }
        // A buffer too short for the size it claims: black, still the right size.
        let f = to_i420(&[255; 12], (4, 4), (4, 4));
        assert_eq!(f.data.len(), I420Frame::len_for(4, 4));
        assert!(f.planes().0.iter().all(|&l| l == 16));
    }
}
