//! Money, counts and times as T3 Code's usage page writes them, in its English.

use jiff::{Timestamp, Zoned};

use super::{CostQuality, SavingsStatus};
use crate::time::{Clock, Ts};

const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;
const DAY: i64 = 24 * HOUR;

/// "$1,234.56".
pub fn usd(value: f64) -> String {
    let cents = (value.abs() * 100.).round();
    let whole = (cents / 100.).trunc();
    let sign = if value < 0. && cents > 0. { "-" } else { "" };
    format!("{sign}${}.{:02}", grouped(whole), (cents - whole * 100.) as u64)
}

/// "12,345".
pub fn count(value: f64) -> String {
    let rounded = value.round();
    let sign = if rounded < 0. { "-" } else { "" };
    format!("{sign}{}", grouped(rounded.abs()))
}

fn grouped(whole: f64) -> String {
    let digits = format!("{whole:.0}");
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// "950", "1.50K", "12.3M", "420B". The unit is chosen after rounding, so 999,999 reads "1M".
pub fn tokens(value: f64) -> String {
    if value.round().abs() < 1e3 {
        return count(value);
    }
    const SUFFIXES: [&str; 4] = ["K", "M", "B", "T"];
    let mut unit = 0;
    while value.abs() / 1e3f64.powi(unit as i32 + 1) >= 999.5 && unit < SUFFIXES.len() - 1 {
        unit += 1;
    }
    let scaled = value.abs() / 1e3f64.powi(unit as i32 + 1);
    let digits = if scaled >= 100. {
        0
    } else if scaled >= 10. {
        1
    } else {
        2
    };
    let rounded =
        value.signum() * (value.abs() / 10f64.powi(3 * (unit as i32 + 1) - digits)).round() / 10f64.powi(digits);
    let fixed = format!("{rounded:.*}", digits as usize);
    // Only a zero fraction goes: "1.50K" keeps its zero, as T3 Code's does.
    let fixed = match fixed.split_once('.') {
        Some((whole, fraction)) if fraction.bytes().all(|digit| digit == b'0') => whole.to_owned(),
        _ => fixed,
    };
    format!("{fixed}{}", SUFFIXES[unit])
}

/// "12.5%". A share short of the whole never reads 100%, and a share above none never 0%.
pub fn percent(share: f64, digits: usize) -> String {
    let format = |percent: f64| format!("{percent:.digits$}%");
    let percent = share * 100.;
    let smallest = 10f64.powi(-(digits as i32));
    if percent > 0. && percent < smallest {
        return format!("<{}", format(smallest));
    }
    let largest = 100. - smallest;
    if percent < 100. && percent > largest {
        return format!(">{}", format(largest));
    }
    format(percent)
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// "Dec 31" for "2026-12-31".
pub fn day_short(day: &str) -> String {
    let mut parts = day.split('-').map(|part| part.parse::<usize>().ok());
    match (parts.next().flatten(), parts.next().flatten(), parts.next().flatten()) {
        (Some(_), Some(month @ 1..=12), Some(day)) => format!("{} {day}", MONTHS[month - 1]),
        _ => day.to_owned(),
    }
}

fn zoned(at: Ts, clock: &Clock) -> Option<Zoned> {
    Some(Timestamp::from_millisecond(at.0).ok()?.to_zoned(clock.zone().clone()))
}

fn hour(at: &Zoned, twelve_hour: bool) -> String {
    if twelve_hour {
        let hour = at.hour().rem_euclid(12);
        format!("{} {}", if hour == 0 { 12 } else { hour }, if at.hour() < 12 { "AM" } else { "PM" })
    } else {
        format!("{:02}:00", at.hour())
    }
}

/// "3 PM", or "15:00". The hour that a change of clocks repeats names its zone too.
pub fn hour_short(start: &str, clock: &Clock) -> String {
    let Some(at) = Ts::parse(start).and_then(|at| zoned(at, clock).map(|zoned| (at, zoned))) else {
        return start.to_owned();
    };
    let (instant, at) = at;
    let wall = |zoned: &Zoned| (zoned.date(), zoned.hour());
    let repeated = [-HOUR, HOUR]
        .into_iter()
        .filter_map(|offset| zoned(Ts(instant.0 + offset), clock))
        .any(|other| wall(&other) == wall(&at));
    let text = hour(&at, clock.is_twelve_hour());
    if !repeated {
        return text;
    }
    let zone = clock.zone().to_offset_info(at.timestamp()).abbreviation().to_owned();
    format!("{text} {zone}")
}

/// "Dec 31, 3 PM".
pub fn date_time_short(instant: &str, clock: &Clock) -> String {
    let Some(at) = Ts::parse(instant).and_then(|at| zoned(at, clock)) else { return instant.to_owned() };
    format!("{} {}, {}", MONTHS[at.month() as usize - 1], at.day(), hour(&at, clock.is_twelve_hour()))
}

/// "3 PM today", "11 PM yesterday", or with the date before that.
pub fn relative_hour_short(start: &str, relative_to: &str, clock: &Clock) -> String {
    let (Some(at), Some(reference)) =
        (Ts::parse(start).and_then(|at| zoned(at, clock)), Ts::parse(relative_to).and_then(|at| zoned(at, clock)))
    else {
        return date_time_short(start, clock);
    };
    let days = at.date().until(reference.date()).map_or(-1, |span| span.get_days());
    match days {
        0 => format!("{} today", hour_short(start, clock)),
        1 => format!("{} yesterday", hour_short(start, clock)),
        _ => date_time_short(start, clock),
    }
}

/// "5d 19h", "3h 28m", "12m". Time under a minute still counts as one.
pub fn duration(ms: i64) -> String {
    let left = ms.max(0);
    let (days, hours, minutes) = (left / DAY, left % DAY / HOUR, left % HOUR / MINUTE);
    if days > 0 {
        format!("{days}d {hours}h")
    } else if hours > 0 {
        format!("{hours}h {minutes}m")
    } else {
        format!("{}m", if left > 0 { minutes.max(1) } else { 0 })
    }
}

/// How the time to a reset reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resets {
    /// "resets in 2h 5m".
    Full,
    /// "↻ 2h 5m".
    Refill,
}

pub fn resets_in(resets_at: Option<Ts>, now: Ts, style: Resets) -> Option<String> {
    let at = resets_at?;
    if at.0 <= now.0 {
        return Some("resets now".into());
    }
    if at.0 - now.0 < MINUTE {
        return Some("Resets momentarily".into());
    }
    let left = duration(at.0 - now.0);
    Some(match style {
        Resets::Full => format!("resets in {left}"),
        Resets::Refill => format!("↻ {left}"),
    })
}

/// "$12.34", "$12.34 (partial)" or "Unavailable".
pub fn cache_savings(quality: &CostQuality) -> String {
    match quality.cache_savings_status {
        SavingsStatus::Unavailable => "Unavailable".into(),
        SavingsStatus::Partial => format!("{} (partial)", usd(quality.cache_savings)),
        SavingsStatus::Complete => usd(quality.cache_savings),
    }
}

#[cfg(test)]
mod tests {
    use jiff::tz::TimeZone;

    use super::*;

    #[test]
    fn numbers_read_as_in_t3_code() {
        assert_eq!(usd(1234.565), "$1,234.57");
        assert_eq!(usd(0.), "$0.00");
        assert_eq!(usd(-3.5), "-$3.50");
        assert_eq!(count(1_234_567.4), "1,234,567");
        assert_eq!(tokens(999.), "999");
        assert_eq!(tokens(1_500.), "1.50K");
        assert_eq!(tokens(2_000.), "2K");
        assert_eq!(tokens(12_345.), "12.3K");
        assert_eq!(tokens(999_999.), "1M");
        assert_eq!(tokens(420_000_000_000.), "420B");
        assert_eq!(percent(0.125, 1), "12.5%");
        assert_eq!(percent(0.0000001, 1), "<0.1%");
        assert_eq!(percent(0.99999, 1), ">99.9%");
        assert_eq!(percent(1., 0), "100%");
    }

    #[test]
    fn times_read_as_in_t3_code() {
        let clock = Clock::new(TimeZone::get("America/New_York").unwrap(), true);
        assert_eq!(day_short("2026-12-31"), "Dec 31");
        assert_eq!(hour_short("2026-12-31T20:00:00.000Z", &clock), "3 PM");
        assert_eq!(hour_short("2026-11-01T05:30:00.000Z", &clock), "1 AM EDT");
        assert_eq!(date_time_short("2026-12-31T20:00:00.000Z", &clock), "Dec 31, 3 PM");
        let now = "2027-01-01T03:30:00.000Z";
        assert_eq!(relative_hour_short("2026-12-31T04:00:00.000Z", now, &clock), "11 PM yesterday");
        let clock = Clock::new(TimeZone::UTC, false);
        assert_eq!(hour_short("2026-12-31T20:00:00.000Z", &clock), "20:00");
        assert_eq!(duration(5 * DAY + 19 * HOUR + 7 * MINUTE), "5d 19h");
        assert_eq!(duration(3 * HOUR + 28 * MINUTE), "3h 28m");
        assert_eq!(duration(10_000), "1m");
        let now = Ts(0);
        assert_eq!(resets_in(Some(Ts(3 * HOUR + 28 * MINUTE + 5)), now, Resets::Refill).as_deref(), Some("↻ 3h 28m"));
        assert_eq!(resets_in(Some(Ts(30_000)), now, Resets::Full).as_deref(), Some("Resets momentarily"));
        assert_eq!(resets_in(None, now, Resets::Full), None);
    }
}
