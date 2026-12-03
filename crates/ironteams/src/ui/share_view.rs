//! Zooming and panning a received screen share (`ZoomImage` in ui/organisms/call_stage.slint).
//!
//! The picture is drawn `zoom` times the size of its stage, offset by (`x`, `y`) (both zero or
//! negative: the picture always covers the stage). The window keeps the view and asks the
//! functions below for the next one through `ShareViewApi`, so the maths is tested here and the
//! same in the call window and in the pop-out window. Adapted from rusty-teams' `share_view.rs`
//! (MIT, see THIRD_PARTY_NOTICES.md).

use crate::{ShareView, ShareViewApi};
use slint::ComponentHandle;

/// Not zoomed: the picture fits the stage.
pub const ZOOM_MIN: f32 = 1.0;
pub const ZOOM_MAX: f32 = 4.0;
/// A zoom this close to the fit is the fit (steps in and out do not come back to 1 exactly).
const SNAP: f32 = 0.001;
/// One press of the zoom buttons.
const STEP: f32 = 1.25;
/// Zoom per scrolled pixel (a wheel notch is about 120): the factor is `exp(pixels * this)`.
const WHEEL_PER_PIXEL: f32 = 0.0015;

/// The stage's width and height.
type Stage = (f32, f32);

/// `offset` kept where the picture still covers `extent`.
fn clamp_axis(offset: f32, extent: f32, zoom: f32) -> f32 {
    offset.clamp(extent - extent * zoom, 0.0)
}

fn view(zoom: f32, x: f32, y: f32, stage: Stage) -> ShareView {
    if zoom <= ZOOM_MIN + SNAP {
        return ShareView {
            zoom: ZOOM_MIN,
            x: 0.0,
            y: 0.0,
        };
    }
    ShareView {
        zoom,
        x: clamp_axis(x, stage.0, zoom),
        y: clamp_axis(y, stage.1, zoom),
    }
}

/// `v` kept inside `stage` (the stage may have shrunk since).
pub fn clamped(v: &ShareView, stage: Stage) -> ShareView {
    view(v.zoom.clamp(ZOOM_MIN, ZOOM_MAX), v.x, v.y, stage)
}

/// Zooms by `factor` keeping the point of the picture under `pointer` (in the stage) still.
pub fn zoom_around(v: &ShareView, factor: f32, pointer: (f32, f32), stage: Stage) -> ShareView {
    let now = clamped(v, stage);
    let target = (now.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
    let ratio = target / now.zoom;
    view(
        target,
        pointer.0 - (pointer.0 - now.x) * ratio,
        pointer.1 - (pointer.1 - now.y) * ratio,
        stage,
    )
}

/// Ctrl+wheel: `scrolled` pixels, positive away from the user (zoom in).
pub fn wheel(v: &ShareView, scrolled: f32, pointer: (f32, f32), stage: Stage) -> ShareView {
    zoom_around(v, (scrolled * WHEEL_PER_PIXEL).exp(), pointer, stage)
}

/// The zoom buttons: in (`direction` above zero) or out, around the middle of the stage.
pub fn step(v: &ShareView, direction: f32, stage: Stage) -> ShareView {
    let factor = if direction > 0.0 { STEP } else { 1.0 / STEP };
    zoom_around(v, factor, (stage.0 / 2.0, stage.1 / 2.0), stage)
}

/// Moves the picture by `delta` (a drag, or the wheel while zoomed); nothing when not zoomed.
pub fn pan(v: &ShareView, delta: (f32, f32), stage: Stage) -> ShareView {
    let now = clamped(v, stage);
    view(now.zoom, now.x + delta.0, now.y + delta.1, stage)
}

/// Answers the Slint side's `ShareViewApi` calls. Each window has its own copy of the global, so
/// every window that draws a `ZoomImage` calls this once.
pub fn wire<C: ComponentHandle>(window: &C)
where
    for<'a> ShareViewApi<'a>: slint::Global<'a, C>,
{
    let api = window.global::<ShareViewApi>();
    api.on_wheel(|v, scrolled, x, y, w, h| wheel(&v, scrolled, (x, y), (w, h)));
    api.on_step(|v, direction, w, h| step(&v, direction, (w, h)));
    api.on_pan(|v, dx, dy, w, h| pan(&v, (dx, dy), (w, h)));
}

#[cfg(test)]
mod tests {
    use super::*;

    const STAGE: Stage = (800.0, 450.0);

    fn fit() -> ShareView {
        ShareView {
            zoom: 1.0,
            x: 0.0,
            y: 0.0,
        }
    }

    fn offset(v: &ShareView) -> (f32, f32) {
        (v.x, v.y)
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer_still() {
        let pointer = (600.0, 100.0);
        let v = zoom_around(&fit(), 2.0, pointer, STAGE);
        let content = ((pointer.0 - v.x) / v.zoom, (pointer.1 - v.y) / v.zoom);
        assert!((content.0 - 600.0).abs() < 0.01 && (content.1 - 100.0).abs() < 0.01);
    }

    #[test]
    fn zoom_stays_between_one_and_four_times() {
        let v = zoom_around(&fit(), 100.0, (400.0, 225.0), STAGE);
        assert_eq!(v.zoom, ZOOM_MAX);
        let v = zoom_around(&v, 0.0001, (400.0, 225.0), STAGE);
        assert_eq!(v, fit(), "zoomed all the way out is the fit again");
    }

    #[test]
    fn panning_never_leaves_the_picture() {
        assert_eq!(
            pan(&fit(), (50.0, 50.0), STAGE),
            fit(),
            "nothing to pan when it fits"
        );
        let v = zoom_around(&fit(), 2.0, (0.0, 0.0), STAGE);
        assert_eq!(
            offset(&pan(&v, (-5000.0, -5000.0), STAGE)),
            (-800.0, -450.0)
        );
        assert_eq!(offset(&pan(&v, (5000.0, 5000.0), STAGE)), (0.0, 0.0));
    }

    #[test]
    fn the_buttons_zoom_around_the_middle_and_back_to_the_fit() {
        let mut v = fit();
        v = step(&v, 1.0, STAGE);
        v = step(&v, 1.0, STAGE);
        assert_eq!((v.zoom * 100.0).round(), 156.0);
        assert!(
            (v.x - (STAGE.0 - STAGE.0 * v.zoom) / 2.0).abs() < 0.01,
            "centred"
        );
        v = step(&v, -1.0, STAGE);
        assert_eq!((v.zoom * 100.0).round(), 125.0);
        v = step(&v, -1.0, STAGE);
        assert_eq!(v, fit(), "in and out again is the fit, not 100.0001%");
    }

    #[test]
    fn wheel_up_zooms_in_and_down_zooms_out() {
        let v = wheel(&fit(), 120.0, (400.0, 225.0), STAGE);
        assert!(v.zoom > 1.0);
        let out = wheel(&v, -60.0, (400.0, 225.0), STAGE);
        assert!(out.zoom < v.zoom && out.zoom > 1.0);
    }

    #[test]
    fn a_smaller_stage_pulls_the_view_back_over_the_picture() {
        let v = zoom_around(&fit(), 4.0, (800.0, 450.0), STAGE);
        assert_eq!(offset(&v), (-2400.0, -1350.0));
        // The window shrank to half: the offset is clamped to what the new stage allows.
        let small = clamped(&v, (400.0, 225.0));
        assert_eq!(offset(&small), (-1200.0, -675.0));
        // A zoom a stale property holds beyond the limits is brought back.
        let wild = ShareView {
            zoom: 9.0,
            x: 10.0,
            y: 10.0,
        };
        assert_eq!(clamped(&wild, STAGE).zoom, ZOOM_MAX);
        assert_eq!(offset(&clamped(&wild, STAGE)), (0.0, 0.0));
    }
}
