//! Whether a file is being dragged over the window, read from the window system's events. The
//! chat shows a drop zone meanwhile (`AppWindow.file-hover`). Wayland sends no drag events (winit
//! 0.30), so there the zone never shows, as a drop never arrives either.

use slint::winit_030::winit::event::WindowEvent;

/// `Some(true)` when a file is dragged over the window, `Some(false)` when it left again or was
/// dropped, `None` for every other event.
///
/// The window system does not always say that a drag left: on X11 a drag cancelled outside the
/// window or dropped on another one can end without `HoveredFileCancelled`, and the zone stayed
/// up for good. While a drag is on, the dragging app holds the pointer, so the window gets no
/// pointer or key events of its own; one of those means the drag is over and hides the zone.
pub(crate) fn of(event: &WindowEvent) -> Option<bool> {
    match event {
        WindowEvent::HoveredFile(_) => Some(true),
        WindowEvent::HoveredFileCancelled
        | WindowEvent::DroppedFile(_)
        | WindowEvent::CursorMoved { .. }
        | WindowEvent::CursorEntered { .. }
        | WindowEvent::CursorLeft { .. }
        | WindowEvent::MouseInput { .. }
        | WindowEvent::MouseWheel { .. }
        | WindowEvent::KeyboardInput { .. } => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use slint::winit_030::winit::dpi::PhysicalPosition;
    use slint::winit_030::winit::event::{
        DeviceId, ElementState, MouseButton, MouseScrollDelta, TouchPhase,
    };
    use std::path::PathBuf;

    #[test]
    fn a_dragged_file_shows_the_zone_until_it_leaves_or_is_dropped() {
        let file = PathBuf::from("/tmp/report.pdf");
        assert_eq!(of(&WindowEvent::HoveredFile(file.clone())), Some(true));
        assert_eq!(of(&WindowEvent::HoveredFileCancelled), Some(false));
        assert_eq!(of(&WindowEvent::DroppedFile(file)), Some(false));
    }

    /// The drag ended without `HoveredFileCancelled` (X11, a drag cancelled outside the window):
    /// the next pointer event of the window's own hides the zone.
    #[test]
    fn the_pointer_back_in_the_window_hides_a_zone_left_behind() {
        // SAFETY: a placeholder id, only compared and never passed to the window system.
        let device_id = unsafe { DeviceId::dummy() };
        let pointer = [
            WindowEvent::CursorMoved {
                device_id,
                position: PhysicalPosition::new(10.0, 10.0),
            },
            WindowEvent::CursorEntered { device_id },
            WindowEvent::CursorLeft { device_id },
            WindowEvent::MouseInput {
                device_id,
                state: ElementState::Pressed,
                button: MouseButton::Left,
            },
            WindowEvent::MouseWheel {
                device_id,
                delta: MouseScrollDelta::LineDelta(0.0, 1.0),
                phase: TouchPhase::Moved,
            },
        ];
        for event in &pointer {
            assert_eq!(of(event), Some(false), "{event:?}");
        }
    }

    #[test]
    fn other_events_leave_the_zone_as_it_is() {
        assert_eq!(of(&WindowEvent::Focused(true)), None);
        assert_eq!(of(&WindowEvent::CloseRequested), None);
    }
}
