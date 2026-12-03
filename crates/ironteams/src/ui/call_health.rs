//! UI-thread side of the Call health panel and the unstable-network banner: fills the
//! `CallHealthStore` global (`ui/stores/call_health_store.slint`) from the backend's
//! `HealthView` (`backend/call/health.rs`), once a second while a call runs.

use super::{UiHandle, model};
use crate::backend::call::health::HealthView;
use crate::{CallHealthRow, CallHealthStore};
use slint::ComponentHandle;

impl UiHandle {
    /// The panel's rows and whether the network is unstable. A banner dismissed while the
    /// network was unstable comes back the next time it turns unstable.
    pub fn call_health(&self, v: HealthView) {
        self.run(move |w| {
            let s = w.global::<CallHealthStore>();
            if !v.unstable {
                s.set_dismissed(false);
            }
            s.set_unstable(v.unstable);
            s.set_waiting(v.rows.is_empty());
            s.set_rows(model(
                v.rows
                    .into_iter()
                    .map(|r| CallHealthRow {
                        label: r.label.into(),
                        value: r.value.into(),
                        heading: r.heading,
                        warn: r.warn,
                    })
                    .collect(),
            ));
        });
    }
}
