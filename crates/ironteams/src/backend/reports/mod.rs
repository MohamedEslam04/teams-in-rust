//! Problem reports (docs/designs/api-drift-phases-2-4.md, Technical Plan section 1 and 2).
//!
//! When the app confirms a breaking API change it may send one small typed report. This part
//! holds what is shared with the Worker that receives it: the report type and the install id.
//! Nothing here sends anything yet; the sender and the local record come in a later change.
//!
//! - [`report`]: [`report::ProblemReport`], every field of it from a closed set.
//! - [`install_id`]: the random id that links one install's reports within a calendar month.
//! - `contract_tests`: writes the report fixtures the Worker's tests also load.

// Nothing calls these types until the sender exists.
#![cfg_attr(not(test), allow(dead_code))]

pub mod install_id;
pub mod report;

#[cfg(test)]
mod contract_tests;
