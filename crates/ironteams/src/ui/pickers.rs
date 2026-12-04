//! The two shared pickers (`ui/stores/pick_store.slint`): the people picker's value and search
//! answers, and the date and time words of `DateTimeField`. The values are the texts the forms
//! already read: "Ada Lovelace <ada@contoso.com>, bob@contoso.com" for people, `2026-12-18` for a
//! day and the Settings clock ("9:30 AM" or "09:30") for a time.

use super::{UiHandle, img, model, rgb};
use crate::backend::{Cmd, PeopleCmd};
use crate::data::{PickData, color_for, initials};
use crate::{AppWindow, DatePick, PersonPickStore, PickDay, PickPerson, SOption, SettingsStore};
use appearance::formats;
use chrono::{Datelike, Duration, Local, NaiveDate, NaiveDateTime, Timelike};
use slint::{ComponentHandle, ModelRc, SharedString};
use teams_proto::call_settings::{Who, who};

/// One person of a picker's value: the name (may be empty) and the address (an email, an MRI
/// or a phone number).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub addr: String,
}

/// The people of a value, in order, each address once.
pub fn entries(value: &str) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for raw in value.split([',', ';', '\n']) {
        let t = raw.trim();
        if t.is_empty() {
            continue;
        }
        let (name, addr) = match (t.find('<'), t.rfind('>')) {
            (Some(a), Some(b)) if a < b => (t[..a].trim(), t[a + 1..b].trim()),
            _ => ("", t),
        };
        if addr.is_empty() || out.iter().any(|e| e.addr.eq_ignore_ascii_case(addr)) {
            continue;
        }
        out.push(Entry {
            name: name.to_owned(),
            addr: addr.to_owned(),
        });
    }
    out
}

fn join(list: &[Entry]) -> String {
    list.iter()
        .map(|e| {
            if e.name.is_empty() {
                e.addr.clone()
            } else {
                format!("{} <{}>", e.name, e.addr)
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// A name that cannot break the value apart (no separators or angle brackets).
fn clean_name(name: &str) -> String {
    name.replace([',', ';', '<', '>', '\n'], " ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// The value with one more person. `key` "id" keeps the MRI (or the typed text), any other key
/// the email (else the MRI). A person already there is not added again.
pub fn with_person(value: &str, name: &str, id: &str, email: &str, key: &str) -> String {
    let (first, second) = if key == "id" {
        (id, email)
    } else {
        (email, id)
    };
    let addr = if first.trim().is_empty() {
        second.trim()
    } else {
        first.trim()
    };
    let mut list = entries(value);
    if addr.is_empty() || list.iter().any(|e| e.addr.eq_ignore_ascii_case(addr)) {
        return join(&list);
    }
    list.push(Entry {
        name: clean_name(name),
        addr: addr.to_owned(),
    });
    join(&list)
}

/// The value without the person whose address (or, for one without an address, name) is `key`.
pub fn without(value: &str, key: &str) -> String {
    let key = key.trim();
    let list: Vec<Entry> = entries(value)
        .into_iter()
        .filter(|e| !e.addr.eq_ignore_ascii_case(key) && e.name != key)
        .collect();
    join(&list)
}

/// Whether a text is an email address (the calendar form's rule).
pub fn is_email(t: &str) -> bool {
    let t = t.trim();
    t.split_once('@')
        .is_some_and(|(l, d)| !l.is_empty() && d.contains('.') && !d.ends_with('.'))
        && !t.contains(char::is_whitespace)
}

/// What is wrong with a typed text: "" when it can be added as it is, "email" when an address
/// is needed, "phone" when an address or a phone number is.
pub fn check_typed(text: &str, phone: bool) -> &'static str {
    let t = text.trim();
    if is_email(t) || (phone && matches!(who(t), Who::Number(_))) {
        ""
    } else if phone {
        "phone"
    } else {
        "email"
    }
}

fn person_of(e: &Entry) -> PickPerson {
    let is_id = e.addr.starts_with("8:") || matches!(who(&e.addr), Who::Number(_));
    let shown = if e.name.is_empty() { &e.addr } else { &e.name };
    PickPerson {
        id: (if is_id { e.addr.clone() } else { String::new() }).into(),
        email: (if is_id { String::new() } else { e.addr.clone() }).into(),
        name: e.name.clone().into(),
        detail: SharedString::new(),
        initials: initials(shown).into(),
        color: rgb(color_for(&e.addr)),
        avatar: Default::default(),
        has_avatar: false,
    }
}

fn suggestion(d: PickData) -> PickPerson {
    let (avatar, has_avatar) = img(&d.avatar);
    PickPerson {
        initials: initials(&d.name).into(),
        color: rgb(color_for(&d.id)),
        id: d.id.into(),
        name: d.name.into(),
        email: d.email.into(),
        detail: d.detail.into(),
        avatar,
        has_avatar,
    }
}

// ---- dates -------------------------------------------------------------------------------

const AR_MONTHS: [&str; 12] = [
    "يناير",
    "فبراير",
    "مارس",
    "أبريل",
    "مايو",
    "يونيو",
    "يوليو",
    "أغسطس",
    "سبتمبر",
    "أكتوبر",
    "نوفمبر",
    "ديسمبر",
];
/// Monday first, as the grid.
const AR_DAYS: [&str; 7] = [
    "الإثنين",
    "الثلاثاء",
    "الأربعاء",
    "الخميس",
    "الجمعة",
    "السبت",
    "الأحد",
];
const AR_DAY_HEADS: [&str; 7] = ["ن", "ث", "ر", "خ", "ج", "س", "ح"];
const EN_DAY_HEADS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

fn arabic() -> bool {
    appearance::language::current().tag == "ar"
}

fn day(iso: &str) -> Option<NaiveDate> {
    NaiveDate::parse_from_str(iso.trim(), "%Y-%m-%d").ok()
}

fn iso(d: NaiveDate) -> String {
    d.format("%Y-%m-%d").to_string()
}

/// Today in the time zone of Settings.
pub fn today() -> NaiveDate {
    formats::local_now()
        .map(|t| t.date())
        .unwrap_or_else(|| Local::now().date_naive())
}

/// The first half-hour slot at least 30 minutes after `now` (minutes after midnight), on the next
/// day past midnight: where a "Custom" end time starts, so it is never already past.
pub fn soon_after(now: NaiveDateTime) -> (NaiveDate, i32) {
    let ahead = (now.hour() * 60 + now.minute()) as i32 + 30;
    let slot = (ahead + 29) / 30 * 30;
    if slot >= 24 * 60 {
        (now.date() + Duration::days(1), slot - 24 * 60)
    } else {
        (now.date(), slot)
    }
}

/// "Fri, Dec 18, 2026", or "الجمعة، 18 ديسمبر 2026".
pub fn day_label_in(d: NaiveDate, arabic: bool) -> String {
    if arabic {
        let wd = d.weekday().num_days_from_monday() as usize;
        format!(
            "{}، {} {} {}",
            AR_DAYS[wd],
            d.day(),
            AR_MONTHS[d.month0() as usize],
            d.year()
        )
    } else {
        d.format("%a, %b %-d, %Y").to_string()
    }
}

/// "December 2026" for year * 12 + month - 1.
pub fn month_title_in(ym: i32, arabic: bool) -> String {
    let (y, m0) = (ym.div_euclid(12), ym.rem_euclid(12));
    let Some(first) = NaiveDate::from_ymd_opt(y, m0 as u32 + 1, 1) else {
        return String::new();
    };
    if arabic {
        format!("{} {}", AR_MONTHS[m0 as usize], y)
    } else {
        first.format("%B %Y").to_string()
    }
}

fn month_of(d: NaiveDate) -> i32 {
    d.year() * 12 + d.month0() as i32
}

/// The 42 days shown for a month, Monday first.
pub fn month_days(ym: i32, today: NaiveDate, arabic: bool) -> Vec<(NaiveDate, bool, bool, String)> {
    let (y, m0) = (ym.div_euclid(12), ym.rem_euclid(12));
    let Some(first) = NaiveDate::from_ymd_opt(y, m0 as u32 + 1, 1) else {
        return Vec::new();
    };
    let start = first - Duration::days(i64::from(first.weekday().num_days_from_monday()));
    (0..42)
        .map(|i| {
            let d = start + Duration::days(i);
            (
                d,
                d.month() == first.month(),
                d == today,
                day_label_in(d, arabic),
            )
        })
        .collect()
}

/// A digit of Arabic-Indic or Persian script as ASCII.
fn ascii_digit(c: char) -> char {
    match c {
        '\u{660}'..='\u{669}' => char::from(b'0' + (c as u32 - 0x660) as u8),
        '\u{6F0}'..='\u{6F9}' => char::from(b'0' + (c as u32 - 0x6F0) as u8),
        c => c,
    }
}

/// A typed day as a date: `2026-12-18`, `2026/12/18`, or day and month in the order of the date
/// format in Settings (`18/12/2026`, `12/18/2026`, also with `-` or `.`), in any digits.
pub fn parse_date_in(text: &str, day_first: bool) -> Option<NaiveDate> {
    let t: String = text.trim().chars().map(ascii_digit).collect();
    let parts: Vec<&str> = t
        .split(['-', '/', '.', ' '])
        .filter(|p| !p.is_empty())
        .collect();
    let [a, b, c] = parts.as_slice() else {
        return None;
    };
    let n = |s: &str| s.parse::<u32>().ok();
    if a.len() == 4 {
        return NaiveDate::from_ymd_opt(n(a)? as i32, n(b)?, n(c)?);
    }
    let y = n(c)? as i32;
    let y = if c.len() == 2 { 2000 + y } else { y };
    let (d, m) = if day_first {
        (n(a)?, n(b)?)
    } else {
        (n(b)?, n(a)?)
    };
    NaiveDate::from_ymd_opt(y, m, d)
}

fn day_first() -> bool {
    matches!(formats::current().0, appearance::general::DateFormat::Dmy)
        || (matches!(formats::current().0, appearance::general::DateFormat::Auto) && arabic())
}

/// The day (`2026-12-24`) and the time (the Settings clock) of a `2026-12-24 09:00` text; an
/// empty part for one that is not there or does not read.
pub fn split_wall(text: &str) -> (String, String) {
    let t = text.trim();
    let (d, rest) = t.split_once(char::is_whitespace).unwrap_or((t, ""));
    let date = day(d).map(iso).unwrap_or_default();
    let time = crate::send_options::parse_time(rest.trim())
        .map(formats::clock)
        .unwrap_or_default();
    (date, time)
}

// ---- time zones --------------------------------------------------------------------------

/// A zone as people read it: "(UTC+02:00) Cairo, Africa" (the offset at `ms`). Empty for a name
/// that is not a zone.
pub fn zone_label(name: &str, ms: i64) -> String {
    let Ok(tz) = name.trim().parse::<formats::Tz>() else {
        return String::new();
    };
    let off = formats::zone_offset_min(tz, ms);
    let sign = if off < 0 { '-' } else { '+' };
    let (h, m) = (off.abs() / 60, off.abs() % 60);
    let region = name.trim().split('/').next().unwrap_or_default();
    let city = name
        .trim()
        .rsplit('/')
        .next()
        .unwrap_or_default()
        .replace('_', " ");
    if region == city || !name.contains('/') {
        format!("(UTC{sign}{h:02}:{m:02}) {city}")
    } else {
        format!(
            "(UTC{sign}{h:02}:{m:02}) {city}, {}",
            region.replace('_', " ")
        )
    }
}

/// Up to `limit` zones whose name or city contains the text (spaces count as `_`), by offset.
pub fn zone_matches(query: &str, ms: i64, limit: usize) -> Vec<(String, String)> {
    let q = query.trim().to_lowercase().replace(' ', "_");
    if q.is_empty() {
        return Vec::new();
    }
    let mut found: Vec<(i32, String, String)> = formats::zone_names()
        .filter(|n| n.to_lowercase().contains(&q))
        .filter_map(|n| {
            let tz = n.parse::<formats::Tz>().ok()?;
            Some((
                formats::zone_offset_min(tz, ms),
                n.to_owned(),
                zone_label(n, ms),
            ))
        })
        .collect();
    found.sort();
    found
        .into_iter()
        .take(limit)
        .map(|(_, n, l)| (n, l))
        .collect()
}

// ---- wiring ------------------------------------------------------------------------------

/// The pickers' pure helpers (no engine needed).
pub fn wire(window: &AppWindow) {
    let p = window.global::<PersonPickStore>();
    p.on_entries(|v| model(entries(&v).iter().map(person_of).collect()));
    p.on_with(|v, person, key| {
        with_person(&v, &person.name, &person.id, &person.email, &key).into()
    });
    p.on_without(|v, key| without(&v, &key).into());
    p.on_check_typed(|t, phone| check_typed(&t, phone).into());

    let d = window.global::<DatePick>();
    d.on_today(|| iso(today()).into());
    d.on_valid(|s| day(&s).is_some());
    d.on_add_days(|s, n| {
        day(&s)
            .map(|x| iso(x + Duration::days(i64::from(n))))
            .unwrap_or_default()
            .into()
    });
    d.on_compare(|a, b| match (day(&a), day(&b)) {
        (Some(a), Some(b)) => a.cmp(&b) as i32,
        _ => 0,
    });
    d.on_day_label(|s| {
        day(&s)
            .map(|x| day_label_in(x, arabic()))
            .unwrap_or_default()
            .into()
    });
    d.on_month_of(|s| month_of(day(&s).unwrap_or_else(today)));
    d.on_month_title(|ym| month_title_in(ym, arabic()).into());
    d.on_month_days(|ym| {
        model(
            month_days(ym, today(), arabic())
                .into_iter()
                .map(|(x, in_month, is_today, label)| PickDay {
                    iso: iso(x).into(),
                    number: x.day() as i32,
                    label: label.into(),
                    in_month,
                    today: is_today,
                })
                .collect(),
        )
    });
    d.on_weekdays(|| {
        let heads = if arabic() { AR_DAY_HEADS } else { EN_DAY_HEADS };
        model(heads.iter().map(|s| SharedString::from(*s)).collect())
    });
    d.on_parse_date(|s| {
        parse_date_in(&s, day_first())
            .map(iso)
            .unwrap_or_default()
            .into()
    });
    d.on_date_of(|s| split_wall(&s).0.into());
    d.on_time_of(|s| split_wall(&s).1.into());
    d.on_time_label(|m| formats::clock(m.clamp(0, 24 * 60 - 1)).into());
    d.on_parse_time(|s| crate::send_options::parse_time(&s).unwrap_or(-1));
    d.on_soon(|| {
        let now = formats::local_now().unwrap_or_else(|| Local::now().naive_local());
        let (day, minutes) = soon_after(now);
        format!("{} {}", iso(day), formats::clock(minutes)).into()
    });

    let g = window.global::<SettingsStore>();
    g.on_zone_label(|n| zone_label(&n, chrono::Utc::now().timestamp_millis()).into());
    g.on_zone_matches(|q| {
        model(
            zone_matches(&q, chrono::Utc::now().timestamp_millis(), 8)
                .into_iter()
                .map(|(v, l)| SOption {
                    v: v.into(),
                    l: l.into(),
                })
                .collect(),
        )
    });
}

/// The people picker's search: through the people engine. A text shorter than two letters
/// clears the suggestions at once.
pub fn install(window: &AppWindow, tx: tokio::sync::mpsc::UnboundedSender<Cmd>) {
    let weak = window.as_weak();
    window
        .global::<PersonPickStore>()
        .on_search(move |pick_box, text| {
            let Some(w) = weak.upgrade() else { return };
            let s = w.global::<PersonPickStore>();
            s.set_box(pick_box.clone());
            s.set_query(text.clone());
            if text.trim().chars().count() < 2 {
                s.set_results(ModelRc::default());
                s.set_searching(false);
                return;
            }
            s.set_searching(true);
            let _ = tx.send(Cmd::People(PeopleCmd::PickQuery(format!(
                "{pick_box}\u{1f}{text}"
            ))));
        });
}

impl UiHandle {
    /// The people found for a picker's search. An answer for a text the picker no longer holds
    /// is kept but not shown (the picker compares the text).
    pub fn person_pick(&self, pick_box: String, query: String, found: Vec<PickData>) {
        self.run(move |w: AppWindow| {
            let s = w.global::<PersonPickStore>();
            if s.get_box() != pick_box.as_str() || s.get_query() != query.as_str() {
                return;
            }
            s.set_results(model(found.into_iter().map(suggestion).collect()));
            s.set_searching(false);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_lists_its_people_once() {
        let v = "Ada Lovelace <ada@contoso.com>; bob@contoso.com, ADA@contoso.com,, ";
        assert_eq!(
            entries(v),
            vec![
                Entry {
                    name: "Ada Lovelace".into(),
                    addr: "ada@contoso.com".into()
                },
                Entry {
                    name: String::new(),
                    addr: "bob@contoso.com".into()
                },
            ]
        );
    }

    #[test]
    fn a_pick_adds_the_email_or_the_id_once() {
        let v = with_person(
            "",
            "Ada, Lovelace",
            "8:orgid:ada",
            "ada@contoso.com",
            "email",
        );
        assert_eq!(v, "Ada Lovelace <ada@contoso.com>");
        assert_eq!(
            with_person(&v, "Ada", "8:orgid:ada", "ADA@contoso.com", "email"),
            v,
            "already there"
        );
        let v = with_person(&v, "", "", "bob@contoso.com", "email");
        assert_eq!(v, "Ada Lovelace <ada@contoso.com>, bob@contoso.com");
        assert_eq!(
            with_person("", "Ada", "8:orgid:ada", "ada@contoso.com", "id"),
            "Ada <8:orgid:ada>"
        );
        assert_eq!(
            with_person("", "", "", "+20 100 123 4567", "id"),
            "+20 100 123 4567"
        );
    }

    #[test]
    fn a_removal_drops_one_person() {
        let v = "Ada Lovelace <ada@contoso.com>, bob@contoso.com";
        assert_eq!(without(v, "ada@contoso.com"), "bob@contoso.com");
        assert_eq!(
            without(v, "BOB@contoso.com"),
            "Ada Lovelace <ada@contoso.com>"
        );
        assert_eq!(without(v, "nobody"), v);
    }

    #[test]
    fn typed_text_is_taken_only_as_an_address_or_a_number() {
        assert_eq!(check_typed(" ada@contoso.com ", false), "");
        assert_eq!(check_typed("Ada", false), "email");
        assert_eq!(check_typed("ada@contoso", false), "email");
        assert_eq!(check_typed("+20 100 123 4567", true), "");
        assert_eq!(check_typed("+20 100 123 4567", false), "email");
        assert_eq!(check_typed("Ada", true), "phone");
    }

    #[test]
    fn typed_days_follow_the_date_format() {
        let d = |y, m, dd| NaiveDate::from_ymd_opt(y, m, dd);
        assert_eq!(parse_date_in("2026-12-18", false), d(2026, 12, 18));
        assert_eq!(parse_date_in("18/12/2026", true), d(2026, 12, 18));
        assert_eq!(parse_date_in("12/18/2026", false), d(2026, 12, 18));
        assert_eq!(parse_date_in("١٨/١٢/٢٠٢٦", true), d(2026, 12, 18));
        assert_eq!(parse_date_in("18.12.26", true), d(2026, 12, 18));
        assert_eq!(parse_date_in("2026-02-30", false), None);
        assert_eq!(parse_date_in("tomorrow", false), None);
    }

    #[test]
    fn a_month_is_six_weeks_from_a_monday() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 3).unwrap();
        let days = month_days(2026 * 12 + 11, today, false);
        assert_eq!(days.len(), 42);
        // December 2026 starts on a Tuesday: the grid starts on Monday, November 30.
        assert_eq!(days[0].0, NaiveDate::from_ymd_opt(2026, 11, 30).unwrap());
        assert!(!days[0].1);
        assert!(days[1].1);
        assert!(days.iter().filter(|d| d.2).count() == 1);
        assert_eq!(month_title_in(2026 * 12 + 11, false), "December 2026");
        assert_eq!(month_title_in(2026 * 12 + 11, true), "ديسمبر 2026");
    }

    #[test]
    fn a_custom_end_starts_on_the_next_half_hour_at_least_30_minutes_ahead() {
        let at = |h, m| {
            NaiveDate::from_ymd_opt(2026, 12, 4)
                .unwrap()
                .and_hms_opt(h, m, 0)
                .unwrap()
        };
        let d = NaiveDate::from_ymd_opt(2026, 12, 4).unwrap();
        assert_eq!(soon_after(at(9, 0)), (d, 9 * 60 + 30));
        assert_eq!(soon_after(at(9, 1)), (d, 10 * 60));
        assert_eq!(soon_after(at(9, 30)), (d, 10 * 60));
        assert_eq!(soon_after(at(23, 10)), (d.succ_opt().unwrap(), 0));
        assert_eq!(soon_after(at(23, 45)), (d.succ_opt().unwrap(), 30));
    }

    #[test]
    fn a_wall_time_splits_into_its_day_and_clock() {
        let (d, t) = split_wall("2026-12-24 09:00");
        assert_eq!(d, "2026-12-24");
        assert_eq!(crate::send_options::parse_time(&t), Some(9 * 60));
        assert_eq!(split_wall(""), (String::new(), String::new()));
        assert_eq!(split_wall("2026-12-24").0, "2026-12-24");
    }

    #[test]
    fn a_zone_reads_as_its_offset_and_city() {
        // 2026-12-03, no daylight saving in Cairo or Tokyo.
        let ms = 1_796_300_000_000;
        assert_eq!(zone_label("Africa/Cairo", ms), "(UTC+02:00) Cairo, Africa");
        assert_eq!(
            zone_label("America/New_York", ms),
            "(UTC-05:00) New York, America"
        );
        assert_eq!(zone_label("Not/AZone", ms), "");
        let found = zone_matches("cairo", ms, 8);
        assert_eq!(found[0].0, "Africa/Cairo");
        assert!(
            zone_matches("new york", ms, 8)
                .iter()
                .any(|(n, _)| n == "America/New_York")
        );
        assert!(zone_matches("", ms, 8).is_empty());
    }

    #[test]
    fn a_day_reads_in_english_and_arabic() {
        let d = NaiveDate::from_ymd_opt(2026, 12, 18).unwrap();
        assert_eq!(day_label_in(d, false), "Fri, Dec 18, 2026");
        assert_eq!(day_label_in(d, true), "الجمعة، 18 ديسمبر 2026");
    }
}
