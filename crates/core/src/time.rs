//! Timestamps and the relative and elapsed labels T3 Code shows.

use std::fmt;

use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// Milliseconds since the Unix epoch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Ts(pub i64);

impl Ts {
    pub fn now() -> Self {
        Self(Timestamp::now().as_millisecond())
    }

    /// Reads an ISO 8601 timestamp. The server always sends UTC with milliseconds, so that
    /// form skips the general parser.
    pub fn parse(text: &str) -> Option<Self> {
        parse_utc(text.as_bytes()).or_else(|| text.parse::<Timestamp>().ok().map(|ts| ts.as_millisecond())).map(Self)
    }

    pub fn since(self, earlier: Self) -> i64 {
        self.0 - earlier.0
    }
}

fn parse_utc(text: &[u8]) -> Option<i64> {
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        text.get(range)?
            .iter()
            .try_fold(0i64, |value, byte| byte.is_ascii_digit().then(|| value * 10 + i64::from(byte - b'0')))
    };
    let punctuation = [(4, b'-'), (7, b'-'), (10, b'T'), (13, b':'), (16, b':')];
    if text.last() != Some(&b'Z') || punctuation.iter().any(|&(ix, byte)| text.get(ix) != Some(&byte)) {
        return None;
    }
    let (year, month, day) = (digits(0..4)?, digits(5..7)?, digits(8..10)?);
    let (hour, minute, second) = (digits(11..13)?, digits(14..16)?, digits(17..19)?);
    let millis = match text.len() {
        20 => 0,
        24 if text[19] == b'.' => digits(20..23)?,
        _ => return None,
    };
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    // Days from civil (Howard Hinnant).
    let shifted_year = if month <= 2 { year - 1 } else { year };
    let era = shifted_year.div_euclid(400);
    let year_of_era = shifted_year.rem_euclid(400);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    Some(days * DAY + hour * HOUR + minute * MINUTE + second * 1000 + millis)
}

impl Serialize for Ts {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_i64(self.0)
    }
}

impl<'de> Deserialize<'de> for Ts {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct Visitor;
        impl de::Visitor<'_> for Visitor {
            type Value = Ts;
            fn expecting(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
                formatter.write_str("an ISO 8601 timestamp")
            }
            fn visit_str<E: de::Error>(self, value: &str) -> Result<Ts, E> {
                Ts::parse(value).ok_or_else(|| E::invalid_value(de::Unexpected::Str(value), &self))
            }
            fn visit_i64<E: de::Error>(self, value: i64) -> Result<Ts, E> {
                Ok(Ts(value))
            }
            fn visit_u64<E: de::Error>(self, value: u64) -> Result<Ts, E> {
                i64::try_from(value).map(Ts).map_err(E::custom)
            }
        }
        deserializer.deserialize_any(Visitor)
    }
}

/// "now", "5m", "3h" or "2d", as thread rows show it.
pub fn compact_relative(at: Ts, now: Ts) -> String {
    let elapsed = now.since(at).max(0);
    match elapsed {
        0..MINUTE => "now".into(),
        MINUTE..HOUR => format!("{}m", elapsed / MINUTE),
        HOUR..DAY => format!("{}h", elapsed / HOUR),
        _ => format!("{}d", elapsed / DAY),
    }
}

/// "just now", "5m ago", "3h ago" or "2d ago".
pub fn relative(at: Ts, now: Ts) -> String {
    match compact_relative(at, now) {
        now if now == "now" => "just now".into(),
        elapsed => format!("{elapsed} ago"),
    }
}

/// Milliseconds until any relative label next changes.
pub fn until_relative_change(at: Ts, now: Ts) -> i64 {
    let elapsed = now.since(at).max(0);
    let unit = if elapsed < HOUR {
        MINUTE
    } else if elapsed < DAY {
        HOUR
    } else {
        DAY
    };
    unit - elapsed % unit
}

/// Whole seconds, such as "0s", "54s", "19m 15s" or "1h 2m 3s".
pub fn whole_seconds(duration_ms: i64) -> String {
    let total = duration_ms.max(0) / 1000;
    let (hours, minutes, seconds) = (total / 3600, total % 3600 / 60, total % 60);
    match (hours, minutes, seconds) {
        (0, 0, seconds) => format!("{seconds}s"),
        (0, minutes, seconds) => format!("{minutes}m {seconds}s"),
        (hours, 0, 0) => format!("{hours}h"),
        (hours, 0, seconds) => format!("{hours}h {seconds}s"),
        (hours, minutes, seconds) => format!("{hours}h {minutes}m {seconds}s"),
    }
}

/// Token counts such as "812", "13.1K", "301K" or "1.05M".
pub fn tokens(value: f64) -> String {
    let rounded = value.round();
    if rounded.abs() < 1000.0 {
        return format!("{rounded}");
    }
    let suffixes = ["K", "M", "B", "T"];
    let mut unit = 0;
    while value.abs() / 1000f64.powi(unit as i32 + 1) >= 999.5 && unit + 1 < suffixes.len() {
        unit += 1;
    }
    let scaled = value / 1000f64.powi(unit as i32 + 1);
    let digits = if scaled.abs() >= 100.0 {
        0
    } else if scaled.abs() >= 10.0 {
        1
    } else {
        2
    };
    let factor = 10f64.powi(digits);
    let text = format!("{:.*}", digits as usize, (scaled * factor).round() / factor);
    let text = if text.contains('.') { text.trim_end_matches('0').trim_end_matches('.') } else { &text };
    format!("{text}{}", suffixes[unit])
}

/// Formats wall-clock times in the system's zone.
#[derive(Clone, Debug)]
pub struct Clock {
    zone: TimeZone,
    twelve_hour: bool,
}

impl Clock {
    pub fn system() -> Self {
        Self { zone: TimeZone::system(), twelve_hour: locale_is_twelve_hour() }
    }

    pub fn new(zone: TimeZone, twelve_hour: bool) -> Self {
        Self { zone, twelve_hour }
    }

    pub fn zone(&self) -> &TimeZone {
        &self.zone
    }

    pub fn is_twelve_hour(&self) -> bool {
        self.twelve_hour
    }

    /// The day and the time to the second, such as "1/2/2027, 3:04:05 PM".
    pub fn full(&self, at: Ts) -> String {
        let Ok(at) = Timestamp::from_millisecond(at.0) else { return String::new() };
        let at = at.to_zoned(self.zone.clone());
        let (minute, second) = (at.minute(), at.second());
        if !self.twelve_hour {
            return format!("{}, {:02}:{minute:02}:{second:02}", at.date(), at.hour());
        }
        let hour = if at.hour() % 12 == 0 { 12 } else { at.hour() % 12 };
        let half = if at.hour() < 12 { "AM" } else { "PM" };
        format!("{}/{}/{}, {hour}:{minute:02}:{second:02} {half}", at.month(), at.day(), at.year())
    }

    /// The time alone today, "yesterday at 3:06 PM" the day before, and with the date earlier.
    pub fn day_aware(&self, at: Ts, now: Ts) -> String {
        let (Ok(at), Ok(now)) = (Timestamp::from_millisecond(at.0), Timestamp::from_millisecond(now.0)) else {
            return String::new();
        };
        let (at, now) = (at.to_zoned(self.zone.clone()), now.to_zoned(self.zone.clone()));
        let time = if self.twelve_hour {
            let hour = at.hour().rem_euclid(12);
            let hour = if hour == 0 { 12 } else { hour };
            format!("{hour}:{:02} {}", at.minute(), if at.hour() < 12 { "AM" } else { "PM" })
        } else {
            format!("{:02}:{:02}", at.hour(), at.minute())
        };
        let days = at.date().until(now.date()).map_or(0, |span| span.get_days());
        if days <= 0 {
            time
        } else if days == 1 {
            format!("yesterday at {time}")
        } else if self.twelve_hour {
            let (month, day) = (at.month(), at.day());
            if at.year() == now.year() {
                format!("{month}/{day} {time}")
            } else {
                format!("{month}/{day}/{} {time}", at.year())
            }
        } else {
            format!("{} {time}", at.date())
        }
    }
}

/// T3 Code asks the browser's locale. Outside a browser the `LC_TIME` family answers, and only
/// a handful of English-speaking regions still use a 12-hour clock.
fn locale_is_twelve_hour() -> bool {
    let locale = ["LC_ALL", "LC_TIME", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default();
    let locale = locale.split('.').next().unwrap_or_default();
    matches!(locale, "" | "C" | "POSIX" | "en_US" | "en_CA" | "en_AU" | "en_NZ" | "en_IN" | "en_PH")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ts(text: &str) -> Ts {
        Ts::parse(text).unwrap()
    }

    #[test]
    fn parses_like_the_general_parser() {
        for text in
            ["2026-12-31T11:07:54.123Z", "2024-02-29T00:00:00.000Z", "1970-01-01T00:00:00Z", "2000-03-01T23:59:59.999Z"]
        {
            let expected = text.parse::<Timestamp>().unwrap().as_millisecond();
            assert_eq!(parse_utc(text.as_bytes()), Some(expected), "{text}");
        }
        assert_eq!(ts("2026-12-31T15:07:54.123+04:00"), ts("2026-12-31T11:07:54.123Z"));
        assert_eq!(Ts::parse("not a date"), None);
        assert_eq!(Ts::parse("2026-13-31T11:07:54.123Z"), None);
    }

    #[test]
    fn relative_labels() {
        let now = Ts(10 * DAY);
        let ago = |ms: i64| Ts(now.0 - ms);
        assert_eq!(compact_relative(ago(59_999), now), "now");
        assert_eq!(compact_relative(ago(MINUTE), now), "1m");
        assert_eq!(compact_relative(ago(HOUR - 1), now), "59m");
        assert_eq!(compact_relative(ago(5 * HOUR), now), "5h");
        assert_eq!(compact_relative(ago(2 * DAY + 5), now), "2d");
        assert_eq!(compact_relative(ago(-5_000), now), "now");
        assert_eq!(relative(ago(5 * MINUTE), now), "5m ago");
        assert_eq!(relative(ago(0), now), "just now");
        assert_eq!(until_relative_change(ago(MINUTE + 1), now), MINUTE - 1);
    }

    #[test]
    fn durations() {
        assert_eq!(whole_seconds(0), "0s");
        assert_eq!(whole_seconds(54_900), "54s");
        assert_eq!(whole_seconds(1_155_000), "19m 15s");
        assert_eq!(whole_seconds(3_600_000), "1h");
        assert_eq!(whole_seconds(3_605_000), "1h 5s");
        assert_eq!(whole_seconds(3_665_000), "1h 1m 5s");
    }

    #[test]
    fn token_counts() {
        assert_eq!(tokens(812.0), "812");
        assert_eq!(tokens(13_100.0), "13.1K");
        assert_eq!(tokens(301_000.0), "301K");
        assert_eq!(tokens(1_050_000.0), "1.05M");
        assert_eq!(tokens(999_999.0), "1M");
        assert_eq!(tokens(1_200.0), "1.2K");
    }

    #[test]
    fn day_aware_times() {
        let clock = Clock::new(TimeZone::UTC, true);
        let now = ts("2026-12-31T15:00:00.000Z");
        assert_eq!(clock.day_aware(ts("2026-12-31T00:06:00.000Z"), now), "12:06 AM");
        assert_eq!(clock.day_aware(ts("2026-12-30T15:06:00.000Z"), now), "yesterday at 3:06 PM");
        assert_eq!(clock.day_aware(ts("2026-12-01T12:06:00.000Z"), now), "12/1 12:06 PM");
        assert_eq!(clock.day_aware(ts("2025-12-01T12:06:00.000Z"), now), "12/1/2025 12:06 PM");
        let clock = Clock::new(TimeZone::UTC, false);
        assert_eq!(clock.day_aware(ts("2026-12-31T00:06:00.000Z"), now), "00:06");
        assert_eq!(clock.day_aware(ts("2026-12-01T12:06:00.000Z"), now), "2026-12-01 12:06");
    }

    #[test]
    fn a_full_time_has_its_day_and_seconds() {
        let full = |twelve_hour, at| Clock::new(TimeZone::UTC, twelve_hour).full(ts(at));
        assert_eq!(full(true, "2027-01-02T15:04:05.000Z"), "1/2/2027, 3:04:05 PM");
        assert_eq!(full(true, "2027-01-02T00:04:05.000Z"), "1/2/2027, 12:04:05 AM");
        assert_eq!(full(false, "2027-01-02T05:04:05.000Z"), "2027-01-02, 05:04:05");
    }
}
