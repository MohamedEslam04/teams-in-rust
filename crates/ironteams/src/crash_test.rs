//! Test crashes for the end-to-end check of crash reports (docs/designs/crash-reports.md,
//! "Verification Plan"), in debug builds only (the CI test build): `IRONTEAMS_TEST_CRASH` set to
//! `panic` panics on the UI thread, `panic-task` in a tokio task, and `freeze` blocks the UI
//! thread for 25 seconds, each a few seconds after the window is up.

use std::time::Duration;

/// How long after start the test crash happens.
const AFTER: Duration = Duration::from_secs(5);
/// How long `freeze` blocks the UI thread: past the 20 seconds of a freeze report.
const FREEZE: Duration = Duration::from_secs(25);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TestCrash {
    Panic,
    PanicTask,
    Freeze,
}

fn parse(value: Option<&str>) -> Option<TestCrash> {
    match value.map(str::trim)? {
        "panic" => Some(TestCrash::Panic),
        "panic-task" => Some(TestCrash::PanicTask),
        "freeze" => Some(TestCrash::Freeze),
        _ => None,
    }
}

/// Arms the test crash `IRONTEAMS_TEST_CRASH` asks for, if any. Call on the UI thread, before
/// the event loop runs.
pub(crate) fn arm(rt: &tokio::runtime::Handle) {
    let Some(crash) = parse(compat::var("IRONTEAMS_TEST_CRASH").ok().as_deref()) else {
        return;
    };
    tracing::warn!(?crash, "IRONTEAMS_TEST_CRASH: a test crash in 5 s");
    match crash {
        TestCrash::Panic => {
            slint::Timer::single_shot(AFTER, || panic!("IRONTEAMS_TEST_CRASH=panic"));
        }
        TestCrash::PanicTask => {
            rt.spawn(async {
                tokio::time::sleep(AFTER).await;
                panic!("IRONTEAMS_TEST_CRASH=panic-task");
            });
        }
        TestCrash::Freeze => {
            slint::Timer::single_shot(AFTER, || std::thread::sleep(FREEZE));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_three_values_and_nothing_else_arm_a_crash() {
        assert_eq!(parse(Some("panic")), Some(TestCrash::Panic));
        assert_eq!(parse(Some(" panic-task ")), Some(TestCrash::PanicTask));
        assert_eq!(parse(Some("freeze")), Some(TestCrash::Freeze));
        for other in [None, Some(""), Some("PANIC"), Some("1"), Some("abort")] {
            assert_eq!(parse(other), None, "{other:?}");
        }
    }
}
