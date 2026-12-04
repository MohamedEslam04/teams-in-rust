//! The baselines committed in `api/baselines/<id>.json`, embedded by `build.rs` so the running
//! app compares answers with the baselines of the commit it was built from. A missing or empty
//! directory gives an empty table; a file that is not JSON fails the build with its name.
//! Parsed once, on first use.

use std::collections::HashMap;
use std::sync::OnceLock;

use super::shape::{Baseline, Shape};
use crate::endpoints::Endpoint;

include!(concat!(env!("OUT_DIR"), "/baselines.rs"));

fn parsed() -> &'static HashMap<&'static str, Baseline> {
    static PARSED: OnceLock<HashMap<&'static str, Baseline>> = OnceLock::new();
    PARSED.get_or_init(|| {
        let mut out = HashMap::new();
        for (id, text) in BASELINES {
            match serde_json::from_str::<Baseline>(text) {
                Ok(b) => {
                    out.insert(*id, b);
                }
                Err(e) => tracing::warn!("drift: baseline {id} is not in the baseline format: {e}"),
            }
        }
        out
    })
}

/// The baseline shape of `endpoint`, if one is committed.
pub fn baseline(endpoint: Endpoint) -> Option<&'static Shape> {
    let spec = endpoint.spec()?;
    parsed().get(spec.id).map(|b| &b.shape)
}

/// The whole baseline file of the endpoint with this id (with `first_observed`), if committed.
pub fn baseline_file(id: &str) -> Option<&'static Baseline> {
    parsed().get(id)
}

/// Every committed baseline file, in no particular order.
pub fn all() -> Vec<Baseline> {
    parsed().values().cloned().collect()
}
