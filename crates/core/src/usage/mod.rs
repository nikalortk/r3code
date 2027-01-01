//! What the agents cost, how many tokens they used, and how much of their subscriptions' limits is
//! left, as T3 Code's usage page shows it.

pub mod chart;
pub mod format;
pub mod limits;
mod merge;

use std::sync::Arc;

use jiff::{Timestamp, tz::TimeZone};
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;

pub use self::merge::{
    CategoryCost, CostQuality, ModelTotals, PeriodTotals, ProviderTotals, SavingsStatus, SpeedCost, Usage,
};
use crate::time::Ts;

/// The summaries this client can add up. T3 Code's `USAGE_CONTRACT_VERSION` and
/// `USAGE_MERGE_COMPATIBLE_SINCE`.
const CONTRACT: (f64, f64) = (4., 6.);
const HOUR_MS: i64 = 60 * 60 * 1000;
const DAY_MS: i64 = 24 * HOUR_MS;

/// Whose agents used the tokens. T3 Code lists them in this order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Provider {
    Codex,
    Claude,
    Grok,
    Cursor,
    Opencode,
    Antigravity,
    Pi,
    GithubCopilot,
    Muse,
}

impl Provider {
    pub const ALL: [Self; 9] = [
        Self::Codex,
        Self::Claude,
        Self::Grok,
        Self::Cursor,
        Self::Opencode,
        Self::Antigravity,
        Self::Pi,
        Self::GithubCopilot,
        Self::Muse,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Codex => "Codex",
            Self::Claude => "Claude Code",
            Self::Grok => "Grok Build (legacy ACP)",
            Self::Cursor => "Grok Build",
            Self::Opencode => "OpenCode",
            Self::Antigravity => "Antigravity",
            Self::Pi => "Pi",
            Self::GithubCopilot => "GitHub Copilot",
            Self::Muse => "Muse Code",
        }
    }

    /// The driver of T3 Code's providers that this usage comes from.
    pub fn driver(self) -> &'static str {
        match self {
            Self::Codex => "codex",
            Self::Claude => "claudeAgent",
            Self::Grok => "grok",
            Self::Cursor => "cursor",
            Self::Opencode => "opencode",
            Self::Antigravity => "antigravity",
            Self::Pi => "pi",
            Self::GithubCopilot => "githubCopilot",
            Self::Muse => "muse",
        }
    }

    pub fn of_driver(driver: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|provider| provider.driver() == driver)
    }

    fn index(self) -> usize {
        self as usize
    }
}

/// What T3 Code has read of the agents' own records for a window of time.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    #[serde(default)]
    pub contract_version: f64,
    #[serde(default, deserialize_with = "known")]
    pub buckets: Vec<Bucket>,
    #[serde(default, deserialize_with = "known")]
    pub sources: Vec<Source>,
    /// Agents whose records T3 Code has not been allowed to read yet.
    #[serde(default, deserialize_with = "known")]
    pub access_requests: Vec<AccessRequest>,
}

impl Summary {
    pub fn parse(raw: &str) -> serde_json::Result<Self> {
        serde_json::from_str(raw)
    }

    /// Whether some records are still being read, and a later answer has more.
    pub fn is_refreshing(&self) -> bool {
        self.sources.iter().any(|source| source.refreshing)
    }

    /// Whether this client can add it up. Otherwise the server is older or newer.
    pub fn is_compatible(&self) -> bool {
        (CONTRACT.0..=CONTRACT.1).contains(&self.contract_version)
    }

    pub fn is_behind(&self) -> bool {
        self.contract_version < CONTRACT.0
    }

    /// Why some records are missing, as T3 Code's `usageSourceMessages` says it.
    pub fn messages(&self, hidden: &[Provider]) -> Vec<String> {
        let mut messages: Vec<String> = Vec::new();
        let mut malformed: Vec<(String, u64)> = Vec::new();
        for source in self.sources.iter().filter(|source| !hidden.contains(&source.fingerprint.provider)) {
            let status = &*source.status;
            let is_told = matches!(status, "partial" | "failed")
                || source.fingerprint.provider == Provider::Cursor
                || (status == "missing" && source.malformed_records > 0);
            if !is_told {
                continue;
            }
            let mut message = source.message.as_deref().unwrap_or_default().trim().to_owned();
            if source.malformed_records > 0 {
                let Fingerprint { host_id, resolved_home_path, volume_id, .. } = &source.fingerprint;
                let key = format!("{host_id} {:?} {resolved_home_path} {volume_id}", source.fingerprint.provider);
                match malformed.iter_mut().find(|(known, _)| *known == key) {
                    Some((_, count)) => *count = (*count).max(source.malformed_records),
                    None => malformed.push((key, source.malformed_records)),
                }
                // Servers add the warning to the message, after any failure to read.
                let warning = format!(
                    "{} malformed or inconsistent usage record(s) were skipped; usage may be incomplete.",
                    source.malformed_records
                );
                if let Some(rest) = message.strip_suffix(&warning) {
                    message = rest.trim().to_owned();
                }
            }
            if !message.is_empty() && !messages.contains(&message) {
                messages.push(message);
            }
        }
        match malformed.iter().map(|(_, count)| count).sum::<u64>() {
            0 => {}
            1 => messages.push("1 malformed or inconsistent usage record was skipped; usage may be incomplete.".into()),
            count => messages.push(format!(
                "{count} malformed or inconsistent usage records were skipped; usage may be incomplete."
            )),
        }
        messages
    }
}

/// Reads the items of a list that this client understands, and leaves out the others.
pub(crate) fn known<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<Vec<T>, D::Error> {
    let raw = Option::<Vec<Box<RawValue>>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(raw.iter().filter_map(|item| serde_json::from_str(item.get()).ok()).collect())
}

/// One model's use of one provider in a day, or in an hour.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Bucket {
    pub day: Arc<str>,
    #[serde(default)]
    pub hour_start: Option<Arc<str>>,
    pub provider: Provider,
    pub model: Arc<str>,
    #[serde(default)]
    pub source_path: Option<Arc<str>>,
    pub totals: Tokens,
    #[serde(default)]
    pub cost_usd: f64,
    #[serde(default)]
    pub cache_savings_usd: f64,
    /// Cached input with a known rate. Older servers leave it out.
    #[serde(default)]
    pub priced_cached_input_tokens: Option<u64>,
    #[serde(default)]
    pub category_cost_usd: Option<Categories>,
    #[serde(default)]
    pub fast_cost_usd: Option<f64>,
    #[serde(default)]
    pub ultrafast_cost_usd: Option<f64>,
    #[serde(default)]
    pub speed_premium_usd: Option<f64>,
    #[serde(default)]
    pub cost_source: Option<Box<str>>,
    #[serde(default)]
    pub records: u64,
    #[serde(default)]
    pub unpriced_records: u64,
    /// Older servers leave it out, and it is estimated from the unpriced records then.
    #[serde(default)]
    pub unpriced_tokens: Option<u64>,
}

impl Bucket {
    /// Reasoning is part of the output, and does not count twice.
    pub fn tokens(&self) -> f64 {
        let Tokens { uncached_input_tokens, cached_input_tokens, cache_creation_tokens, output_tokens, .. } =
            self.totals;
        (uncached_input_tokens + cached_input_tokens + cache_creation_tokens + output_tokens) as f64
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Tokens {
    pub uncached_input_tokens: u64,
    pub cached_input_tokens: u64,
    pub cache_creation_tokens: u64,
    pub output_tokens: u64,
    pub reasoning_tokens: u64,
}

impl Tokens {
    fn add(&mut self, other: &Self) {
        self.uncached_input_tokens += other.uncached_input_tokens;
        self.cached_input_tokens += other.cached_input_tokens;
        self.cache_creation_tokens += other.cache_creation_tokens;
        self.output_tokens += other.output_tokens;
        self.reasoning_tokens += other.reasoning_tokens;
    }

    /// Thinking and the rest of the output.
    pub fn split_output(&self) -> (u64, u64) {
        let thinking = self.output_tokens.min(self.reasoning_tokens);
        (thinking, self.output_tokens - thinking)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Categories {
    pub input: f64,
    pub cache_read: f64,
    pub cache_write: f64,
    pub output: f64,
}

/// A folder of an agent's records.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub fingerprint: Fingerprint,
    #[serde(default)]
    pub status: Box<str>,
    #[serde(default)]
    pub malformed_records: u64,
    #[serde(default)]
    pub distinct_sessions: u64,
    #[serde(default)]
    pub message: Option<Arc<str>>,
    #[serde(default, deserialize_with = "crate::model::nullable")]
    pub refreshing: bool,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Fingerprint {
    #[serde(default)]
    pub host_id: Arc<str>,
    pub provider: Provider,
    #[serde(default)]
    pub resolved_home_path: Arc<str>,
    #[serde(default)]
    pub volume_id: Arc<str>,
    /// One folder that two servers of the same computer read in different ways.
    #[serde(default)]
    pub physical_source_id: Option<Arc<str>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccessRequest {
    pub provider: Provider,
}

/// What the page shows: money, tokens, or what is left of the limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Metric {
    Cost,
    Tokens,
    #[default]
    Limits,
}

impl Metric {
    pub const ALL: [Self; 3] = [Self::Cost, Self::Tokens, Self::Limits];

    pub fn label(self) -> &'static str {
        match self {
            Self::Cost => "Cost",
            Self::Tokens => "Tokens",
            Self::Limits => "Limits",
        }
    }
}

/// How far the page looks back.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
pub enum Period {
    #[serde(rename = "day")]
    Day,
    #[serde(rename = "week")]
    Week,
    #[default]
    #[serde(rename = "month")]
    Month,
    #[serde(rename = "quarter")]
    Quarter,
}

impl Period {
    pub const ALL: [Self; 4] = [Self::Day, Self::Week, Self::Month, Self::Quarter];

    pub fn label(self) -> &'static str {
        match self {
            Self::Day => "Past 24h",
            Self::Week => "7 days",
            Self::Month => "30 days",
            Self::Quarter => "90 days",
        }
    }

    pub fn days(self) -> i64 {
        match self {
            Self::Day => 1,
            Self::Week => 7,
            Self::Month => 30,
            Self::Quarter => 90,
        }
    }
}

/// The days, or the hours of the past day, that a summary covers. The server counts them in the
/// user's time zone.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub since_day: Arc<str>,
    pub until_day: Arc<str>,
    pub time_zone: Arc<str>,
    pub resolution: Resolution,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub since_time: Option<Arc<str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub until_time: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Resolution {
    Day,
    Hour,
}

impl Window {
    /// The period up to now. The past 24 hours have one column per hour, the others one per day.
    pub fn new(period: Period, now: Ts, zone: &TimeZone) -> Self {
        let name = zone.iana_name().unwrap_or("UTC");
        let zone = if zone.iana_name().is_some() { zone.clone() } else { TimeZone::UTC };
        let day = |at: i64| {
            Timestamp::from_millisecond(at).map_or_else(
                |_| "1970-01-01".into(),
                |at| {
                    let date = at.to_zoned(zone.clone()).date();
                    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day()).into()
                },
            )
        };
        if period == Period::Day {
            let until = now.0.div_euclid(60_000) * 60_000;
            let since = until - DAY_MS;
            return Self {
                since_day: day(since),
                until_day: day(until),
                time_zone: name.into(),
                resolution: Resolution::Hour,
                since_time: Some(iso(since).into()),
                until_time: Some(iso(until).into()),
            };
        }
        let until_day: Arc<str> = day(now.0);
        let since_day = shift_day(&until_day, 1 - period.days()).map_or_else(|| until_day.clone(), Arc::from);
        Self {
            since_day,
            until_day,
            time_zone: name.into(),
            resolution: Resolution::Day,
            since_time: None,
            until_time: None,
        }
    }

    /// Every day, or the start of every hour, that the window has a column for.
    pub fn periods(&self) -> Vec<Arc<str>> {
        match (&self.since_time, &self.until_time) {
            (Some(since), Some(until)) if self.resolution == Resolution::Hour => {
                let (Some(since), Some(until)) = (Ts::parse(since), Ts::parse(until)) else { return Vec::new() };
                (since.0..until.0).step_by(HOUR_MS as usize).map(|at| iso(at).into()).collect()
            }
            _ => {
                let mut days = Vec::new();
                let mut day = self.since_day.to_string();
                while *day <= *self.until_day && days.len() < 400 {
                    days.push(Arc::from(day.as_str()));
                    let Some(next) = shift_day(&day, 1) else { break };
                    day = next;
                }
                days
            }
        }
    }

    pub fn is_hourly(&self) -> bool {
        self.resolution == Resolution::Hour
    }
}

/// "2026-12-31" a number of days later.
fn shift_day(day: &str, days: i64) -> Option<String> {
    let date: jiff::civil::Date = day.parse().ok()?;
    let shifted = date.checked_add(jiff::Span::new().days(days)).ok()?;
    Some(format!("{:04}-{:02}-{:02}", shifted.year(), shifted.month(), shifted.day()))
}

/// As JavaScript's `toISOString`, which the server expects.
fn iso(at: i64) -> String {
    Timestamp::from_millisecond(at).map_or_else(
        |_| String::new(),
        |stamp| format!("{}.{:03}Z", stamp.strftime("%Y-%m-%dT%H:%M:%S"), at.rem_euclid(1000)),
    )
}

/// What the server's T3 Code needs to be told to find a summary.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Request<'a> {
    #[serde(flatten)]
    pub window: &'a Window,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provisional: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub await_refresh: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_stale_ms: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_end_today_in_the_users_zone() {
        let zone = TimeZone::get("America/New_York").unwrap();
        // 03:30 on January 1st in UTC is still December 31st in New York.
        let now = Ts::parse("2027-01-01T03:30:12.345Z").unwrap();
        let month = Window::new(Period::Month, now, &zone);
        assert_eq!((&*month.since_day, &*month.until_day), ("2026-12-02", "2026-12-31"));
        assert_eq!(month.periods().len(), 30);
        let week = Window::new(Period::Week, now, &zone);
        assert_eq!(week.periods().first().map(|day| &**day), Some("2026-12-25"));
        let day = Window::new(Period::Day, now, &zone);
        assert_eq!(day.since_time.as_deref(), Some("2026-12-31T03:30:00.000Z"));
        assert_eq!(day.until_time.as_deref(), Some("2027-01-01T03:30:00.000Z"));
        assert_eq!((&*day.since_day, &*day.until_day), ("2026-12-30", "2026-12-31"));
        assert_eq!(day.periods().len(), 24);
        let request = serde_json::to_value(Request {
            window: &month,
            provisional: Some(true),
            await_refresh: None,
            max_stale_ms: None,
        });
        assert_eq!(
            request.unwrap(),
            serde_json::json!({"sinceDay":"2026-12-02","untilDay":"2026-12-31","timeZone":"America/New_York","resolution":"day","provisional":true})
        );
    }

    #[test]
    fn unknown_providers_and_fields_are_left_out() {
        let summary = Summary::parse(
            r#"{"contractVersion":6,"buckets":[
                {"day":"2026-12-31","provider":"claude","model":"opus","totals":{"uncachedInputTokens":5,"cachedInputTokens":0,"cacheCreationTokens":0,"outputTokens":7,"reasoningTokens":2},"costUsd":1.5,"records":1,"unpricedRecords":0,"sessions":1,"new":true},
                {"day":"2026-12-31","provider":"future","model":"x","totals":{}}
            ],"sources":[{"fingerprint":{"hostId":"h","provider":"claude","resolvedHomePath":"/h","volumeId":"1"},"status":"ok","distinctSessions":1,"refreshing":true}]}"#,
        )
        .unwrap();
        assert_eq!(summary.buckets.len(), 1);
        assert_eq!(summary.buckets[0].tokens(), 12.);
        assert!(summary.is_refreshing() && summary.is_compatible());
        assert!(!Summary { contract_version: 3., ..Summary::default() }.is_compatible());
        assert!(summary.messages(&[]).is_empty());
        let partial = Summary::parse(
            r#"{"contractVersion":6,"sources":[{"fingerprint":{"hostId":"h","provider":"codex","resolvedHomePath":"/h","volumeId":"1"},"status":"partial","malformedRecords":2,
                "message":"Some files could not be read. 2 malformed or inconsistent usage record(s) were skipped; usage may be incomplete."}]}"#,
        )
        .unwrap();
        assert_eq!(
            partial.messages(&[]),
            [
                "Some files could not be read.",
                "2 malformed or inconsistent usage records were skipped; usage may be incomplete."
            ]
        );
        assert!(partial.messages(&[Provider::Codex]).is_empty());
    }
}
