//! The five prayer times of a day, computed on the device with no network.
//!
//! The method is the Egyptian General Authority of Survey: Fajr at 19.5 degrees below the horizon,
//! Isha at 17.5, Asr when a shadow is as long as the object plus its noon shadow (the standard
//! factor, 1), Maghrib at sunset, Dhuhr a minute after the sun is highest (as the tables do). The
//! astronomy is the usual low-precision sun position (the formulas of PrayTimes.org), good to
//! about a minute for any date this century. It is plain `std`, in unix seconds.

/// One of the five prayers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Prayer {
    Fajr,
    Dhuhr,
    Asr,
    Maghrib,
    Isha,
}

impl Prayer {
    /// The name in logs, and the key the page turns into a translated name.
    pub fn key(self) -> &'static str {
        match self {
            Prayer::Fajr => "fajr",
            Prayer::Dhuhr => "dhuhr",
            Prayer::Asr => "asr",
            Prayer::Maghrib => "maghrib",
            Prayer::Isha => "isha",
        }
    }
}

const FAJR_ANGLE: f64 = 19.5;
const ISHA_ANGLE: f64 = 17.5;
/// The sun's centre this far below the horizon is sunrise and sunset (refraction and radius).
const HORIZON_ANGLE: f64 = 0.833;
/// Dhuhr is noon plus this, so it is never before the sun has passed its highest point.
const DHUHR_AFTER_NOON_MIN: f64 = 1.0;

fn rad(deg: f64) -> f64 {
    deg.to_radians()
}

fn fix_angle(a: f64) -> f64 {
    a.rem_euclid(360.0)
}

fn fix_hour(h: f64) -> f64 {
    h.rem_euclid(24.0)
}

/// The Julian day number at 0h UT of a Gregorian date.
fn julian(year: i32, month: u32, day: u32) -> f64 {
    let (mut y, mut m) = (i64::from(year), i64::from(month));
    if m <= 2 {
        y -= 1;
        m += 12;
    }
    let a = y.div_euclid(100);
    let b = 2 - a + a.div_euclid(4);
    (365.25 * (y + 4716) as f64).floor()
        + (30.6001 * (m + 1) as f64).floor()
        + f64::from(day)
        + b as f64
        - 1524.5
}

/// The sun's declination (degrees) and the equation of time (hours) at a Julian day.
fn sun(jd: f64) -> (f64, f64) {
    let d = jd - 2451545.0;
    let g = fix_angle(357.529 + 0.98560028 * d);
    let q = fix_angle(280.459 + 0.98564736 * d);
    let l = fix_angle(q + 1.915 * rad(g).sin() + 0.020 * rad(2.0 * g).sin());
    let e = 23.439 - 0.00000036 * d;
    let ra = fix_hour(
        (rad(e).cos() * rad(l).sin())
            .atan2(rad(l).cos())
            .to_degrees()
            / 15.0,
    );
    let mut eq = q / 15.0 - ra;
    if eq > 12.0 {
        eq -= 24.0;
    } else if eq < -12.0 {
        eq += 24.0;
    }
    let dec = (rad(e).sin() * rad(l).sin()).asin().to_degrees();
    (dec, eq)
}

/// The computing of one day at one place: hours in the zone of the day, from its midnight.
struct Place {
    /// The Julian day at the place's longitude, so the sun is read where it is.
    jd: f64,
    lat: f64,
    /// Hours to add to a solar time to get the zone's clock time.
    shift: f64,
}

impl Place {
    fn noon(&self, t: f64) -> f64 {
        fix_hour(12.0 - sun(self.jd + t).1)
    }

    /// When the sun is `angle` degrees below the horizon, before noon (`before`) or after.
    fn at_angle(&self, angle: f64, t: f64, before: bool) -> f64 {
        let dec = sun(self.jd + t).0;
        let x = (-rad(angle).sin() - rad(dec).sin() * rad(self.lat).sin())
            / (rad(dec).cos() * rad(self.lat).cos());
        let span = x.clamp(-1.0, 1.0).acos().to_degrees() / 15.0;
        self.noon(t) + if before { -span } else { span }
    }

    /// When a shadow is `factor` times the object plus its noon shadow.
    fn asr(&self, factor: f64, t: f64) -> f64 {
        let dec = sun(self.jd + t).0;
        let angle = -(1.0 / (factor + rad((self.lat - dec).abs()).tan()))
            .atan()
            .to_degrees();
        self.at_angle(angle, t, false)
    }
}

/// The days between 1970-01-01 and a Gregorian date, as seconds at 00:00 UTC of that date.
fn midnight_utc(year: i32, month: u32, day: u32) -> i64 {
    ((julian(year, month, day) - 2440587.5) * 86400.0).round() as i64
}

/// The five prayers of a day as unix seconds, rounded to the minute, in the order of the day.
///
/// `(year, month, day)` is the date in the place's zone, `utc_offset_secs` that zone's offset on
/// that day (daylight saving included), `lat` and `lng` in degrees (east positive).
pub fn day_times(
    date: (i32, u32, u32),
    utc_offset_secs: i32,
    lat: f64,
    lng: f64,
) -> [(Prayer, i64); 5] {
    let (year, month, day) = date;
    let place = Place {
        jd: julian(year, month, day) - lng / 360.0,
        lat,
        shift: f64::from(utc_offset_secs) / 3600.0 - lng / 15.0,
    };
    // The sun moves little in a day: the first guesses of the hour are enough for the angles.
    let fajr = place.at_angle(FAJR_ANGLE, 5.0 / 24.0, true);
    let dhuhr = place.noon(12.0 / 24.0) + DHUHR_AFTER_NOON_MIN / 60.0;
    let asr = place.asr(1.0, 13.0 / 24.0);
    let maghrib = place.at_angle(HORIZON_ANGLE, 18.0 / 24.0, false);
    let isha = place.at_angle(ISHA_ANGLE, 18.0 / 24.0, false);
    let local_midnight = midnight_utc(year, month, day) - i64::from(utc_offset_secs);
    let at = |h: f64| local_midnight + ((h + place.shift) * 60.0).round() as i64 * 60;
    [
        (Prayer::Fajr, at(fajr)),
        (Prayer::Dhuhr, at(dhuhr)),
        (Prayer::Asr, at(asr)),
        (Prayer::Maghrib, at(maghrib)),
        (Prayer::Isha, at(isha)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    const CAIRO: (f64, f64) = (30.0444, 31.2357);

    /// Seconds into the local day of a time, as minutes.
    fn minute_of_day(t: i64, date: (i32, u32, u32), offset: i32) -> i64 {
        (t - (midnight_utc(date.0, date.1, date.2) - i64::from(offset))) / 60
    }

    fn hm(h: i64, m: i64) -> i64 {
        h * 60 + m
    }

    /// The times a published table gives for Cairo (the Egyptian General Authority of Survey
    /// method, as the Aladhan service lists it), within two minutes.
    fn check(date: (i32, u32, u32), offset_hours: i32, expected: [(i64, i64); 5]) {
        let offset = offset_hours * 3600;
        let times = day_times(date, offset, CAIRO.0, CAIRO.1);
        for ((prayer, t), (h, m)) in times.iter().zip(expected) {
            let got = minute_of_day(*t, date, offset);
            assert!(
                (got - hm(h, m)).abs() <= 2,
                "{} on {date:?}: got {}:{:02}, want {h}:{m:02}",
                prayer.key(),
                got / 60,
                got % 60
            );
        }
    }

    #[test]
    fn cairo_in_midwinter() {
        // 2026-12-21, UTC+2.
        check(
            (2026, 12, 21),
            2,
            [(5, 14), (11, 53), (14, 41), (16, 59), (18, 23)],
        );
    }

    #[test]
    fn cairo_in_midsummer_with_daylight_saving() {
        // 2026-06-21, UTC+3.
        check(
            (2026, 6, 21),
            3,
            [(4, 8), (12, 57), (16, 32), (19, 59), (21, 33)],
        );
    }

    #[test]
    fn cairo_at_the_equinox() {
        // 2026-03-21, UTC+2.
        check(
            (2026, 3, 21),
            2,
            [(4, 31), (12, 2), (15, 29), (18, 7), (19, 25)],
        );
    }

    #[test]
    fn the_prayers_come_in_order_through_the_year() {
        for month in 1..=12 {
            let t = day_times((2026, month, 15), 2 * 3600, 31.2001, 29.9187);
            assert!(
                t.windows(2).all(|w| w[0].1 < w[1].1),
                "month {month}: {t:?}"
            );
        }
    }

    #[test]
    fn the_zone_only_changes_the_clock_not_the_instants() {
        // The same place and date read in UTC and in UTC+2 give the same instants.
        let a = day_times((2026, 12, 21), 0, CAIRO.0, CAIRO.1);
        let b = day_times((2026, 12, 21), 2 * 3600, CAIRO.0, CAIRO.1);
        assert_eq!(a, b);
    }
}
