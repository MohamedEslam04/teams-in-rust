//! "Change my status at prayer times" (Settings › General › Prayer times).
//!
//! The five prayers of the day are computed on this computer (`prayer/times.rs`, the Egyptian
//! General Authority of Survey method) for the city chosen in Settings. A little after each adhan
//! (the "Starts" choice), if my status is Available and I am not in a call or meeting, Be right back
//! is set with the service's own end time, so the service puts Available back when the "Lasts" time
//! is over, even with IronTeams closed. Any other status (Busy, Do not disturb, Appear away, Appear
//! offline, Be right back already) is never touched, and neither is a status changed by hand during
//! the window: each prayer is looked at once a day (`prayer/decide.rs` is the pure decision).
//! Started late (after sleep, or IronTeams opened inside a window) it sets only what is left, if
//! more than two minutes. Every decision is logged at info.
//!
//! The settings are `prayer.json` in the config directory, off until switched on.

use super::Engine;
use super::expiry;
use super::settings::{SettingsCmd, read_json};
use chrono::{DateTime, Local, TimeZone, Timelike, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::Arc;
use std::time::Duration;
use teams_proto::time::now_ms;

pub mod cities;
mod decide;
mod times;

use decide::{Decision, Rule, window};
use times::Prayer;

pub const FILE: &str = "prayer.json";

/// The choices of "Starts" (minutes after the adhan) and "Lasts" (minutes).
pub const STARTS: [u32; 4] = [0, 5, 10, 15];
pub const LASTS: [u32; 3] = [15, 20, 30];

/// How often the next prayer is looked at.
const TICK: Duration = Duration::from_secs(30);

/// What Settings saves in `prayer.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PrayerPrefs {
    pub enabled: bool,
    /// The English name of the city (`cities::CITIES`).
    pub city: String,
    pub start_after_min: u32,
    pub lasts_min: u32,
}

impl Default for PrayerPrefs {
    fn default() -> Self {
        PrayerPrefs {
            enabled: false,
            city: cities::DEFAULT.into(),
            start_after_min: 10,
            lasts_min: 20,
        }
    }
}

impl PrayerPrefs {
    /// The rule for the decision; a saved number that is not one of the choices is the default.
    fn rule(&self) -> Rule {
        let d = PrayerPrefs::default();
        let pick = |v: u32, choices: &[u32], default: u32| {
            if choices.contains(&v) { v } else { default }
        };
        Rule {
            enabled: self.enabled,
            start_after_min: i64::from(pick(self.start_after_min, &STARTS, d.start_after_min)),
            lasts_min: i64::from(pick(self.lasts_min, &LASTS, d.lasts_min)),
        }
    }
}

/// The saved prayer settings (read each time: the file is tiny, so a change in Settings applies at
/// the next look).
pub fn prayer_prefs() -> PrayerPrefs {
    session::Paths::new()
        .map(|p| read_json(&p.config_dir.join(FILE)))
        .unwrap_or_default()
}

/// Today's five prayers (unix seconds) at `city`, on the date of `now` in this computer's zone.
fn today(now: i64, city: &cities::City) -> [(Prayer, i64); 5] {
    use chrono::Datelike;
    let local = Local
        .timestamp_opt(now, 0)
        .single()
        .unwrap_or_else(Local::now);
    // The offset at midday, so a day with a clock change is read right from morning to evening.
    let noon = local.date_naive().and_hms_opt(12, 0, 0);
    let offset = noon
        .and_then(|n| Local.from_local_datetime(&n).earliest())
        .map_or(local.offset().local_minus_utc(), |t| {
            t.offset().local_minus_utc()
        });
    times::day_times(
        (local.year(), local.month(), local.day()),
        offset,
        city.lat,
        city.lng,
    )
}

/// One line of the Prayer times list in Settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DayRow {
    /// `fajr`, `dhuhr`, `asr`, `maghrib`, `isha`: the page turns it into the translated name.
    pub key: &'static str,
    /// The time of the adhan, in the chosen clock format.
    pub adhan: String,
    /// When Be right back starts and ends.
    pub from: String,
    pub to: String,
    /// The prayer whose window is on or next.
    pub next: bool,
}

fn clock_text(at: i64) -> String {
    Local
        .timestamp_opt(at, 0)
        .single()
        .map(|t| appearance::formats::clock((t.hour() * 60 + t.minute()) as i32))
        .unwrap_or_default()
}

/// Today's prayers with their Be right back windows, for the page.
pub fn day_rows(prefs: &PrayerPrefs, now: i64) -> Vec<DayRow> {
    let rule = prefs.rule();
    let mut next_marked = false;
    today(now, cities::by_name(&prefs.city))
        .into_iter()
        .map(|(prayer, adhan)| {
            let (from, to) = window(adhan, &rule);
            let next = !next_marked && to > now;
            next_marked |= next;
            DayRow {
                key: prayer.key(),
                adhan: clock_text(adhan),
                from: clock_text(from),
                to: clock_text(to),
                next,
            }
        })
        .collect()
}

impl Engine {
    /// Starts looking at the prayer times (live work accounts only: it sets my status).
    pub(super) fn start_prayer_status(self: &Arc<Self>) {
        let e = self.clone();
        tokio::spawn(async move {
            // The adhan (unix seconds) of each prayer already settled.
            let mut settled = HashSet::new();
            loop {
                e.prayer_tick(&mut settled).await;
                tokio::time::sleep(TICK).await;
            }
        });
    }

    async fn prayer_tick(self: &Arc<Self>, settled: &mut HashSet<i64>) {
        let prefs = prayer_prefs();
        if !prefs.enabled {
            return;
        }
        let rule = prefs.rule();
        let now = now_ms() / 1000;
        settled.retain(|adhan| *adhan > now - 2 * 86_400);
        let status = super::people_presence::known(&self.me);
        let in_call = super::call_presence::in_call();
        for (prayer, adhan) in today(now, cities::by_name(&prefs.city)) {
            if settled.contains(&adhan) {
                continue;
            }
            match decide::decide(now, adhan, &rule, &status, in_call) {
                Decision::Skip(why) if !why.is_final() => {}
                Decision::Skip(why) => {
                    settled.insert(adhan);
                    tracing::info!(
                        prayer = prayer.key(),
                        status = status.as_str(),
                        in_call,
                        reason = why.text(),
                        "prayer status: skipped"
                    );
                }
                Decision::Apply { until } => {
                    settled.insert(adhan);
                    let Some(end) = DateTime::<Utc>::from_timestamp(until, 0) else {
                        continue;
                    };
                    tracing::info!(
                        prayer = prayer.key(),
                        minutes_left = (until - now) / 60,
                        "prayer status: applied, Be right back until {}",
                        expiry::iso(end)
                    );
                    let cmd = SettingsCmd::SetStatus("BeRightBack".into(), Some(expiry::iso(end)));
                    if let Err(e) = self.settings_cmd(cmd).await {
                        tracing::warn!(%e, prayer = prayer.key(), "prayer status: could not set Be right back");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn off_by_default_with_ten_minutes_after_and_twenty_long() {
        let p = PrayerPrefs::default();
        assert!(!p.enabled);
        assert_eq!(
            (p.city.as_str(), p.start_after_min, p.lasts_min),
            ("Cairo", 10, 20)
        );
        // A file saved with only the switch keeps the other defaults.
        let p: PrayerPrefs = serde_json::from_str(r#"{"enabled":true}"#).unwrap();
        assert!(p.enabled && p.start_after_min == 10 && p.lasts_min == 20);
    }

    #[test]
    fn a_number_that_is_not_a_choice_reads_as_the_default() {
        let p = PrayerPrefs {
            enabled: true,
            start_after_min: 7,
            lasts_min: 99,
            ..Default::default()
        };
        let r = p.rule();
        assert_eq!((r.start_after_min, r.lasts_min), (10, 20));
        let p = PrayerPrefs {
            start_after_min: 0,
            lasts_min: 30,
            ..p
        };
        let r = p.rule();
        assert_eq!((r.start_after_min, r.lasts_min), (0, 30));
    }

    #[test]
    fn the_page_lists_five_prayers_and_marks_the_next_one() {
        let prefs = PrayerPrefs::default();
        let now = now_ms() / 1000;
        let rows = day_rows(&prefs, now);
        assert_eq!(
            rows.iter().map(|r| r.key).collect::<Vec<_>>(),
            ["fajr", "dhuhr", "asr", "maghrib", "isha"]
        );
        assert!(rows.iter().filter(|r| r.next).count() <= 1);
        assert!(
            rows.iter()
                .all(|r| !r.adhan.is_empty() && !r.from.is_empty())
        );
        // The rows after the marked one are the ones still to come.
        if let Some(i) = rows.iter().position(|r| r.next) {
            assert!(rows[..i].iter().all(|r| !r.next));
        }
    }

    #[test]
    fn the_prefs_survive_a_save() {
        let dir = std::env::temp_dir().join(format!("prayer-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut l = super::super::settings::Local::load(&dir);
        assert_eq!(l.prayer, PrayerPrefs::default());
        l.prayer.enabled = true;
        l.prayer.city = "Luxor".into();
        l.prayer.lasts_min = 30;
        l.save_prayer().unwrap();
        let again = super::super::settings::Local::load(&dir);
        assert_eq!(again.prayer, l.prayer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
