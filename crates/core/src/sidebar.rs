//! Which threads the sidebar lists, in which section, in what order and with what status.

use std::{cmp::Reverse, sync::Arc};

use rustc_hash::FxHashMap;

use crate::{
    model::{Id, Project, ProjectIcon, PullRequest, PullRequestState, RunStatus, ThreadShell},
    shell::Shell,
    time::{Ts, relative},
};

/// Settled threads shown before "Show more", and how many each press adds.
pub const SETTLED_FIRST_PAGE: usize = 10;
pub const SETTLED_PAGE: usize = 25;

#[derive(Clone, Debug, Default)]
pub struct Sidebar {
    /// Pinned threads, then the active ones.
    pub cards: Vec<Arc<ThreadShell>>,
    pub working: Vec<Arc<ThreadShell>>,
    /// The next one to wake comes first.
    pub snoozed: Vec<Arc<ThreadShell>>,
    pub settled: Vec<Arc<ThreadShell>>,
}

impl Sidebar {
    pub fn new(shell: &Shell, now: Ts) -> Self {
        let mut sidebar = Self::default();
        let mut pinned = Vec::new();
        let mut active = Vec::new();
        for thread in &shell.threads {
            if !is_listed(thread) {
                continue;
            }
            let section = if is_snoozed(thread, now) {
                &mut sidebar.snoozed
            } else if thread.is_settled() {
                &mut sidebar.settled
            } else if thread.pinned_at.is_some() {
                &mut pinned
            } else if thread.group.is_none() && is_working(thread) {
                &mut sidebar.working
            } else {
                &mut active
            };
            section.push(thread.clone());
        }
        pinned.sort_by(|a, b| {
            let key = |thread: &ThreadShell| (thread.pin_order_key.is_none(), thread.pin_order_key.clone());
            key(a).cmp(&key(b)).then_with(|| b.created_at.cmp(&a.created_at))
        });
        active.sort_by_cached_key(|thread| active_key(thread));
        sidebar.working.sort_by_cached_key(|thread| {
            let asked = thread.latest_user_authored_message_at.or(thread.latest_run_requested_at);
            (Reverse(thread.created_at.max(asked.unwrap_or_default())), thread.id.clone())
        });
        sidebar.snoozed.sort_by_cached_key(|thread| (thread.snoozed_until, thread.id.clone()));
        sidebar.settled.sort_by_cached_key(|thread| {
            (Reverse(thread.settled_at.unwrap_or_else(|| latest_activity(thread))), thread.id.clone())
        });
        sidebar.cards = pinned;
        sidebar.cards.append(&mut active);
        sidebar
    }
}

pub(crate) fn is_listed(thread: &ThreadShell) -> bool {
    thread.archived_at.is_none() && thread.deleted_at.is_none() && thread.lineage.is_listed()
}

/// The thread that the user wrote in last. A new one starts in the same project.
pub fn written_last(shell: &Shell) -> Option<&Arc<ThreadShell>> {
    let has_project =
        |thread: &ThreadShell| thread.project_id.as_deref().is_some_and(|project| shell.project(project).is_some());
    let threads = shell.threads.iter().filter(|thread| is_listed(thread) && has_project(thread));
    threads.max_by_key(|thread| thread.latest_user_authored_message_at.unwrap_or(thread.created_at))
}

/// The thread in a project that the user wrote in last and is not done with.
pub fn last_open_in<'a>(shell: &'a Shell, project: &str) -> Option<&'a Arc<ThreadShell>> {
    let fits = |thread: &&Arc<ThreadShell>| {
        thread.project_id.as_deref() == Some(project) && is_listed(thread) && !thread.is_settled()
    };
    let threads = shell.threads.iter().filter(fits);
    threads.max_by_key(|thread| thread.latest_user_authored_message_at.unwrap_or(thread.created_at))
}

/// What to show instead of a thread that goes away: the one in the same project that the user wrote
/// in last, unless it is settled or snoozed.
pub fn fallback(shell: &Shell, gone: &str, now: Ts) -> Option<Id> {
    let project = shell.thread(gone)?.project_id.as_ref();
    let fits = |thread: &&Arc<ThreadShell>| {
        *thread.id != *gone
            && thread.project_id.as_ref() == project
            && is_listed(thread)
            && !thread.is_settled()
            && !is_snoozed(thread, now)
    };
    let used = |thread: &&Arc<ThreadShell>| {
        (thread.latest_user_authored_message_at.unwrap_or(thread.created_at), thread.id.clone())
    };
    shell.threads.iter().filter(fits).max_by_key(used).map(|thread| thread.id.clone())
}

/// Newest return first. Threads the user arranged by hand follow, in that arrangement, until
/// they return again.
fn active_key(thread: &ThreadShell) -> (Option<Arc<str>>, Reverse<Ts>, Id) {
    let returned = [thread.unsettled_at, thread.latest_run_requested_at, run_completed_at(thread)]
        .into_iter()
        .flatten()
        .fold(thread.created_at, Ts::max);
    let arranged = thread
        .active_order_key
        .clone()
        .filter(|_| thread.active_order_at.is_some_and(|arranged_at| arranged_at >= returned));
    (arranged, Reverse(returned), thread.id.clone())
}

pub fn latest_activity(thread: &ThreadShell) -> Ts {
    [thread.latest_user_message_at, thread.latest_run_requested_at, run_completed_at(thread)]
        .into_iter()
        .flatten()
        .fold(thread.created_at, Ts::max)
}

/// When the row's relative time starts.
pub fn shown_time(thread: &ThreadShell) -> Ts {
    if thread.is_settled() {
        thread.settled_at.unwrap_or_else(|| latest_activity(thread))
    } else {
        latest_activity(thread)
    }
}

/// Hidden until a time the user chose, unless the thread needs them earlier.
fn is_snoozed(thread: &ThreadShell, now: Ts) -> bool {
    thread.snoozed_until.is_some_and(|until| until > now) && !asked_since_snoozed(thread)
}

/// Finished runs don't end a snooze: a thread that waits for background work would keep coming back.
fn asked_since_snoozed(thread: &ThreadShell) -> bool {
    let is_new = |at: Option<Ts>| thread.snoozed_at.is_none_or(|snoozed_at| at.is_none_or(|at| at > snoozed_at));
    let asks = thread.pending_runtime_request.as_ref().is_some_and(|request| match &*request.kind {
        "user_input" => is_new(request.created_at),
        _ => true,
    });
    let failed = run_status(thread) == RunStatus::Failed && is_new(run_completed_at(thread));
    asks || failed || thread.pending_guest_message_count > 0
}

/// Whether the snooze is over, but the user has not looked since.
fn woke(thread: &ThreadShell, visits: &Visits, now: Ts) -> bool {
    thread.snoozed_at.is_some()
        && thread
            .snoozed_until
            .is_some_and(|until| until <= now && visits.last(thread).is_none_or(|visited| visited < until))
}

/// When the user last saw which thread in this window. The server hears of visits only from
/// clients that may change threads.
#[derive(Clone, Debug, Default)]
pub struct Visits(FxHashMap<Id, Ts>);

impl Visits {
    /// The user sees the thread as it is now.
    pub fn record(&mut self, thread: &ThreadShell, now: Ts) {
        let woke_at = thread.snoozed_until.filter(|until| *until <= now).unwrap_or_default();
        self.0.insert(thread.id.clone(), thread.updated_at.max(woke_at));
    }

    /// The last visit in any client.
    pub fn last(&self, thread: &ThreadShell) -> Option<Ts> {
        thread.last_visited_at.max(self.0.get(&thread.id).copied())
    }
}

/// Why a thread asks for no attention, or does so again.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rest {
    Snoozed(Ts),
    Settled(Option<Ts>),
    Woke,
}

impl Rest {
    pub fn of(thread: &ThreadShell, visits: &Visits, now: Ts) -> Option<Self> {
        if is_snoozed(thread, now) {
            thread.snoozed_until.map(Self::Snoozed)
        } else if thread.is_settled() {
            Some(Self::Settled(thread.settled_at))
        } else {
            woke(thread, visits, now).then_some(Self::Woke)
        }
    }

    pub fn label(self, now: Ts) -> String {
        match self {
            Self::Snoozed(until) if until >= FOREVER => "Snoozed".into(),
            Self::Snoozed(until) => format!("Snoozed, {} left", until_wake(until, now)),
            Self::Settled(Some(at)) => format!("Settled {}", relative(at, now)),
            Self::Settled(None) => "Settled".into(),
            Self::Woke => "Woke from snooze".into(),
        }
    }

    /// What the button next to the label would do.
    pub fn action(self) -> &'static str {
        match self {
            Self::Snoozed(_) => "Wake now",
            Self::Settled(_) => "Un-settle",
            Self::Woke => "Dismiss",
        }
    }
}

/// A snooze without an end lasts until 9999-12-31T23:59:59Z.
const FOREVER: Ts = Ts(253_402_300_799_000);

/// "5m", "3h" or "2d" until a snoozed thread wakes.
pub fn until_wake(until: Ts, now: Ts) -> String {
    if until >= FOREVER {
        return "∞".into();
    }
    if until <= now {
        return "now".into();
    }
    // Counts the clock's minutes, so that every label changes at the same moment.
    let minutes = (until.0.div_euclid(60_000) - now.0.div_euclid(60_000)).max(1) as u64;
    match minutes {
        0..60 => format!("{minutes}m"),
        60..1440 => format!("{}h", minutes.div_ceil(60)),
        _ => format!("{}d", minutes.div_ceil(1440)),
    }
}

/// Background work or a waiting subagent keeps a finished run open.
fn is_parked(thread: &ThreadShell) -> bool {
    !thread.pending_background_tasks.is_empty()
}

/// What the thread is doing now, or `None` when it never ran.
fn activity(thread: &ThreadShell) -> Option<RunStatus> {
    if thread.latest_run_id.is_none() && thread.activity_run_status.is_none() && !is_parked(thread) {
        return None;
    }
    let status = thread.activity_run_status.unwrap_or(thread.status);
    Some(if is_parked(thread) && !status.is_unfinished() { RunStatus::Idle } else { status })
}

/// `idle` on a thread means its last run ended.
fn run_status(thread: &ThreadShell) -> RunStatus {
    if thread.status == RunStatus::Idle { RunStatus::Completed } else { thread.status }
}

fn run_completed_at(thread: &ThreadShell) -> Option<Ts> {
    thread.latest_run_completed_at.or_else(|| {
        (thread.latest_run_id.is_some() && !run_status(thread).is_unfinished()).then_some(thread.updated_at)
    })
}

fn wants_approval(thread: &ThreadShell) -> bool {
    thread
        .pending_runtime_request
        .as_ref()
        .is_some_and(|request| !matches!(&*request.kind, "user_input" | "auth_refresh"))
}

fn wants_input(thread: &ThreadShell) -> bool {
    thread.pending_runtime_request.as_ref().is_some_and(|request| &*request.kind == "user_input")
}

fn wants_action(thread: &ThreadShell) -> bool {
    thread.pending_background_tasks.iter().any(|task| task.needs_user_action)
}

fn is_working(thread: &ThreadShell) -> bool {
    let busy = activity(thread)
        .is_some_and(|status| status.is_unfinished() || (status == RunStatus::Idle && is_parked(thread)));
    busy && !wants_approval(thread)
        && !wants_input(thread)
        && !wants_action(thread)
        && thread.pending_guest_message_count == 0
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Approval,
    Input,
    /// Only the user can finish what runs in the background.
    Action,
    GuestRequest,
    SettingUp,
    /// Working since the given time.
    Working(Option<Ts>),
    Waiting(Option<Ts>),
    Failed,
    Limited,
    Woke,
    Done,
}

impl Status {
    pub fn of(thread: &ThreadShell, visits: &Visits, now: Ts) -> Option<Self> {
        if wants_approval(thread) {
            return Some(Self::Approval);
        }
        if wants_input(thread) {
            return Some(Self::Input);
        }
        if wants_action(thread) {
            return Some(Self::Action);
        }
        if thread.pending_guest_message_count > 0 {
            return Some(Self::GuestRequest);
        }
        let since = thread.activity_run_started_at.or(thread.latest_run_started_at).or(thread.latest_run_requested_at);
        match activity(thread) {
            Some(RunStatus::Running) if thread.blocked_on_thread_wait => return Some(Self::Waiting(since)),
            Some(RunStatus::Preparing | RunStatus::Queued | RunStatus::Starting) => return Some(Self::SettingUp),
            Some(RunStatus::Running | RunStatus::Waiting) => return Some(Self::Working(since)),
            _ => {}
        }
        let completed_at = run_completed_at(thread);
        let unseen = completed_at.zip(visits.last(thread)).is_some_and(|(completed, visited)| completed > visited);
        if run_status(thread) == RunStatus::Failed && unseen {
            let limited = thread.last_error_class.as_deref() == Some("usage_limit");
            return Some(if limited { Self::Limited } else { Self::Failed });
        }
        if is_parked(thread) {
            return Some(Self::Waiting(completed_at));
        }
        if woke(thread, visits, now) {
            return Some(Self::Woke);
        }
        (unseen && run_status(thread) == RunStatus::Completed).then_some(Self::Done)
    }

    /// Rows that wait for nothing from the user step back.
    pub fn recedes(self) -> bool {
        matches!(self, Self::SettingUp | Self::Working(_) | Self::Waiting(_) | Self::Approval)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Approval => "Approval",
            Self::Input => "Input",
            Self::Action => "Needs you",
            Self::GuestRequest => "Request",
            Self::SettingUp => "Setting up",
            Self::Working(_) => "Working",
            Self::Waiting(_) => "Waiting",
            Self::Failed => "Failed",
            Self::Limited => "Limited",
            Self::Woke => "Woke",
            Self::Done => "Done",
        }
    }
}

/// "12s", "5m" or "1h 4m".
pub fn working_duration(elapsed_ms: i64) -> String {
    let seconds = elapsed_ms.max(0) / 1000;
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m", seconds / 60),
        _ => format!("{}h {}m", seconds / 3600, seconds % 3600 / 60),
    }
}

/// The pull request a row names: the open one first, then the newest.
pub fn shown_pull_request(thread: &ThreadShell) -> Option<&PullRequest> {
    let linked = thread.pull_requests.iter().flatten();
    let state = |pull_request: &PullRequest| pull_request.snapshot.as_ref().map(|snapshot| snapshot.state);
    linked
        .clone()
        .find(|pull_request| state(pull_request) == Some(PullRequestState::Open))
        .or_else(|| linked.last())
        .or(thread.linked_pull_request.as_ref())
        .or(thread.branch_pull_request.as_ref())
}

/// The letters and colour that stand in for a project without a picture.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Monogram {
    pub text: String,
    pub color: &'static str,
}

const MONOGRAM_COLORS: [&str; 18] = [
    "gray", "red", "orange", "amber", "yellow", "lime", "green", "emerald", "teal", "cyan", "sky", "blue", "indigo",
    "violet", "purple", "fuchsia", "pink", "rose",
];

fn color_named(name: Option<&str>) -> Option<&'static str> {
    MONOGRAM_COLORS.iter().copied().find(|color| Some(*color) == name)
}

impl Monogram {
    pub fn of(project: &Project) -> Self {
        if let Some(ProjectIcon::Monogram { text, color }) = &project.project_icon {
            let color = color_named(color.as_deref()).unwrap_or_else(|| hashed_color(&project.title));
            return Self { text: text.to_uppercase(), color };
        }
        Self::for_title(&project.title)
    }

    pub fn for_title(title: &str) -> Self {
        let words: Vec<Vec<char>> = title
            .split(|c: char| !c.is_alphanumeric())
            .filter(|word| !word.is_empty())
            .map(|word| word.chars().collect())
            .collect();
        let text = match words.as_slice() {
            [] => "PR".to_owned(),
            [first, rest @ ..] => {
                let digit = first[1..].iter().find(|c| c.is_ascii_digit());
                let last_word = rest.last().map(|word| &word[0]);
                let last_letter = (first.len() > 1).then(|| &first[first.len() - 1]);
                let second = digit.or(last_word).or(last_letter);
                std::iter::once(&first[0]).chain(second).flat_map(|c| c.to_uppercase()).collect()
            }
        };
        Self { text, color: hashed_color(title) }
    }
}

fn hashed_color(title: &str) -> &'static str {
    let name = title.trim().to_lowercase();
    let name = if name.is_empty() { "project" } else { &name };
    let index = name.chars().fold(0u64, |hash, c| (hash * 31 + u64::from(u32::from(c))) % MONOGRAM_COLORS.len() as u64);
    MONOGRAM_COLORS[index as usize]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: &str, extra: &str) -> Arc<ThreadShell> {
        let mut fields: serde_json::Map<String, serde_json::Value> = serde_json::from_str(&format!(
            r#"{{"id":"{id}","title":"{id}","status":"completed","latestRunId":"r","latestRunRequestedAt":"2026-01-01T00:00:00.000Z",
                "latestRunCompletedAt":"2026-01-01T00:10:00.000Z","lastVisitedAt":"2026-01-01T00:20:00.000Z",
                "createdAt":"2026-01-01T00:00:00.000Z","updatedAt":"2026-01-01T00:10:00.000Z"}}"#
        ))
        .unwrap();
        fields.extend(serde_json::from_str::<serde_json::Map<_, _>>(&format!("{{{extra}}}")).unwrap());
        Arc::new(serde_json::from_str(&serde_json::to_string(&fields).unwrap()).unwrap())
    }

    fn ids(threads: &[Arc<ThreadShell>]) -> Vec<&str> {
        threads.iter().map(|thread| &*thread.id).collect()
    }

    const NOW: &str = "2026-01-02T00:00:00.000Z";

    fn status(extra: &str) -> Option<Status> {
        Status::of(&thread("t", extra), &Visits::default(), Ts::parse(NOW).unwrap())
    }

    #[test]
    fn sections_and_order() {
        let shell = Shell {
            projects: vec![],
            threads: vec![
                thread("old", ""),
                thread("newer", r#""latestRunRequestedAt":"2026-01-01T12:00:00.000Z""#),
                thread("pinned", r#""pinnedAt":"2026-01-01T00:00:00.000Z""#),
                thread("busy", r#""activityRunStatus":"running""#),
                thread(
                    "asks",
                    r#""activityRunStatus":"running","pendingRuntimeRequest":{"kind":"command","createdAt":"x"}"#,
                ),
                thread("settled", r#""settledOverride":"settled","settledAt":"2026-01-01T09:00:00.000Z""#),
                thread("settled-later", r#""settledOverride":"settled","settledAt":"2026-01-01T10:00:00.000Z""#),
                thread("child", r#""lineage":{"relationshipToParent":"subagent"}"#),
                thread("side", r#""lineage":{"relationshipToParent":"fork","sideChat":true}"#),
                thread("fork", r#""lineage":{"relationshipToParent":"fork"},"createdAt":"2026-01-01T13:00:00.000Z""#),
                thread("archived", r#""archivedAt":"2026-01-01T00:00:00.000Z""#),
                thread("snoozed", r#""snoozedUntil":"2026-02-01T00:00:00.000Z""#),
                thread("snoozed-shortly", r#""snoozedUntil":"2026-01-03T00:00:00.000Z","settledOverride":"settled""#),
                thread(
                    "woke",
                    r#""snoozedUntil":"2026-01-01T00:00:00.000Z","settledOverride":"settled","settledAt":"2026-01-01T08:00:00.000Z""#,
                ),
                thread("arranged", r#""activeOrderKey":"a","activeOrderAt":"2026-01-01T12:00:00.000Z""#),
                thread("arranged-before-return", r#""activeOrderKey":"a","activeOrderAt":"2026-01-01T00:05:00.000Z""#),
            ],
        };
        let sidebar = Sidebar::new(&shell, Ts::parse(NOW).unwrap());
        assert_eq!(
            ids(&sidebar.cards),
            ["pinned", "fork", "newer", "arranged-before-return", "asks", "old", "arranged"]
        );
        assert_eq!(ids(&sidebar.working), ["busy"]);
        assert_eq!(ids(&sidebar.snoozed), ["snoozed-shortly", "snoozed"]);
        assert_eq!(ids(&sidebar.settled), ["settled-later", "settled", "woke"]);
    }

    #[test]
    fn the_thread_written_in_last_replaces_one_that_goes_away() {
        let in_project = |id: &str, project: &str, hour: u32, extra: &str| {
            let at = format!("2026-01-01T{hour:02}:00:00.000Z");
            thread(id, &format!(r#""projectId":"{project}","latestUserAuthoredMessageAt":"{at}"{extra}"#))
        };
        let shell = Shell {
            projects: vec![],
            threads: vec![
                in_project("gone", "p", 9, ""),
                in_project("older", "p", 1, ""),
                in_project("newer", "p", 2, ""),
                in_project("settled", "p", 3, r#","settledOverride":"settled""#),
                in_project("snoozed", "p", 4, r#","snoozedUntil":"2026-02-01T00:00:00.000Z""#),
                in_project("child", "p", 5, r#","lineage":{"relationshipToParent":"subagent"}"#),
                in_project("elsewhere", "q", 6, ""),
            ],
        };
        let now = Ts::parse(NOW).unwrap();
        assert_eq!(fallback(&shell, "gone", now).as_deref(), Some("newer"));
        assert_eq!(fallback(&shell, "elsewhere", now), None);
        assert_eq!(fallback(&shell, "unknown", now), None);
    }

    #[test]
    fn only_new_requests_end_a_snooze() {
        let now = Ts::parse(NOW).unwrap();
        let rest = |extra: &str| {
            let snoozed = r#""snoozedUntil":"2026-01-02T05:00:00.000Z","snoozedAt":"2026-01-01T01:00:00.000Z""#;
            Rest::of(&thread("t", &format!("{snoozed}{extra}")), &Visits::default(), now).map(|rest| rest.label(now))
        };
        let snoozed = Some("Snoozed, 5h left".to_owned());
        let question = |at: &str| format!(r#","pendingRuntimeRequest":{{"kind":"user_input","createdAt":"{at}"}}"#);
        assert_eq!(rest(""), snoozed);
        assert_eq!(rest(&question("2026-01-01T00:59:00.000Z")), snoozed, "the user already saw this question");
        assert_eq!(rest(&question("2026-01-01T01:01:00.000Z")), None);
        assert_eq!(rest(r#","pendingRuntimeRequest":{"kind":"command","createdAt":"2026-01-01T00:59:00.000Z"}"#), None);
        assert_eq!(rest(r#","status":"failed""#), snoozed, "it had failed before");
        assert_eq!(rest(r#","status":"failed","latestRunCompletedAt":"2026-01-01T02:00:00.000Z""#), None);
    }

    #[test]
    fn threads_at_rest() {
        let now = Ts::parse(NOW).unwrap();
        let label = |extra: &str| {
            let rest = Rest::of(&thread("t", extra), &Visits::default(), now);
            rest.map(|rest| format!("{} · {}", rest.label(now), rest.action()))
        };
        assert_eq!(label(""), None);
        assert_eq!(
            label(r#""settledOverride":"settled","settledAt":"2026-01-01T22:00:00.000Z""#).unwrap(),
            "Settled 2h ago · Un-settle"
        );
        assert_eq!(label(r#""settledOverride":"settled""#).unwrap(), "Settled · Un-settle");
        assert_eq!(label(r#""snoozedUntil":"9999-12-31T23:59:59.000Z""#).unwrap(), "Snoozed · Wake now");
        let woke = r#""snoozedUntil":"2026-01-01T12:00:00.000Z","snoozedAt":"2026-01-01T01:00:00.000Z""#;
        assert_eq!(label(woke).unwrap(), "Woke from snooze · Dismiss");
        assert_eq!(label(&format!(r#"{woke},"lastVisitedAt":"2026-01-01T13:00:00.000Z""#)), None);
    }

    #[test]
    fn visits_clear_what_was_new() {
        let now = Ts::parse(NOW).unwrap();
        let mut visits = Visits::default();
        let done = thread(
            "done",
            r#""updatedAt":"2026-01-01T23:00:00.000Z","latestRunCompletedAt":"2026-01-01T23:00:00.000Z""#,
        );
        assert_eq!(Status::of(&done, &visits, now), Some(Status::Done));
        visits.record(&done, now);
        assert_eq!(Status::of(&done, &visits, now), None);

        let later = thread(
            "done",
            r#""updatedAt":"2026-01-01T23:30:00.000Z","latestRunCompletedAt":"2026-01-01T23:30:00.000Z""#,
        );
        assert_eq!(Status::of(&later, &visits, now), Some(Status::Done), "it finished again after the visit");

        let woke =
            thread("woke", r#""snoozedUntil":"2026-01-01T12:00:00.000Z","snoozedAt":"2026-01-01T01:00:00.000Z""#);
        assert_eq!(Status::of(&woke, &visits, now), Some(Status::Woke));
        visits.record(&woke, now);
        assert_eq!((Status::of(&woke, &visits, now), Rest::of(&woke, &visits, now)), (None, None));
    }

    #[test]
    fn time_until_a_thread_wakes() {
        let until = |text: &str| until_wake(Ts::parse(text).unwrap(), Ts::parse("2026-01-02T00:00:30.000Z").unwrap());
        assert_eq!(until("2026-01-02T00:00:00.000Z"), "now");
        assert_eq!(until("2026-01-02T00:00:59.000Z"), "1m");
        assert_eq!(until("2026-01-02T00:59:00.000Z"), "59m");
        assert_eq!(until("2026-01-02T01:01:00.000Z"), "2h");
        assert_eq!(until("2026-01-03T00:00:00.000Z"), "1d");
        assert_eq!(until("2026-01-03T00:01:00.000Z"), "2d");
        assert_eq!(until("9999-12-31T23:59:59.000Z"), "∞");
    }

    #[test]
    fn statuses_by_priority() {
        assert_eq!(status(""), None);
        assert_eq!(status(r#""lastVisitedAt":"2026-01-01T00:05:00.000Z""#), Some(Status::Done));
        assert_eq!(status(r#""lastVisitedAt":null"#), None, "a thread from before visits were recorded is not new");
        let failed = r#""status":"failed","lastVisitedAt":"2026-01-01T00:05:00.000Z""#;
        assert_eq!(status(failed), Some(Status::Failed));
        assert_eq!(status(&format!(r#"{failed},"lastErrorClass":"usage_limit""#)), Some(Status::Limited));
        assert_eq!(status(r#""status":"failed""#), None);
        assert_eq!(status(r#""activityRunStatus":"starting""#), Some(Status::SettingUp));
        let running = r#""activityRunStatus":"running","activityRunStartedAt":"2026-01-01T00:15:00.000Z""#;
        let since = Ts::parse("2026-01-01T00:15:00.000Z");
        assert_eq!(status(running), Some(Status::Working(since)));
        assert_eq!(status(&format!(r#"{running},"blockedOnThreadWait":true"#)), Some(Status::Waiting(since)));
        assert_eq!(
            status(&format!(r#"{running},"pendingRuntimeRequest":{{"kind":"user_input"}}"#)),
            Some(Status::Input)
        );
        assert_eq!(status(r#""pendingBackgroundTasks":[{"needsUserAction":true}]"#), Some(Status::Action));
        assert!(matches!(status(r#""pendingBackgroundTasks":[{}]"#), Some(Status::Waiting(_))));
    }

    #[test]
    fn working_durations_have_two_units_at_most() {
        assert_eq!([59_999, 60_000, 3_840_000].map(working_duration), ["59s", "1m", "1h 4m"]);
    }

    #[test]
    fn new_threads_start_where_the_user_wrote_last() {
        let written = |id: &str, project: &str, at: &str| {
            thread(id, &format!(r#""projectId":"{project}","latestUserAuthoredMessageAt":"2026-01-01T{at}:00.000Z""#))
        };
        let archived = thread(
            "archived",
            r#""projectId":"p","createdAt":"2026-01-03T00:00:00.000Z","archivedAt":"2026-01-03T00:00:00.000Z""#,
        );
        let project = serde_json::from_str(r#"{"id":"p","title":"One","workspaceRoot":"/one"}"#).unwrap();
        let mut shell = Shell {
            projects: vec![Arc::new(project)],
            threads: vec![
                written("early", "p", "08:00"),
                written("late", "p", "09:00"),
                written("gone", "q", "10:00"),
                archived,
            ],
        };
        assert_eq!(written_last(&shell).map(|thread| &*thread.id), Some("late"));
        shell.threads.push(thread("new", r#""projectId":"p","createdAt":"2026-01-02T00:00:00.000Z""#));
        assert_eq!(written_last(&shell).map(|thread| &*thread.id), Some("new"), "nothing was written in it yet");
        shell.projects.clear();
        assert!(written_last(&shell).is_none());
    }

    #[test]
    fn monograms_match_t3_code() {
        let of = |title| Monogram::for_title(title);
        assert_eq!(of("garden"), Monogram { text: "GN".into(), color: "emerald" });
        assert_eq!(of("r3code").text, "R3");
        assert_eq!(of("My Cool App").text, "MA");
        assert_eq!(of("x").text, "X");
        assert_eq!(of("--").text, "PR");
    }
}
