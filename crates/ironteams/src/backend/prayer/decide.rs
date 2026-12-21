//! When "Be right back" is set for a prayer, as one pure decision: the time, the user's rule, the
//! status the service shows for them and whether they are in a call or meeting in, what to do
//! out. Everything is unix seconds.

/// What the user chose in Settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rule {
    /// "Change my status at prayer times".
    pub enabled: bool,
    /// Be right back starts this many minutes after the adhan.
    pub start_after_min: i64,
    /// It lasts this many minutes.
    pub lasts_min: i64,
}

/// Less than this is left of the window: not worth setting.
const MIN_LEFT_SECS: i64 = 2 * 60;

/// Why nothing is set.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The switch is off.
    Off,
    /// The window has not begun: ask again later.
    NotYet,
    /// The window is over, or too little of it is left.
    TooLate,
    /// The service has not said what my status is yet: ask again later.
    StatusUnknown,
    /// Busy, Do not disturb, Appear away, Appear offline, Be right back already: left as it is.
    NotAvailable,
    /// In a call or meeting.
    InCall,
}

impl Reason {
    pub fn text(self) -> &'static str {
        match self {
            Reason::Off => "the switch is off",
            Reason::NotYet => "not yet",
            Reason::TooLate => "too late in the window",
            Reason::StatusUnknown => "status not read yet",
            Reason::NotAvailable => "status is not Available",
            Reason::InCall => "in a call or meeting",
        }
    }

    /// Whether the prayer is settled by this answer. The ones that say "ask again later" are not.
    pub fn is_final(self) -> bool {
        !matches!(self, Reason::Off | Reason::NotYet | Reason::StatusUnknown)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Set Be right back, ending at this instant.
    Apply {
        until: i64,
    },
    Skip(Reason),
}

/// The Be right back window of a prayer: `(start, end)`.
pub fn window(adhan: i64, rule: &Rule) -> (i64, i64) {
    let start = adhan + rule.start_after_min * 60;
    (start, start + rule.lasts_min * 60)
}

/// What to do about the prayer whose adhan is at `adhan`, at `now`. `my_status` is the
/// availability the service shows for me (`""` until it is read).
pub fn decide(now: i64, adhan: i64, rule: &Rule, my_status: &str, in_call: bool) -> Decision {
    let (start, end) = window(adhan, rule);
    if !rule.enabled {
        return Decision::Skip(Reason::Off);
    }
    if now < start {
        return Decision::Skip(Reason::NotYet);
    }
    if end - now <= MIN_LEFT_SECS {
        return Decision::Skip(Reason::TooLate);
    }
    if my_status.is_empty() {
        return Decision::Skip(Reason::StatusUnknown);
    }
    // Only a plain Available: "AvailableIdle" is Away on the screen, and the rest is the user's.
    if my_status != "Available" {
        return Decision::Skip(Reason::NotAvailable);
    }
    if in_call {
        return Decision::Skip(Reason::InCall);
    }
    Decision::Apply { until: end }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ADHAN: i64 = 1_000_000;
    const RULE: Rule = Rule {
        enabled: true,
        start_after_min: 10,
        lasts_min: 20,
    };
    const START: i64 = ADHAN + 10 * 60;
    const END: i64 = START + 20 * 60;

    fn at(now: i64, rule: &Rule, status: &str, in_call: bool) -> Decision {
        decide(now, ADHAN, rule, status, in_call)
    }

    #[test]
    fn available_at_the_start_sets_be_right_back_for_the_chosen_time() {
        assert_eq!(
            at(START, &RULE, "Available", false),
            Decision::Apply { until: END }
        );
        // A check a few seconds late still ends at the same minute.
        assert_eq!(
            at(START + 25, &RULE, "Available", false),
            Decision::Apply { until: END }
        );
    }

    #[test]
    fn the_window_follows_the_rule() {
        let rule = Rule {
            start_after_min: 0,
            lasts_min: 15,
            ..RULE
        };
        assert_eq!(window(ADHAN, &rule), (ADHAN, ADHAN + 15 * 60));
        assert_eq!(
            at(ADHAN, &rule, "Available", false),
            Decision::Apply {
                until: ADHAN + 15 * 60
            }
        );
    }

    #[test]
    fn every_status_but_available_is_left_alone() {
        for status in [
            "Busy",
            "DoNotDisturb",
            "Away",
            "BeRightBack",
            "Offline",
            "AvailableIdle",
        ] {
            assert_eq!(
                at(START, &RULE, status, false),
                Decision::Skip(Reason::NotAvailable),
                "{status}"
            );
        }
    }

    #[test]
    fn a_call_or_meeting_skips_the_prayer() {
        assert_eq!(
            at(START, &RULE, "Available", true),
            Decision::Skip(Reason::InCall)
        );
    }

    #[test]
    fn the_switch_off_does_nothing() {
        let off = Rule {
            enabled: false,
            ..RULE
        };
        assert_eq!(
            at(START, &off, "Available", false),
            Decision::Skip(Reason::Off)
        );
    }

    #[test]
    fn before_the_window_it_waits() {
        assert_eq!(
            at(START - 1, &RULE, "Available", false),
            Decision::Skip(Reason::NotYet)
        );
        assert_eq!(
            at(ADHAN, &RULE, "Available", false),
            Decision::Skip(Reason::NotYet)
        );
    }

    #[test]
    fn started_late_with_time_left_sets_only_the_rest() {
        // Waking from sleep 12 minutes into the window: 8 minutes remain, to the same end.
        assert_eq!(
            at(START + 12 * 60, &RULE, "Available", false),
            Decision::Apply { until: END }
        );
        // Two minutes and a second left is still worth it.
        assert_eq!(
            at(END - 121, &RULE, "Available", false),
            Decision::Apply { until: END }
        );
    }

    #[test]
    fn with_two_minutes_or_less_left_or_after_the_end_it_is_too_late() {
        assert_eq!(
            at(END - 120, &RULE, "Available", false),
            Decision::Skip(Reason::TooLate)
        );
        assert_eq!(
            at(END + 3600, &RULE, "Available", false),
            Decision::Skip(Reason::TooLate)
        );
    }

    #[test]
    fn a_status_not_read_yet_waits_and_a_settled_answer_is_final() {
        assert_eq!(
            at(START, &RULE, "", false),
            Decision::Skip(Reason::StatusUnknown)
        );
        assert!(!Reason::StatusUnknown.is_final());
        assert!(!Reason::NotYet.is_final());
        assert!(Reason::NotAvailable.is_final());
        assert!(Reason::InCall.is_final());
        assert!(Reason::TooLate.is_final());
    }
}
