//! The Call health panel and the unstable-network banner (`organisms/call_health.slint`), filled
//! through `UiHandle::call_health` as the call's 1 s timer fills them.

use super::*;
use crate::backend::call::health::{HealthRow, HealthView};
use crate::{CallHealthStore, CallStore};
use i_slint_backend_testing::AccessibleRole;

const BANNER: &str = "Your network is unstable. Others may not hear or see you well.";
const WAITING: &str = "Measuring… The numbers show once the call's audio is flowing.";

fn shown(app: &AppWindow, label: &str) -> bool {
    ElementHandle::find_by_accessible_label(app, label)
        .next()
        .is_some()
}

fn button(app: &AppWindow, label: &str) -> ElementHandle {
    let mut b: Vec<ElementHandle> = ElementHandle::find_by_accessible_label(app, label)
        .filter(|e| e.accessible_role() == Some(AccessibleRole::Button))
        .collect();
    assert_eq!(b.len(), 1, "one '{label}' button");
    b.remove(0)
}

fn health(unstable: bool) -> HealthView {
    let row = |label: &str, value: &str, heading: bool, warn: bool| HealthRow {
        label: label.to_owned(),
        value: value.to_owned(),
        heading,
        warn,
    };
    HealthView {
        unstable,
        rows: vec![
            row("Network", "", true, false),
            row("Round-trip time", "650 ms", false, true),
            row("Connection", "Relay, UDP", false, false),
        ],
    }
}

/// A connected call's window, and the handle the call's timer fills the panel through.
fn connected() -> (Harness, UiHandle) {
    let h = Harness::new();
    h.app.global::<CallStore>().set_phase("connected".into());
    let ui = UiHandle::new(h.app.as_weak());
    (h, ui)
}

#[test]
fn the_more_panel_opens_call_health_which_waits_then_shows_the_rows() {
    let (h, ui) = connected();
    let cs = h.app.global::<CallStore>();
    cs.set_panel("more".into());
    click(&button(&h.app, "Call health"));
    assert_eq!(cs.get_panel(), "health");
    assert!(shown(&h.app, WAITING));

    ui.call_health(health(false));
    assert!(!shown(&h.app, WAITING));
    assert!(shown(&h.app, "Round-trip time"));
    assert!(shown(&h.app, "650 ms"));
    assert!(shown(&h.app, "Relay, UDP"));
    assert_eq!(h.app.global::<CallHealthStore>().get_rows().row_count(), 3);

    click(&button(&h.app, "Close Call health"));
    assert_eq!(cs.get_panel(), "");
}

#[test]
fn the_unstable_banner_shows_goes_when_dismissed_and_comes_back_next_time() {
    let (h, ui) = connected();
    assert!(!shown(&h.app, BANNER));
    ui.call_health(health(true));
    assert!(shown(&h.app, BANNER));

    click(&button(&h.app, "Dismiss the network warning"));
    assert!(!shown(&h.app, BANNER));
    ui.call_health(health(true));
    assert!(!shown(&h.app, BANNER), "dismissed while it stays unstable");

    ui.call_health(health(false));
    ui.call_health(health(true));
    assert!(shown(&h.app, BANNER), "back when it turns unstable again");

    // Its Call health opens the panel.
    click(&button(&h.app, "Call health"));
    assert_eq!(h.app.global::<CallStore>().get_panel(), "health");
}
