//! How much of their subscriptions' limits the agents have left, as T3 Code's usage page shows it.
//! The server says so in its configuration, one report per provider.

use std::sync::Arc;

use serde::Deserialize;

use super::Provider;
use crate::model::{lenient, nullable};
use crate::time::Ts;

const MINUTE: i64 = 60_000;
/// Where ChatGPT shows the usage that T3 Code cannot.
pub const CHATGPT_USAGE_URL: &str = "https://chatgpt.com/#settings/Usage";

/// The providers' reports, as the server's configuration has them.
#[derive(Clone, Debug, Default)]
pub struct Limits {
    providers: Vec<Reporter>,
}

impl Limits {
    pub fn parse(raw: &str) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        struct Configuration {
            #[serde(default, deserialize_with = "super::known")]
            providers: Vec<Reporter>,
        }
        let Configuration { providers } = serde_json::from_str(raw)?;
        Ok(Self { providers })
    }

    /// The providers that can report limits now.
    fn reporting(&self) -> impl Iterator<Item = (&Reporter, &Report)> {
        self.providers.iter().filter_map(|provider| {
            let report = provider.usage_limits.as_ref()?;
            let available =
                provider.enabled && provider.installed && provider.availability.as_deref() != Some("unavailable");
            available.then_some((provider, report))
        })
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reporter {
    instance_id: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    driver: Arc<str>,
    #[serde(default)]
    display_name: Option<Arc<str>>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "yes")]
    installed: bool,
    #[serde(default)]
    availability: Option<Box<str>>,
    #[serde(default, deserialize_with = "nullable")]
    auth: Auth,
    #[serde(default)]
    accent_color: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    usage_limits: Option<Report>,
}

fn yes() -> bool {
    true
}

impl Reporter {
    fn name(&self) -> &str {
        self.display_name.as_deref().map(str::trim).filter(|name| !name.is_empty()).unwrap_or(&self.instance_id)
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Auth {
    status: Option<Box<str>>,
    email: Option<Arc<str>>,
    /// The plan, as "Max" or "ChatGPT Plus Subscription".
    label: Option<Arc<str>>,
    workspace_id: Option<Arc<str>>,
}

/// One provider's report.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    #[serde(default, deserialize_with = "timestamp")]
    checked_at: Option<Ts>,
    #[serde(default, deserialize_with = "super::known")]
    windows: Vec<Window>,
    #[serde(default, deserialize_with = "nullable")]
    zero_spend_cap: bool,
    #[serde(default)]
    credential_fingerprint: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    reset_credits: Option<Credits>,
    #[serde(default, deserialize_with = "lenient")]
    external_usage: Option<ExternalUsage>,
    #[serde(default, deserialize_with = "nullable")]
    needs_usage_access: bool,
    #[serde(default, deserialize_with = "lenient")]
    unavailable: Option<Unavailable>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Credits {
    #[serde(default)]
    available_count: u64,
}

#[derive(Clone, Debug, Deserialize)]
struct ExternalUsage {
    label: Arc<str>,
    url: Arc<str>,
}

#[derive(Clone, Debug, Deserialize)]
struct Unavailable {
    reason: Box<str>,
    #[serde(default)]
    message: Option<Arc<str>>,
}

fn timestamp<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Ts>, D::Error> {
    let text = Option::<Box<str>>::deserialize(deserializer)?;
    Ok(text.and_then(|text| Ts::parse(&text)))
}

impl Report {
    /// Why it has no bars, if it has none.
    pub fn notice(&self) -> Option<String> {
        if self.needs_usage_access {
            return Some("Allow usage access to show this agent's limits.".into());
        }
        match self.unavailable.as_ref().map(|unavailable| (&*unavailable.reason, &unavailable.message)) {
            Some(("unsupported", message)) => {
                return Some(message.as_deref().unwrap_or("This account has no subscription limits.").into());
            }
            Some(("probeFailed", message)) => {
                return Some(message.as_deref().unwrap_or("Could not read limits.").into());
            }
            _ => {}
        }
        self.windows.is_empty().then(|| "No limits reported.".into())
    }

    fn checked_at(&self) -> i64 {
        self.checked_at.map_or(i64::MIN, |at| at.0)
    }
}

/// How much of an allowance is used, and when it fills up again.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Window {
    pub id: Arc<str>,
    pub kind: Kind,
    pub label: Arc<str>,
    pub used_percent: f64,
    #[serde(default, deserialize_with = "timestamp")]
    pub resets_at: Option<Ts>,
    #[serde(default)]
    pub window_duration_mins: Option<u64>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Session,
    Weekly,
    Monthly,
    Other,
}

impl Window {
    pub fn remaining_percent(&self) -> i64 {
        (100. - self.used_percent.clamp(0., 100.)).round() as i64
    }

    /// How much of the window has passed, from 0 to 1.
    pub fn elapsed_share(&self, now: Ts) -> Option<f64> {
        let resets_at = self.resets_at?;
        let length = self.window_duration_mins? as f64 * MINUTE as f64;
        if length <= 0. {
            return None;
        }
        Some(((length - (resets_at.0 - now.0) as f64) / length).clamp(0., 1.))
    }
}

/// Spending faster or slower than the window passes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pace {
    Ahead,
    On,
    Under,
}

impl Pace {
    fn of(used_percent: f64, elapsed: f64) -> Self {
        let gap = used_percent - elapsed * 100.;
        if gap > 5. {
            Self::Ahead
        } else if gap < -5. {
            Self::Under
        } else {
            Self::On
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ahead => "Ahead of pace: spending faster than the window elapses",
            Self::On => "On pace with the window",
            Self::Under => "Under pace: headroom left for the rest of the window",
        }
    }
}

/// One signed-in account.
#[derive(Clone, Debug)]
pub struct Account {
    pub key: String,
    pub driver: Arc<str>,
    pub display_name: Option<Arc<str>>,
    pub email: Option<Arc<str>>,
    pub plan: Option<Arc<str>>,
    pub accent_color: Option<Arc<str>>,
    report: Report,
}

impl Account {
    pub fn name(&self) -> &str {
        self.display_name.as_deref().or(self.email.as_deref()).unwrap_or(&self.driver)
    }

    /// A $0 monthly spending cap, which has no percentage.
    pub fn has_zero_spend_cap(&self) -> bool {
        self.report.zero_spend_cap
    }

    pub fn reset_credits(&self) -> u64 {
        self.report.reset_credits.as_ref().map_or(0, |credits| credits.available_count)
    }

    /// How much of a kind of allowance its plan has, against the smallest plan.
    fn capacity(&self, kind: Kind) -> Option<f64> {
        let plan = self.plan.as_deref()?;
        match (&*self.driver, kind) {
            ("codex", Kind::Session | Kind::Weekly) => match plan {
                "ChatGPT Plus Subscription" => Some(1.),
                "ChatGPT Pro 100 Subscription" => Some(5.),
                "ChatGPT Pro 200 Subscription" => Some(20.),
                _ => None,
            },
            // Claude's published multipliers describe the session allowance only.
            ("claudeAgent", Kind::Session) => match plan {
                "Pro" => Some(1.),
                "Max" => Some(5.),
                "Ultra" => Some(20.),
                _ => None,
            },
            _ => None,
        }
    }
}

/// An account's share of a pooled allowance.
#[derive(Clone, Debug)]
pub struct Member {
    pub account: usize,
    pub window: Window,
    /// How much a reset gives back.
    pub refill_percent: f64,
}

/// A reset of one member, and how much of the pool it gives back.
#[derive(Clone, Debug)]
pub struct Reset {
    pub member: usize,
    pub at: Ts,
    pub restores_percent: i64,
}

/// One allowance, such as the weekly one, of every account of a provider.
#[derive(Clone, Debug)]
pub struct PoolWindow {
    pub id: Arc<str>,
    pub kind: Kind,
    pub label: Arc<str>,
    /// What T3 Code calls it, when the provider's own name does not say.
    pub title: Option<&'static str>,
    pub description: Option<&'static str>,
    pub members: Vec<Member>,
    /// For each account, in order, its member, if it has this allowance.
    pub columns: Vec<Option<usize>>,
    pub remaining_percent: i64,
    pub used_percent: i64,
    pub pace: Option<Pace>,
    /// Where even spending would be.
    pub pace_remaining_percent: Option<i64>,
    pub resets: Vec<Reset>,
}

impl PoolWindow {
    /// The next reset that gives anything back.
    pub fn next_refill(&self, now: Ts) -> Option<&Reset> {
        self.resets.iter().find(|reset| reset.at.0 > now.0 && reset.restores_percent > 0)
    }
}

/// Every account of one provider.
#[derive(Clone, Debug)]
pub struct Pool {
    pub driver: Arc<str>,
    pub accounts: Vec<Account>,
    pub windows: Vec<PoolWindow>,
}

impl Pool {
    pub fn label(&self) -> &str {
        driver_label(&self.driver)
    }

    pub fn provider(&self) -> Option<Provider> {
        Provider::of_driver(&self.driver)
    }
}

/// Where a provider shows the usage that T3 Code cannot.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub label: Arc<str>,
    pub url: Arc<str>,
    pub driver: Arc<str>,
    pub message: Option<Arc<str>>,
    /// "Codex on Workshop".
    pub accounts: Vec<String>,
}

impl Link {
    pub fn message(&self) -> Option<&str> {
        if &*self.url == CHATGPT_USAGE_URL {
            return Some(
                "T3 Code cannot show limits for ChatGPT connections. View your usage in ChatGPT, or use a Codex CLI \
                 subscription login to see limits here.",
            );
        }
        self.message.as_deref()
    }
}

/// Everything the limits page shows.
#[derive(Clone, Debug, Default)]
pub struct Page {
    pub pools: Vec<Pool>,
    pub links: Vec<Link>,
    pub notices: Vec<String>,
}

impl Page {
    /// `environment` names this computer where the page says whose account is whose.
    pub fn new(limits: &Limits, environment: &str, hidden: &[Provider], now: Ts) -> Self {
        let shown = |driver: &str| Provider::of_driver(driver).is_none_or(|provider| !hidden.contains(&provider));
        let mut accounts: Vec<Account> = Vec::new();
        for (provider, report) in limits.reporting() {
            if report.notice().is_some() || !shown(&provider.driver) {
                continue;
            }
            let key = account_key(
                &provider.driver,
                provider.auth.email.as_deref(),
                report,
                provider.auth.workspace_id.as_deref(),
            )
            .unwrap_or_else(|| format!("instance:{}", provider.instance_id));
            let account = Account {
                key,
                driver: provider.driver.clone(),
                display_name: provider.display_name.clone().filter(|name| !name.trim().is_empty()),
                email: provider.auth.email.clone(),
                plan: provider.auth.label.clone(),
                accent_color: provider.accent_color.clone(),
                report: report.clone(),
            };
            match accounts.iter_mut().find(|known| known.key == account.key) {
                // The same account signed in twice: the fresher report wins.
                Some(known) => {
                    if account.report.checked_at() > known.report.checked_at() {
                        known.report = account.report;
                    }
                    known.plan = known.plan.take().or(account.plan);
                    known.accent_color = known.accent_color.take().or(account.accent_color);
                }
                None => accounts.push(account),
            }
        }
        let mut drivers: Vec<Arc<str>> = Vec::new();
        for account in &accounts {
            if !drivers.contains(&account.driver) {
                drivers.push(account.driver.clone());
            }
        }
        let pools = drivers
            .into_iter()
            .map(|driver| {
                let members: Vec<Account> =
                    accounts.iter().filter(|account| account.driver == driver).cloned().collect();
                pool(driver, members, now)
            })
            .collect();

        let mut links: Vec<Link> = Vec::new();
        let mut notices: Vec<String> = Vec::new();
        for (provider, report) in limits.reporting() {
            if !shown(&provider.driver) {
                continue;
            }
            let unauthenticated = provider.auth.status.as_deref() == Some("unauthenticated");
            if let Some(external) = report.external_usage.as_ref().filter(|_| !unauthenticated) {
                let account = format!("{} on {environment}", provider.name());
                match links.iter_mut().find(|link| link.driver == provider.driver && link.url == external.url) {
                    Some(link) => {
                        if !link.accounts.contains(&account) {
                            link.accounts.push(account);
                        }
                    }
                    None => links.push(Link {
                        label: external.label.clone(),
                        url: external.url.clone(),
                        driver: provider.driver.clone(),
                        message: report.unavailable.as_ref().and_then(|unavailable| unavailable.message.clone()),
                        accounts: vec![account],
                    }),
                }
            }
            // A bare "unsupported" means the account has no limits, and a link shows its message.
            if let Some(unavailable) = &report.unavailable
                && &*unavailable.reason == "unsupported"
                && (unavailable.message.is_none() || (report.external_usage.is_some() && !unauthenticated))
            {
                continue;
            }
            if let Some(notice) = report.notice() {
                let name = provider.display_name.as_deref().map(str::trim).filter(|name| !name.is_empty());
                let notice = format!("{}: {notice}", name.unwrap_or(&provider.driver));
                if !notices.contains(&notice) {
                    notices.push(notice);
                }
            }
        }
        Self { pools, links, notices }
    }

    pub fn is_empty(&self) -> bool {
        self.pools.is_empty() && self.links.is_empty() && self.notices.is_empty()
    }
}

fn account_key(driver: &str, email: Option<&str>, report: &Report, workspace: Option<&str>) -> Option<String> {
    let email = email.map(|email| email.trim().to_lowercase()).filter(|email| !email.is_empty());
    let key = match (email, &report.credential_fingerprint) {
        (Some(email), _) => format!("{driver}:{email}"),
        (None, Some(fingerprint)) => format!("{driver}:credential:{fingerprint}"),
        (None, None) => return None,
    };
    Some(match workspace {
        Some(workspace) => format!("{key}:{workspace}"),
        None => key,
    })
}

/// T3 Code's names of its drivers.
pub fn driver_label(driver: &str) -> &str {
    match driver {
        "claudeAgent" => "Claude",
        "codex" => "Codex",
        "opencode" => "OpenCode",
        "cursor" => "Grok Build",
        "grok" => "Grok Build (legacy ACP)",
        "githubCopilot" => "GitHub Copilot",
        "muse" => "Muse Code",
        "antigravity" => "Antigravity",
        "pi" => "Pi",
        other => other,
    }
}

/// Codex's primary and secondary windows are slots of one plan; its own credit cap is apart.
fn pool_key(driver: &str, window: &Window) -> String {
    if driver == "codex" && &*window.id != "individual" {
        format!("{:?}", window.kind)
    } else {
        format!("{:?}:{}", window.kind, window.id)
    }
}

/// An account's window, as the pool counts it. A spent weekly allowance blocks the session one.
fn member(account: &Account, index: usize, reported: &Window, now: Ts) -> Member {
    let spent_weekly = (reported.kind == Kind::Session)
        .then(|| {
            account.report.windows.iter().find(|window| {
                window.used_percent >= 100.
                    && match &*account.driver {
                        "claudeAgent" => &*window.id == "seven_day",
                        "codex" => window.kind == Kind::Weekly,
                        _ => false,
                    }
            })
        })
        .flatten();
    let Some(weekly) = spent_weekly else {
        return Member { account: index, window: reported.clone(), refill_percent: reported.used_percent };
    };
    let cutoff = now.0.max(account.report.checked_at());
    let (mut resets_at, mut refill_percent) = (None, 0.);
    if let (Some(weekly_reset), Some(session_reset)) = (weekly.resets_at, reported.resets_at)
        && weekly_reset.0 > cutoff
        && session_reset.0 > cutoff
    {
        if session_reset.0 <= weekly_reset.0 {
            (resets_at, refill_percent) = (Some(weekly_reset), 100.);
        } else if reported.used_percent >= 100. {
            (resets_at, refill_percent) = (Some(session_reset), 100.);
        } else {
            (resets_at, refill_percent) = (Some(weekly_reset), 100. - reported.used_percent.clamp(0., 100.));
        }
    }
    Member {
        account: index,
        // Being blocked is no spending, so it has no pace.
        window: Window { used_percent: 100., resets_at, window_duration_mins: None, ..reported.clone() },
        refill_percent,
    }
}

fn pool(driver: Arc<str>, accounts: Vec<Account>, now: Ts) -> Pool {
    // Accounts that fill up first come first.
    let first = accounts.iter().flat_map(|account| &account.report.windows).min_by_key(|window| window.kind).cloned();
    let order = |account: &Account| {
        first
            .as_ref()
            .and_then(|first| {
                let window = account
                    .report
                    .windows
                    .iter()
                    .find(|window| pool_key(&driver, window) == pool_key(&driver, first))?;
                member(account, 0, window, now).window.resets_at
            })
            .map_or(i64::MAX, |at| at.0)
    };
    let mut accounts = accounts;
    accounts.sort_by(|a, b| {
        order(a)
            .cmp(&order(b))
            .then_with(|| a.name().to_lowercase().cmp(&b.name().to_lowercase()))
            .then(a.key.cmp(&b.key))
    });

    let mut groups: Vec<(String, Vec<Member>)> = Vec::new();
    for (index, account) in accounts.iter().enumerate() {
        for reported in &account.report.windows {
            let member = member(account, index, reported, now);
            let pooled = pool_key(&driver, &member.window);
            let taken =
                groups.iter().any(|(key, members)| *key == pooled && members.iter().any(|m| m.account == index));
            let key = if taken { format!("{:?}:{}", member.window.kind, member.window.id) } else { pooled };
            match groups.iter_mut().find(|(known, _)| *known == key) {
                Some((_, members)) => members.push(member),
                None => groups.push((key, vec![member])),
            }
        }
    }

    let mut windows: Vec<PoolWindow> = groups
        .into_iter()
        .map(|(key, members)| {
            let first = &members[0].window;
            let id: Arc<str> = if &*driver == "codex" { key.into() } else { first.id.clone() };
            // One unknown plan makes the pool incomparable by plan, and then every account counts once.
            let capacities: Option<Vec<f64>> =
                members.iter().map(|member| accounts[member.account].capacity(first.kind)).collect();
            let weights = capacities.unwrap_or_else(|| vec![1.; members.len()]);
            let total: f64 = weights.iter().sum();
            let mut spent: Vec<f64> =
                members.iter().zip(&weights).map(|(m, weight)| m.window.used_percent * weight).collect();
            spent.sort_by(f64::total_cmp);
            let used = spent.iter().sum::<f64>() / total;
            let timed: Vec<(f64, f64, f64)> = members
                .iter()
                .zip(&weights)
                .filter_map(|(m, &weight)| Some((m.window.used_percent, m.window.elapsed_share(now)?, weight)))
                .collect();
            let timed_weight: f64 = timed.iter().map(|t| t.2).sum();
            let (pace, pace_remaining_percent) = if timed.is_empty() {
                (None, None)
            } else {
                let timed_used = timed.iter().map(|t| t.0 * t.2).sum::<f64>() / timed_weight;
                let elapsed = timed.iter().map(|t| t.1 * t.2).sum::<f64>() / timed_weight;
                (Some(Pace::of(timed_used, elapsed)), Some(((1. - elapsed) * 100.).round() as i64))
            };
            let mut resets: Vec<Reset> = members
                .iter()
                .enumerate()
                .filter_map(|(index, m)| {
                    Some(Reset {
                        member: index,
                        at: m.window.resets_at?,
                        restores_percent: (m.refill_percent * weights[index] / total).round() as i64,
                    })
                })
                .collect();
            resets.sort_by_key(|reset| reset.at.0);
            let columns =
                (0..accounts.len()).map(|account| members.iter().position(|m| m.account == account)).collect();
            let clamped = used.clamp(0., 100.);
            let (title, description) = cursor_details(&driver, &first.id);
            PoolWindow {
                id,
                kind: first.kind,
                label: first.label.clone(),
                title,
                description,
                columns,
                used_percent: clamped.round() as i64,
                remaining_percent: (100. - clamped).round() as i64,
                pace,
                pace_remaining_percent,
                resets,
                members,
            }
        })
        .collect();
    windows.sort_by_key(|window| window.kind);
    if &*driver == "cursor" {
        let has = |id: &str| windows.iter().any(|window| &*window.id == id);
        if has("autoPercentUsed") && has("apiPercentUsed") {
            windows.retain(|window| &*window.id != "totalPercentUsed");
        }
        let rank =
            |id: &str| CURSOR_WINDOWS.iter().position(|(known, ..)| *known == id).unwrap_or(CURSOR_WINDOWS.len());
        windows.sort_by_key(|window| rank(&window.id));
        if windows.len() == 1 && &*windows[0].id == "totalPercentUsed" {
            windows[0].title = None;
            windows[0].description = None;
        }
    }
    Pool { driver, accounts, windows }
}

const CURSOR_WINDOWS: [(&str, &str, &str); 3] = [
    ("totalPercentUsed", "Overall", "All usage on your plan this billing cycle."),
    ("autoPercentUsed", "Cursor Models", "Grok, Composer, and Auto use this allowance."),
    ("apiPercentUsed", "Other Models", "Usage allowance for third-party models such as Claude, GPT, and Gemini."),
];

fn cursor_details(driver: &str, id: &str) -> (Option<&'static str>, Option<&'static str>) {
    if driver != "cursor" {
        return (None, None);
    }
    CURSOR_WINDOWS
        .iter()
        .find(|(known, ..)| *known == id)
        .map_or((None, None), |(_, title, description)| (Some(*title), Some(*description)))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2027-01-01T12:00:00.000Z";

    fn limits() -> Limits {
        Limits::parse(
            r##"{"providers":[
                {"instanceId":"claudeAgent","driver":"claudeAgent","enabled":true,"installed":true,"auth":{"status":"authenticated","email":"pat@example.com","label":"Max"},
                 "usageLimits":{"checkedAt":"2027-01-01T11:59:00.000Z","windows":[
                    {"id":"seven_day","kind":"weekly","label":"Weekly","usedPercent":40,"resetsAt":"2027-01-07T07:00:00.000Z","windowDurationMins":10080},
                    {"id":"five_hour","kind":"session","label":"Session","usedPercent":57,"resetsAt":"2027-01-01T15:28:00.000Z","windowDurationMins":300},
                    {"id":"new","kind":"yearly","label":"Unknown","usedPercent":1}
                 ]}},
                {"instanceId":"opencode","driver":"opencode","displayName":"OpenCode","auth":{"status":"authenticated"},
                 "usageLimits":{"checkedAt":"2027-01-01T11:59:00.000Z","windows":[],"externalUsage":{"label":"OpenCode Zen","url":"https://opencode.ai/zen"},"unavailable":{"reason":"unsupported"}}},
                {"instanceId":"codex","driver":"codex","displayName":"Codex","auth":{"status":"unauthenticated"},
                 "usageLimits":{"checkedAt":"2027-01-01T11:59:00.000Z","windows":[],"unavailable":{"reason":"probeFailed","message":"Codex CLI is not signed in."}}},
                {"instanceId":"off","driver":"claudeAgent","enabled":false,"usageLimits":{"checkedAt":"2027-01-01T11:59:00.000Z","windows":[]}}
            ]}"##,
        )
        .unwrap()
    }

    #[test]
    fn the_page_shows_bars_links_and_notices() {
        let now = Ts::parse(NOW).unwrap();
        let page = Page::new(&limits(), "Workshop", &[], now);
        assert_eq!(page.pools.len(), 1);
        let pool = &page.pools[0];
        assert_eq!(pool.label(), "Claude");
        assert_eq!(pool.windows.iter().map(|window| &*window.label).collect::<Vec<_>>(), ["Session", "Weekly"]);
        let session = &pool.windows[0];
        assert_eq!(session.remaining_percent, 43);
        // 3h 28m of 5h are left: spending 57% in 30.7% of the window is ahead of pace.
        assert_eq!(session.pace, Some(Pace::Ahead));
        assert_eq!(session.pace_remaining_percent, Some(69));
        assert_eq!(session.columns, [Some(0)]);
        assert_eq!(pool.windows[1].remaining_percent, 60);
        assert_eq!(pool.windows[1].pace, Some(Pace::Ahead));
        assert_eq!(page.links.len(), 1);
        assert_eq!(page.links[0].accounts, ["OpenCode on Workshop"]);
        assert_eq!(page.notices, ["Codex: Codex CLI is not signed in."]);
        assert!(
            Page::new(&limits(), "Workshop", &[Provider::Claude, Provider::Codex, Provider::Opencode], now).is_empty()
        );
    }

    #[test]
    fn a_spent_week_blocks_the_session() {
        let now = Ts::parse(NOW).unwrap();
        let raw = r#"{"providers":[{"instanceId":"codex","driver":"codex","auth":{"email":"a@example.com","label":"ChatGPT Plus Subscription"},
            "usageLimits":{"checkedAt":"2027-01-01T11:59:00.000Z","windows":[
                {"id":"primary","kind":"session","label":"Session","usedPercent":20,"resetsAt":"2027-01-01T14:00:00.000Z","windowDurationMins":300},
                {"id":"secondary","kind":"weekly","label":"Weekly","usedPercent":100,"resetsAt":"2027-01-03T12:00:00.000Z","windowDurationMins":10080}
            ]}}]}"#;
        let page = Page::new(&Limits::parse(raw).unwrap(), "Workshop", &[], now);
        let session = &page.pools[0].windows[0];
        assert_eq!(session.remaining_percent, 0);
        assert_eq!(session.pace, None);
        let reset = session.next_refill(now).unwrap();
        assert_eq!((reset.at, reset.restores_percent), (Ts::parse("2027-01-03T12:00:00.000Z").unwrap(), 100));
    }
}
