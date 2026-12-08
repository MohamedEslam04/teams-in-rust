//! Local diagnostics: "Report a problem" writes a local `.tar.gz` that the user can read and
//! attach to a bug report themselves. The bundle is never uploaded. (Crash reports, which the app
//! sends unless turned off, are separate typed reports with no log text: docs/privacy.md.)
//!
//! Every text that goes into the bundle passes through [`redact`] first.

mod bundle;
mod redact;

pub use bundle::{
    Error, default_output_dir, report_from_args, report_from_args_with, write_bundle,
    write_bundle_with,
};
pub use redact::redact;
