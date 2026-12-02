//! Minimal UTC timestamps, so the crate needs no date library.
//!
//! Accepts ISO 8601 as used by Open-Meteo: `2026-06-21T12:00`, optionally with
//! seconds and a trailing `Z`.

use std::fmt;
use std::str::FromStr;

/// Seconds since 1970-01-01T00:00:00Z.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Timestamp(pub i64);

impl Timestamp {
    /// Build from a UTC calendar date and time.
    pub fn from_utc(year: i32, month: u32, day: u32, hour: u32, minute: u32, second: u32) -> Self {
        let days = days_from_civil(year, month, day);
        Timestamp(days * 86_400 + i64::from(hour * 3600 + minute * 60 + second))
    }

    /// The Julian day, e.g. 2451545.0 at 2000-01-01T12:00Z.
    pub fn julian_day(self) -> f64 {
        self.0 as f64 / 86_400.0 + 2_440_587.5
    }

    /// Day of the year, 1 to 366.
    pub fn day_of_year(self) -> u32 {
        let (y, _, _) = self.date();
        (self.0.div_euclid(86_400) - days_from_civil(y, 1, 1) + 1) as u32
    }

    /// Minutes since midnight UTC, with fractions.
    pub fn minutes_of_day(self) -> f64 {
        self.0.rem_euclid(86_400) as f64 / 60.0
    }

    /// (year, month, day) in UTC.
    pub fn date(self) -> (i32, u32, u32) {
        civil_from_days(self.0.div_euclid(86_400))
    }

    /// Shift by a number of seconds.
    pub fn plus_seconds(self, s: i64) -> Self {
        Timestamp(self.0 + s)
    }
}

impl fmt::Display for Timestamp {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (y, m, d) = self.date();
        let secs = self.0.rem_euclid(86_400);
        write!(
            f,
            "{y:04}-{m:02}-{d:02}T{:02}:{:02}",
            secs / 3600,
            secs % 3600 / 60
        )
    }
}

/// A timestamp could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseTimeError(pub String);

impl fmt::Display for ParseTimeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "invalid timestamp `{}`, expected e.g. 2026-06-21T12:00",
            self.0
        )
    }
}

impl std::error::Error for ParseTimeError {}

impl FromStr for Timestamp {
    type Err = ParseTimeError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let err = || ParseTimeError(s.to_owned());
        let t = s.trim().trim_end_matches('Z');
        let (date, time) = t.split_once(['T', ' ']).unwrap_or((t, "00:00"));
        let mut d = date.splitn(3, '-').map(str::parse::<i64>);
        let (y, mo, da) = match (d.next(), d.next(), d.next()) {
            (Some(Ok(y)), Some(Ok(m)), Some(Ok(d))) => (y, m, d),
            _ => return Err(err()),
        };
        let parts: Vec<_> = time.split(':').map(str::parse::<u32>).collect();
        let (h, mi, se) = match parts.as_slice() {
            [Ok(h), Ok(m)] => (*h, *m, 0),
            [Ok(h), Ok(m), Ok(s)] => (*h, *m, *s),
            _ => return Err(err()),
        };
        if !(1..=12).contains(&mo) || !(1..=31).contains(&da) || h > 23 || mi > 59 || se > 60 {
            return Err(err());
        }
        Ok(Timestamp::from_utc(
            y as i32, mo as u32, da as u32, h, mi, se,
        ))
    }
}

/// Days since 1970-01-01 for a proleptic Gregorian date (Howard Hinnant's algorithm).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = i64::from(y) - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let m = i64::from(m);
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(d) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Inverse of [`days_from_civil`].
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y as i32, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unix_epoch_and_j2000() {
        assert_eq!("1970-01-01T00:00".parse::<Timestamp>().unwrap().0, 0);
        let j2000: Timestamp = "2000-01-01T12:00Z".parse().unwrap();
        assert_eq!(j2000.0, 946_728_000);
        assert!((j2000.julian_day() - 2_451_545.0).abs() < 1e-9);
    }

    #[test]
    fn round_trip_dates() {
        for days in (-800_000..800_000).step_by(997) {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
    }

    #[test]
    fn day_of_year_and_display() {
        let t: Timestamp = "2024-12-31T23:30:15".parse().unwrap();
        assert_eq!(t.day_of_year(), 366);
        assert_eq!(t.to_string(), "2024-12-31T23:30");
        assert_eq!("2026-03-01".parse::<Timestamp>().unwrap().day_of_year(), 60);
    }

    #[test]
    fn rejects_garbage() {
        assert!("2026-13-01T00:00".parse::<Timestamp>().is_err());
        assert!("yesterday".parse::<Timestamp>().is_err());
        assert!("2026-01-01T25:00".parse::<Timestamp>().is_err());
    }
}
