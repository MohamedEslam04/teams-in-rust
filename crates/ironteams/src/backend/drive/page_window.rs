//! The file viewer's pages, as plain arithmetic (no UI, no engine): which pages are on screen
//! for a scroll position, and which pages to draw and which bitmaps to drop for that.
//!
//! Every page is shown as wide as the others (`page_w`) and as tall as its own shape makes it
//! (`aspect`, its height over its width), with `pad` above the first page and `gap` between two.
//! So page `i` starts at `pad + tops[i] * page_w + i * gap`, where `tops[i]` is the sum of the
//! aspects of the pages before it ([`tops`]); the window knows every page's place before any is
//! drawn.

/// Bitmaps kept at most: the pages on screen, one on each side, and a few the reader just left.
pub const KEEP: usize = 8;
/// What the kept bitmaps may take together; zoomed-in pages are big, so fewer of them stay.
const BUDGET_BYTES: f64 = 96.0 * 1024.0 * 1024.0;
/// The widest page bitmap drawn, in pixels: a zoom past this only stretches the bitmap.
pub const MAX_WIDTH: u32 = 4096;

/// The pages on screen (from 0) and the one the page indicator names.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OnScreen {
    pub first: usize,
    pub last: usize,
    pub current: usize,
}

/// What to do for the pages on screen: pages to draw, most wanted first, and pages whose
/// bitmaps go.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub render: Vec<usize>,
    pub drop: Vec<usize>,
}

/// Where each page starts, in page widths: the sum of the aspects of the pages before it.
pub fn tops(aspects: &[f32]) -> Vec<f32> {
    let mut sum = 0.0;
    aspects
        .iter()
        .map(|a| {
            let top = sum;
            sum += a;
            top
        })
        .collect()
}

/// The first `i` in `0..n` where `pred` holds (`pred` is false, then true), or `n`.
fn first_where(n: usize, pred: impl Fn(usize) -> bool) -> usize {
    let (mut lo, mut hi) = (0, n);
    while lo < hi {
        let mid = (lo + hi) / 2;
        if pred(mid) {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

/// The pages a view `view_h` tall shows when scrolled `scroll_y` down the document, or `None`
/// for an empty document. The current page is the one across the middle of the view, the first
/// at the very top and the last at the very end.
pub fn on_screen(
    tops: &[f32],
    aspects: &[f32],
    page_w: f32,
    gap: f32,
    pad: f32,
    scroll_y: f32,
    view_h: f32,
) -> Option<OnScreen> {
    let n = tops.len().min(aspects.len());
    if n == 0 || page_w <= 0.0 {
        return None;
    }
    let view_h = view_h.max(1.0);
    let top = |i: usize| pad + tops[i] * page_w + i as f32 * gap;
    let bottom = |i: usize| top(i) + aspects[i] * page_w;
    let end = scroll_y + view_h;
    let first = first_where(n, |i| bottom(i) > scroll_y).min(n - 1);
    let last = first_where(n, |i| top(i) >= end)
        .saturating_sub(1)
        .max(first);
    let middle = scroll_y + view_h / 2.0;
    let current = if scroll_y <= 0.0 {
        first
    } else if end >= bottom(n - 1) {
        last
    } else {
        // The gap below a page counts as that page's.
        first_where(n, |i| bottom(i) + gap > middle).clamp(first, last)
    };
    Some(OnScreen {
        first,
        last,
        current,
    })
}

/// Whether a bitmap `drawn` pixels wide is sharp enough for a page shown `want` pixels wide:
/// within 5%, so a window resized by a few pixels does not draw every page again.
pub fn close_enough(drawn: u32, want: u32) -> bool {
    drawn.abs_diff(want) * 20 <= want
}

/// The pixel width a page shown `page_w` logical pixels wide is drawn at on a screen with this
/// scale factor: 1 to [`MAX_WIDTH`].
pub fn render_width(page_w: f32, scale: f32) -> u32 {
    let px = (page_w * scale.max(0.1)).round();
    if px.is_finite() {
        (px.max(1.0) as u32).min(MAX_WIDTH)
    } else {
        1
    }
}

/// How many bitmaps `width` pixels wide may stay for a document whose tallest page is `aspect`
/// times as tall as wide: [`KEEP`], fewer when they are big, never under 3 (the page on screen
/// and one on each side).
pub fn keep_for(width: u32, aspect: f32) -> usize {
    let bytes = (f64::from(width) * f64::from(width) * f64::from(aspect.max(0.1)) * 4.0).max(1.0);
    ((BUDGET_BYTES / bytes) as usize).clamp(3, KEEP)
}

/// What to draw and drop when pages `first..=last` of `count` are on screen at `width` pixels.
/// `drawn` lists the pages that have a bitmap and the width it was drawn at.
///
/// The pages on screen come first, then the next page, then the previous one; a page whose
/// bitmap is [`close_enough`] is not drawn again. Bitmaps of pages outside that window stay
/// while at most `keep` are kept, the farthest go first.
pub fn plan(
    first: usize,
    last: usize,
    count: usize,
    drawn: &[(usize, u32)],
    width: u32,
    keep: usize,
) -> Plan {
    if count == 0 {
        return Plan::default();
    }
    let last = last.min(count - 1);
    let first = first.min(last);
    let lo = first.saturating_sub(1);
    let hi = (last + 1).min(count - 1);
    let sharp = |p: usize| drawn.iter().any(|&(q, w)| q == p && close_enough(w, width));
    let mut render: Vec<usize> = (first..=last).collect();
    if hi > last {
        render.push(hi);
    }
    if lo < first {
        render.push(lo);
    }
    render.retain(|&p| !sharp(p));

    let distance = |p: usize| if p < lo { lo - p } else { p - hi };
    let mut outside: Vec<usize> = drawn
        .iter()
        .map(|&(p, _)| p)
        .filter(|&p| p < lo || p > hi)
        .collect();
    outside.sort_by_key(|&p| std::cmp::Reverse(distance(p)));
    let room = keep.saturating_sub(hi - lo + 1);
    let n_drop = outside.len().saturating_sub(room);
    outside.truncate(n_drop);
    Plan {
        render,
        drop: outside,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A4: f32 = 297.0 / 210.0;

    #[test]
    fn tops_add_up_the_pages_before() {
        assert_eq!(tops(&[1.5, 0.5, 2.0]), [0.0, 1.5, 2.0]);
        assert!(tops(&[]).is_empty());
    }

    #[test]
    fn the_pages_on_screen_follow_the_scroll() {
        // Ten pages 1.0 tall at 500 px wide: page i spans 10 + 510 i to 510 + 510 i.
        let aspects = [1.0; 10];
        let t = tops(&aspects);
        let at = |y: f32, h: f32| on_screen(&t, &aspects, 500.0, 10.0, 10.0, y, h).unwrap();
        assert_eq!(
            at(0.0, 700.0),
            OnScreen {
                first: 0,
                last: 1,
                current: 0
            }
        );
        // Scrolled to the middle of page 3: pages 2 to 4 show, the middle line is on page 3.
        let mid = at(1500.0, 700.0);
        assert_eq!((mid.first, mid.last, mid.current), (2, 4, 3));
        // In the gap after page 0 only: page 0 is gone from the top, page 1 starts below.
        let gap = at(511.0, 100.0);
        assert_eq!((gap.first, gap.last), (1, 1));
        // At the very end the last page is the current one, even if short.
        let end = at(10.0 + 5100.0 - 700.0, 700.0);
        assert_eq!((end.last, end.current), (9, 9));
    }

    #[test]
    fn pages_of_different_shapes_are_found_by_their_own_heights() {
        let aspects = [A4, 0.7, A4];
        let t = tops(&aspects);
        // Page 1 (landscape) starts at 16 + 1000 * A4 + 12.
        let y = 16.0 + 1000.0 * A4 + 12.0 + 10.0;
        let on = on_screen(&t, &aspects, 1000.0, 12.0, 16.0, y, 300.0).unwrap();
        assert_eq!((on.first, on.last, on.current), (1, 1, 1));
    }

    #[test]
    fn nothing_is_on_screen_without_pages_or_width() {
        assert_eq!(on_screen(&[], &[], 500.0, 10.0, 10.0, 0.0, 700.0), None);
        assert_eq!(on_screen(&[0.0], &[1.0], 0.0, 10.0, 10.0, 0.0, 700.0), None);
    }

    #[test]
    fn the_pages_on_screen_and_one_on_each_side_are_drawn_on_screen_first() {
        let p = plan(4, 5, 12, &[], 1000, KEEP);
        assert_eq!(p.render, [4, 5, 6, 3]);
        assert!(p.drop.is_empty());
        // The first and the last page have no neighbour on one side.
        assert_eq!(plan(0, 0, 3, &[], 1000, KEEP).render, [0, 1]);
        assert_eq!(plan(2, 2, 3, &[], 1000, KEEP).render, [2, 1]);
        assert_eq!(plan(0, 0, 0, &[], 1000, KEEP), Plan::default());
    }

    #[test]
    fn sharp_bitmaps_are_kept_and_a_zoom_draws_them_again() {
        let drawn = [(4, 1000), (5, 1010), (6, 600)];
        let p = plan(4, 5, 12, &drawn, 1000, KEEP);
        assert_eq!(p.render, [6, 3], "6 was drawn for another zoom");
        let zoomed = plan(4, 5, 12, &drawn, 1500, KEEP);
        assert_eq!(zoomed.render, [4, 5, 6, 3]);
    }

    #[test]
    fn far_bitmaps_go_first_once_more_than_keep_are_held() {
        // Pages 0 to 7 were drawn on the way down; now 10 and 11 are on screen.
        let drawn: Vec<(usize, u32)> = (0..8).map(|p| (p, 1000)).collect();
        let p = plan(10, 11, 20, &drawn, 1000, KEEP);
        // 9..=12 are wanted (4), so 4 of the old ones may stay: the nearest, 4 to 7.
        assert_eq!(p.drop, [0, 1, 2, 3]);
        // Wanted pages are never dropped, even past the limit.
        let p = plan(2, 3, 20, &drawn, 1000, 3);
        assert_eq!(p.drop, [7, 6, 0, 5]);
        assert!((1..=4).all(|w| !p.drop.contains(&w)));
    }

    #[test]
    fn big_bitmaps_leave_room_for_fewer() {
        assert_eq!(keep_for(1000, A4), KEEP);
        assert_eq!(keep_for(4096, A4), 3);
        assert!((3..KEEP).contains(&keep_for(2000, A4)));
    }

    #[test]
    fn the_drawn_width_follows_the_screen_scale_within_limits() {
        assert_eq!(render_width(800.0, 1.0), 800);
        assert_eq!(render_width(800.0, 2.0), 1600);
        assert_eq!(render_width(5000.0, 2.0), MAX_WIDTH);
        assert_eq!(render_width(0.0, 1.0), 1);
        assert_eq!(render_width(f32::NAN, 1.0), 1);
        assert!(close_enough(1000, 1040) && !close_enough(1000, 1100));
    }
}
