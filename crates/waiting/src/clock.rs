//! The working-hours clock: how much working time lies between two instants.
//!
//! The hours are the user's Outlook working hours (mailbox settings) when there are some, else
//! 09:00 to 17:00 on the local work week ([`default_hours`]). Quiet hours, when they are on, are
//! taken out of them. Both are weekly windows placed on each local date by
//! `calendar::work_intervals`, so daylight saving and windows past midnight come out right.

use calendar::{Weekday, WorkingHours, iana_name, work_intervals};

/// Where the hours a [`Clock`] counts come from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The user's Outlook working hours.
    Outlook,
    /// No Outlook hours to read (Teams free, no mailbox, not loaded yet): [`default_hours`].
    Default,
}

/// Quiet hours as Settings keeps them (`appearance::QuietHoursPrefs`, when on): a window on each
/// ticked day, Monday first, in minutes after local midnight. A window that ends at or before its
/// start runs past midnight and belongs to the day it starts on; equal start and end is none.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Quiet {
    pub days: [bool; 7],
    pub start_min: u16,
    pub end_min: u16,
}

/// The default working day: 09:00 to 17:00 local time.
pub const DEFAULT_START_MIN: u32 = 9 * 60;
pub const DEFAULT_END_MIN: u32 = 17 * 60;

/// Zones of the countries whose weekend is Friday and Saturday: their default work week is Sunday
/// to Thursday. Everywhere else it is Monday to Friday.
const FRIDAY_SATURDAY_WEEKEND: &[&str] = &[
    "Africa/Cairo",
    "Africa/Algiers",
    "Africa/Khartoum",
    "Africa/Tripoli",
    "Asia/Aden",
    "Asia/Amman",
    "Asia/Baghdad",
    "Asia/Bahrain",
    "Asia/Damascus",
    "Asia/Dhaka",
    "Asia/Gaza",
    "Asia/Hebron",
    "Asia/Jerusalem",
    "Asia/Kuwait",
    "Asia/Muscat",
    "Asia/Qatar",
    "Asia/Riyadh",
];

const MONDAY_FIRST: [Weekday; 7] = [
    Weekday::Monday,
    Weekday::Tuesday,
    Weekday::Wednesday,
    Weekday::Thursday,
    Weekday::Friday,
    Weekday::Saturday,
    Weekday::Sunday,
];

/// The zone the default hours and quiet hours are read in: the one chosen in Settings, else the
/// system's, else UTC.
pub fn local_zone(chosen: Option<&str>) -> String {
    chosen
        .map(str::trim)
        .filter(|z| !z.is_empty())
        .map(str::to_string)
        .or_else(|| iana_time_zone::get_timezone().ok())
        .unwrap_or_else(|| "UTC".into())
}

/// 09:00 to 17:00 in `zone`, Sunday to Thursday where the weekend is Friday and Saturday, else
/// Monday to Friday.
pub fn default_hours(zone: &str) -> WorkingHours {
    use Weekday::*;
    let iana = iana_name(zone).unwrap_or(zone);
    let days = if FRIDAY_SATURDAY_WEEKEND.contains(&iana) {
        vec![Sunday, Monday, Tuesday, Wednesday, Thursday]
    } else {
        vec![Monday, Tuesday, Wednesday, Thursday, Friday]
    };
    WorkingHours {
        days,
        start_min: DEFAULT_START_MIN,
        end_min: DEFAULT_END_MIN,
        time_zone: zone.to_string(),
        custom_zone: None,
    }
}

/// Counts working time: the hours of [`Source`], quiet hours taken out.
#[derive(Debug, Clone, PartialEq)]
pub struct Clock {
    hours: WorkingHours,
    /// The quiet windows, as weekly hours in the local zone.
    quiet: Option<WorkingHours>,
    source: Source,
}

impl Clock {
    /// `outlook`: the user's Outlook working hours, when read (hours with no day, or that start
    /// when they end, count as none). `quiet`: quiet hours, when they are on. `zone`: the local
    /// zone ([`local_zone`]), for the default hours and the quiet hours.
    pub fn new(outlook: Option<WorkingHours>, quiet: Option<Quiet>, zone: &str) -> Clock {
        let (hours, source) = match outlook.filter(usable) {
            Some(h) => (h, Source::Outlook),
            None => (default_hours(zone), Source::Default),
        };
        Clock {
            hours,
            quiet: quiet.and_then(|q| quiet_hours(q, zone)),
            source,
        }
    }

    pub fn source(&self) -> Source {
        self.source
    }

    /// The working time between `from_ms` and `to_ms` (UTC), quiet hours left out, in ms.
    pub fn counted_ms(&self, from_ms: i64, to_ms: i64) -> i64 {
        if to_ms <= from_ms {
            return 0;
        }
        let quiet = self
            .quiet
            .as_ref()
            .map(|q| work_intervals(q, from_ms, to_ms))
            .unwrap_or_default();
        work_intervals(&self.hours, from_ms, to_ms)
            .into_iter()
            .map(|(s, e)| (e - s) - overlap(s, e, &quiet))
            .sum()
    }
}

fn usable(h: &WorkingHours) -> bool {
    !h.days.is_empty() && h.start_min != h.end_min
}

fn quiet_hours(q: Quiet, zone: &str) -> Option<WorkingHours> {
    let days: Vec<Weekday> = MONDAY_FIRST
        .iter()
        .zip(q.days)
        .filter(|(_, on)| *on)
        .map(|(d, _)| *d)
        .collect();
    let (start, end) = (
        u32::from(q.start_min.min(1439)),
        u32::from(q.end_min.min(1439)),
    );
    (!days.is_empty() && start != end).then(|| WorkingHours {
        days,
        start_min: start,
        end_min: end,
        time_zone: zone.to_string(),
        custom_zone: None,
    })
}

/// How much of `s..e` the `spans` cover. The spans do not overlap one another.
fn overlap(s: i64, e: i64, spans: &[(i64, i64)]) -> i64 {
    spans
        .iter()
        .map(|&(a, b)| (b.min(e) - a.max(s)).max(0))
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use teams_proto::time::parse_iso_ms;

    const H: i64 = 3_600_000;
    const M: i64 = 60_000;

    fn ms(s: &str) -> i64 {
        parse_iso_ms(s).unwrap()
    }

    fn hours(days: Vec<Weekday>, start: u32, end: u32, zone: &str) -> WorkingHours {
        WorkingHours {
            days,
            start_min: start,
            end_min: end,
            time_zone: zone.into(),
            custom_zone: None,
        }
    }

    fn mon_fri_utc() -> WorkingHours {
        use Weekday::*;
        hours(
            vec![Monday, Tuesday, Wednesday, Thursday, Friday],
            9 * 60,
            17 * 60,
            "UTC",
        )
    }

    #[test]
    fn only_time_inside_the_working_hours_counts() {
        let c = Clock::new(Some(mon_fri_utc()), None, "UTC");
        assert_eq!(c.source(), Source::Outlook);
        // Monday 2026-12-14: 08:00 to 12:00 is three working hours (09:00 to 12:00).
        assert_eq!(
            c.counted_ms(ms("2026-12-14T08:00:00Z"), ms("2026-12-14T12:00:00Z")),
            3 * H
        );
        // 16:30 to the next morning 09:45: 30 minutes on Monday, 45 on Tuesday.
        assert_eq!(
            c.counted_ms(ms("2026-12-14T16:30:00Z"), ms("2026-12-15T09:45:00Z")),
            75 * M
        );
        // Backwards or empty spans count nothing.
        let t = ms("2026-12-14T10:00:00Z");
        assert_eq!(c.counted_ms(t, t), 0);
        assert_eq!(c.counted_ms(t, t - H), 0);
    }

    #[test]
    fn a_weekend_does_not_count() {
        let c = Clock::new(Some(mon_fri_utc()), None, "UTC");
        // Friday 2026-12-18 16:00 to Monday 2026-12-21 10:00: one hour on Friday, one on Monday.
        assert_eq!(
            c.counted_ms(ms("2026-12-18T16:00:00Z"), ms("2026-12-21T10:00:00Z")),
            2 * H
        );
    }

    #[test]
    fn outlook_hours_are_read_in_their_own_zone() {
        use Weekday::*;
        // Cairo is UTC+2 in December: 09:00 to 17:00 local is 07:00 to 15:00 UTC, Sunday to
        // Thursday. Thursday 2026-12-17 14:00 UTC to Sunday 2026-12-20 08:00 UTC: one hour
        // on Thursday, one on Sunday; Friday and Saturday are the weekend.
        let cairo = hours(
            vec![Sunday, Monday, Tuesday, Wednesday, Thursday],
            9 * 60,
            17 * 60,
            "Egypt Standard Time",
        );
        let c = Clock::new(Some(cairo), None, "UTC");
        assert_eq!(
            c.counted_ms(ms("2026-12-17T14:00:00Z"), ms("2026-12-20T08:00:00Z")),
            2 * H
        );
    }

    #[test]
    fn daylight_saving_moves_the_hours_with_the_clock() {
        // New York: 09:00 local is 13:00 UTC in summer (EDT) and 14:00 UTC in winter (EST).
        // Sunday 2026-11-01 is the change; Friday before and Monday after.
        let ny = hours(
            vec![Weekday::Friday, Weekday::Monday],
            9 * 60,
            10 * 60,
            "America/New_York",
        );
        let c = Clock::new(Some(ny), None, "UTC");
        assert_eq!(
            c.counted_ms(ms("2026-10-30T13:00:00Z"), ms("2026-10-30T14:00:00Z")),
            H,
            "Friday in EDT"
        );
        assert_eq!(
            c.counted_ms(ms("2026-11-02T13:00:00Z"), ms("2026-11-02T14:00:00Z")),
            0,
            "Monday 13:00 UTC is 08:00 EST, before work"
        );
        assert_eq!(
            c.counted_ms(ms("2026-11-02T14:00:00Z"), ms("2026-11-02T15:00:00Z")),
            H
        );
    }

    #[test]
    fn quiet_hours_are_taken_out_of_the_working_hours() {
        // Quiet 12:00 to 13:00 every day: Monday 09:00 to 17:00 counts seven hours.
        let quiet = Quiet {
            days: [true; 7],
            start_min: 12 * 60,
            end_min: 13 * 60,
        };
        let c = Clock::new(Some(mon_fri_utc()), Some(quiet), "UTC");
        assert_eq!(
            c.counted_ms(ms("2026-12-14T00:00:00Z"), ms("2026-12-15T00:00:00Z")),
            7 * H
        );
        // Starting inside the quiet window: 12:30 to 14:00 is one hour.
        assert_eq!(
            c.counted_ms(ms("2026-12-14T12:30:00Z"), ms("2026-12-14T14:00:00Z")),
            H
        );
    }

    #[test]
    fn a_quiet_window_past_midnight_belongs_to_the_day_it_starts_on() {
        // Working hours 06:00 to 10:00; quiet from Monday 22:00 to 07:00, Monday only. Tuesday
        // 06:00 to 07:00 is quiet (Monday's window), Wednesday 06:00 to 07:00 is not.
        let early = hours(
            vec![Weekday::Tuesday, Weekday::Wednesday],
            6 * 60,
            10 * 60,
            "UTC",
        );
        let mut days = [false; 7];
        days[0] = true;
        let quiet = Quiet {
            days,
            start_min: 22 * 60,
            end_min: 7 * 60,
        };
        let c = Clock::new(Some(early), Some(quiet), "UTC");
        assert_eq!(
            c.counted_ms(ms("2026-12-15T06:00:00Z"), ms("2026-12-15T10:00:00Z")),
            3 * H
        );
        assert_eq!(
            c.counted_ms(ms("2026-12-16T06:00:00Z"), ms("2026-12-16T10:00:00Z")),
            4 * H
        );
    }

    #[test]
    fn quiet_hours_with_no_day_or_no_length_take_nothing_out() {
        let none = Quiet {
            days: [false; 7],
            start_min: 0,
            end_min: 23 * 60,
        };
        let empty = Quiet {
            days: [true; 7],
            start_min: 600,
            end_min: 600,
        };
        for q in [none, empty] {
            let c = Clock::new(Some(mon_fri_utc()), Some(q), "UTC");
            assert_eq!(
                c.counted_ms(ms("2026-12-14T09:00:00Z"), ms("2026-12-14T17:00:00Z")),
                8 * H
            );
        }
    }

    #[test]
    fn without_outlook_hours_the_default_work_week_follows_the_zone() {
        // No Outlook hours (or hours that cannot be used): 09:00 to 17:00 local.
        let useless = hours(vec![], 9 * 60, 17 * 60, "UTC");
        for outlook in [None, Some(useless)] {
            let c = Clock::new(outlook, None, "Africa/Cairo");
            assert_eq!(c.source(), Source::Default);
            // Cairo: Friday 2026-12-18 is the weekend, Sunday 2026-12-20 a working day.
            assert_eq!(
                c.counted_ms(ms("2026-12-18T07:00:00Z"), ms("2026-12-18T15:00:00Z")),
                0
            );
            assert_eq!(
                c.counted_ms(ms("2026-12-20T07:00:00Z"), ms("2026-12-20T15:00:00Z")),
                8 * H
            );
        }
        // Berlin (UTC+1 in December): Monday to Friday, Sunday is off.
        let c = Clock::new(None, None, "Europe/Berlin");
        assert_eq!(
            c.counted_ms(ms("2026-12-18T08:00:00Z"), ms("2026-12-18T16:00:00Z")),
            8 * H
        );
        assert_eq!(
            c.counted_ms(ms("2026-12-20T08:00:00Z"), ms("2026-12-20T16:00:00Z")),
            0
        );
        // A Windows zone name works too.
        assert_eq!(
            default_hours("Egypt Standard Time").days[0],
            Weekday::Sunday
        );
    }

    #[test]
    fn the_local_zone_is_the_chosen_one_else_the_systems() {
        assert_eq!(local_zone(Some(" Africa/Cairo ")), "Africa/Cairo");
        assert!(!local_zone(None).is_empty());
        assert!(!local_zone(Some("  ")).is_empty());
    }
}
