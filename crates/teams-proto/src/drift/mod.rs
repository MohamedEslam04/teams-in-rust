//! API drift: the shapes of the answers Microsoft sends, compared with committed baselines.
//!
//! [`Client::json`](crate::client::Client::json) and
//! [`Client::json_as`](crate::client::Client::json_as) hand every parsed 2xx answer to
//! [`observe`] (presence, read with `request_as`, does it in `presence.rs`). `observe` merges the
//! answer's [`Shape`] into the endpoint's shape for this process (see [`snapshot`]) and, for an
//! endpoint with a baseline ([`baselines`]), classifies the differences ([`compare()`]):
//!
//! - a *breaking* difference counts once it appears in [`CONFIRM_AFTER`] consecutive answers of
//!   the endpoint that have evidence for it (an answer whose parent object is absent neither
//!   counts nor resets; one without the difference resets). A counted difference writes one
//!   `warn` line, once per process per endpoint and path,
//!   `drift endpoint=<id> kind=breaking path=<path> change=<change>`, and goes to the sink
//!   ([`set_sink`]);
//! - an *informational* difference writes a `debug` line, once per process per endpoint, path
//!   and change.
//!
//! Values never leave: a [`DriftEvent`] holds the endpoint id, the kind, the path and the change.
//! This crate writes no files and reads no environment variables; the app installs the sink and
//! keeps the files. A panic inside `observe` is caught, logged once and turns drift off (until
//! [`set_enabled`]`(true)`), so it never fails the request.

pub mod baselines;
pub mod compare;
pub mod shape;

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::panic::{self, AssertUnwindSafe};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, PoisonError, RwLock};

use serde_json::Value;

use crate::endpoints::{Endpoint, EndpointSpec};
pub use compare::{Diff, compare};
pub use shape::{Baseline, Kinds, Observed, Shape, ValueKind};

/// How many consecutive answers with a breaking difference make it count (Q2 of the design).
pub const CONFIRM_AFTER: u32 = 3;

/// Breaking or informational.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Breaking,
    Informational,
}

impl Kind {
    /// `breaking` or `informational`.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Breaking => "breaking",
            Kind::Informational => "informational",
        }
    }
}

/// What differs at a path. Never a value.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// The field is absent while its parent object is present.
    Missing,
    /// The kinds of the field: the baseline's and this answer's.
    KindChanged { from: Kinds, to: Kinds },
    /// A field the baseline does not have.
    Added,
    /// An `enums` field has a value the registry does not list.
    UnknownEnumValue,
}

impl Change {
    /// `missing`, `kind_changed`, `added`, `unknown_enum_value`.
    pub fn name(&self) -> &'static str {
        match self {
            Change::Missing => "missing",
            Change::KindChanged { .. } => "kind_changed",
            Change::Added => "added",
            Change::UnknownEnumValue => "unknown_enum_value",
        }
    }
}

/// The name, and for a kind change `from=<kinds> to=<kinds>`.
impl fmt::Display for Change {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Change::KindChanged { from, to } => write!(f, "kind_changed from={from} to={to}"),
            other => f.write_str(other.name()),
        }
    }
}

/// A counted difference, as the sink gets it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DriftEvent {
    /// The endpoint id (`conversation_list`).
    pub endpoint: &'static str,
    pub kind: Kind,
    /// In the `reads` path syntax (`conversations[].lastMessage`).
    pub path: String,
    pub change: Change,
}

/// Where counted differences go.
pub type Sink = Box<dyn Fn(&DriftEvent) + Send + Sync>;

static ENABLED: AtomicBool = AtomicBool::new(true);
static SINK: RwLock<Option<Sink>> = RwLock::new(None);
static STATE: LazyLock<Mutex<HashMap<Endpoint, EndpointState>>> = LazyLock::new(Default::default);
/// The panic of `observe` is logged once per process.
static PANIC_LOGGED: AtomicBool = AtomicBool::new(false);
/// Test hook: the next `observe` panics inside its guard.
static PANIC_NEXT: AtomicBool = AtomicBool::new(false);

/// What this process knows about one endpoint.
#[derive(Default)]
struct EndpointState {
    /// The merge of every answer's shape.
    shape: Shape,
    /// Consecutive answers with a breaking difference, by path.
    streaks: HashMap<String, u32>,
    /// Paths already warned about.
    warned: HashSet<String>,
    /// Informational differences already logged (`path change`).
    logged: HashSet<String>,
}

/// Turns observation on or off for the process (on by default).
pub fn set_enabled(on: bool) {
    ENABLED.store(on, Ordering::Relaxed);
}

/// Whether observation is on.
pub fn is_enabled() -> bool {
    ENABLED.load(Ordering::Relaxed)
}

/// Installs the function called for each counted difference (replacing any earlier one). It is
/// called on the thread of the request, outside the drift lock, so it should be quick (send to
/// a channel, append a line).
pub fn set_sink(sink: Sink) {
    *SINK.write().unwrap_or_else(PoisonError::into_inner) = Some(sink);
}

/// The merged shapes this process has seen, by endpoint, in id order.
pub fn snapshot() -> Vec<(Endpoint, Shape)> {
    let state = lock_state();
    let mut out: Vec<(Endpoint, Shape)> = state
        .iter()
        .map(|(endpoint, st)| (*endpoint, st.shape.clone()))
        .collect();
    out.sort_by_key(|(endpoint, _)| endpoint.label());
    out
}

/// Observes one parsed 2xx answer of `endpoint`. Returns at once for the label-only endpoints
/// (Graph calls and `ironteams-cli` probes, which have no spec), an empty body (`Value::Null`)
/// and while drift is off.
pub fn observe(endpoint: Endpoint, value: &Value) {
    if let Some(spec) = endpoint.spec()
        && wanted(value)
    {
        guarded(|| observe_inner(endpoint, spec, baselines::baseline(endpoint), value));
    }
}

/// [`observe`] with the spec and baseline given, for tests: the registry's `reads` and the
/// embedded baselines are fixed at build time.
#[doc(hidden)]
pub fn observe_with(
    endpoint: Endpoint,
    spec: &EndpointSpec,
    baseline: Option<&Shape>,
    value: &Value,
) {
    if endpoint.spec().is_some() && wanted(value) {
        guarded(|| observe_inner(endpoint, spec, baseline, value));
    }
}

/// Test hook: the next observation panics inside the guard.
#[doc(hidden)]
pub fn panic_on_next_observe() {
    PANIC_NEXT.store(true, Ordering::Relaxed);
}

fn wanted(value: &Value) -> bool {
    !value.is_null() && is_enabled()
}

fn lock_state() -> MutexGuard<'static, HashMap<Endpoint, EndpointState>> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Runs `body`; a panic in it turns drift off and is logged once, never passed on.
fn guarded(body: impl FnOnce()) {
    if panic::catch_unwind(AssertUnwindSafe(body)).is_err() {
        set_enabled(false);
        STATE.clear_poison();
        if !PANIC_LOGGED.swap(true, Ordering::Relaxed) {
            tracing::error!("drift: observe panicked; drift detection is off for this process");
        }
    }
}

fn observe_inner(endpoint: Endpoint, spec: &EndpointSpec, baseline: Option<&Shape>, value: &Value) {
    if PANIC_NEXT.swap(false, Ordering::Relaxed) {
        panic!("drift: panic requested by panic_on_next_observe");
    }
    let mut counted: Vec<DriftEvent> = Vec::new();
    let mut info: Vec<Diff> = Vec::new();
    {
        let mut state = lock_state();
        let st = state.entry(endpoint).or_default();
        let Some(base) = baseline else {
            // No baseline: the shape is kept for export, nothing is classified.
            st.shape.add(value, None);
            return;
        };
        let mut seen = Shape::default();
        seen.add(value, Some(base));
        let checks = compare::checks(spec, base, &seen, value);
        for d in compare::informational(base, &seen, &checks) {
            if st.logged.insert(format!("{} {}", d.path, d.change.name())) {
                info.push(d);
            }
        }
        st.shape.merge(&seen);
        for check in checks {
            match check.outcome {
                compare::Outcome::NoEvidence => {}
                compare::Outcome::Fine => {
                    st.streaks.remove(&check.path);
                }
                compare::Outcome::Broken(change) => {
                    let n = st.streaks.entry(check.path.clone()).or_insert(0);
                    *n += 1;
                    if *n >= CONFIRM_AFTER && st.warned.insert(check.path.clone()) {
                        counted.push(DriftEvent {
                            endpoint: spec.id,
                            kind: Kind::Breaking,
                            path: check.path,
                            change,
                        });
                    }
                }
            }
        }
    }
    for d in &info {
        tracing::debug!(
            "drift endpoint={} kind={} path={} change={}",
            spec.id,
            Kind::Informational.as_str(),
            d.path,
            d.change
        );
    }
    if counted.is_empty() {
        return;
    }
    for e in &counted {
        tracing::warn!(
            "drift endpoint={} kind={} path={} change={}",
            e.endpoint,
            e.kind.as_str(),
            e.path,
            e.change
        );
    }
    let sink = SINK.read().unwrap_or_else(PoisonError::into_inner);
    if let Some(sink) = sink.as_ref() {
        for e in &counted {
            sink(e);
        }
    }
}
