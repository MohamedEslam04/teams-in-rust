//! Problem reports (docs/designs/api-drift-phases-2-4.md, Technical Plan section 1 and 2) and
//! crash reports (docs/designs/crash-reports.md).
//!
//! When the app confirms a breaking API change and the user turned on "Send problem reports"
//! (Settings > Privacy), it sends one small typed report to the Worker that opens the issue.
//!
//! - [`report`]: [`report::ProblemReport`], every field of it from a closed set.
//! - [`install_id`]: the random id that links one install's reports within a calendar month.
//! - [`sender`]: `drift_store`'s sink calls it; it checks the switch, sends in the background,
//!   retries and honours the Worker's stop answer. Its `Transport` is shared with crash reports.
//! - [`sent_log`]: `<data_dir>/reports/<account>/sent.jsonl` and `crash.jsonl`, the record
//!   "Reports sent" shows.
//! - [`crash`]: crash reports: the panic sink, the freeze hook, the pending files and their send
//!   pipeline.
//! - `contract_tests`: writes the report fixtures the Worker's tests also load.

pub mod crash;
pub mod install_id;
pub mod report;
pub mod sender;
pub mod sent_log;

#[cfg(test)]
mod contract_tests;
#[cfg(test)]
mod stub;
