//! Groups entries by turn, and decides what folds away once a turn is over.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    entry::{Body, Entry},
    replies::{self, Step},
};
use crate::{
    model::{Id, ItemBody, ItemStatus, Notification, NotificationKind, Run, RunStatus},
    time::{Ts, whole_seconds},
};

/// Subagents beyond this many share one line that opens.
pub const INLINE_SUBAGENTS: usize = 3;

/// What an entry's run is doing.
#[derive(Clone, Debug, Default)]
pub struct Runs {
    /// The run that has not ended yet.
    pub unsettled: Option<Id>,
    pub is_working: bool,
    pub latest: Option<Run>,
    /// The run whose start is not loaded.
    pub cut_off: Option<Run>,
}

/// The work of one turn: what follows a prompt until the next one.
#[derive(Debug)]
pub struct Turn {
    /// The run, or the prompt for turns imported without runs.
    pub key: Id,
    pub entries: Vec<usize>,
    start: Option<Ts>,
    anchor: usize,
    /// Prompts sent while the agent worked: the position in `entries` they split, and the prompt.
    steers: Vec<(usize, usize)>,
    /// Runs that background work started and that continue this turn, with their first position.
    wakes: Vec<(usize, Id)>,
}

/// Work that one line stands for until it is opened.
#[derive(Clone, Debug, PartialEq)]
pub struct Fold {
    pub key: Id,
    /// The entry the line stands in front of.
    pub anchor: usize,
    pub created_at: Ts,
    pub label: Arc<str>,
    pub hidden: Vec<usize>,
}

#[derive(Debug, Default)]
pub struct Turns {
    pub turns: Vec<Turn>,
    /// Notices that only repeat what their turn already shows.
    pub repeated: Vec<usize>,
    pub folds: Vec<Fold>,
    /// Tries that another one replaced.
    pub attempt_folds: Vec<Fold>,
    /// The last reply of each turn.
    pub terminal: FxHashSet<usize>,
    /// Work after the last reply that still runs or failed. It never joins a group.
    pub trailing: FxHashSet<usize>,
    /// Runs that belong to the response in progress.
    pub active: FxHashSet<Id>,
    /// Runs that ended in an error.
    pub failed: FxHashSet<Id>,
    /// Where the response in progress starts, or the number of entries.
    pub header: usize,
}

/// Where the newest response starts. A report on a command that arrives during a turn does not
/// start one.
fn last_response(entries: &[Entry]) -> Option<usize> {
    (0..entries.len()).rev().find(|&index| {
        let entry = &entries[index];
        if !entry.starts_response() {
            return false;
        }
        let is_report =
            matches!(&entry.item.body, ItemBody::Notification(notification) if notification.is_command_completion());
        !is_report || index == 0 || entries[index - 1].run_id != entry.run_id
    })
}

/// The last reply of every run, or of every prompt for imported turns.
fn terminal_replies(entries: &[Entry]) -> FxHashSet<usize> {
    let mut last: FxHashMap<Result<&Id, usize>, usize> = FxHashMap::default();
    let mut prompts = 0;
    for (index, entry) in entries.iter().enumerate() {
        match &entry.body {
            Body::Prompt(_) => prompts += 1,
            Body::Reply(reply) if !reply.is_async => _ = last.insert(entry.run_id.as_ref().ok_or(prompts), index),
            _ => {}
        }
    }
    last.into_values().collect()
}

/// Cards of subagents that still run stay visible after their turn, if there are only a few.
fn live_subagents(entries: &[Entry]) -> FxHashSet<usize> {
    let mut live = FxHashSet::default();
    let is_subagent = |entry: &Entry| matches!(entry.body, Body::Subagent);
    let mut start = 0;
    while start < entries.len() {
        if !is_subagent(&entries[start]) {
            start += 1;
            continue;
        }
        let first = &entries[start].item;
        let count = entries[start..]
            .iter()
            .take_while(|entry| {
                is_subagent(entry)
                    && entry.item.run_id == first.run_id
                    && entry.item.provider_turn_id == first.provider_turn_id
            })
            .count();
        if count <= INLINE_SUBAGENTS && entries[start..start + count].iter().any(Entry::is_live_subagent) {
            live.extend(start..start + count);
        }
        start += count;
    }
    live
}

/// Replies that are known to be answers, though something came after them.
fn answers(entries: &[Entry]) -> FxHashSet<usize> {
    let mut answers = FxHashSet::default();
    let mut last_of_attempt: FxHashMap<&Id, usize> = FxHashMap::default();
    for (index, entry) in entries.iter().enumerate() {
        if entry.reply().is_some_and(|reply| reply.is_final) {
            answers.insert(index);
        }
        let is_output = match &entry.body {
            Body::Reply(_) => true,
            Body::Work(_) => !matches!(entry.item.body, ItemBody::SystemNotice(_) | ItemBody::Notification(_)),
            _ => false,
        };
        if is_output
            && entry.is_superseded()
            && let Some(attempt) = entry.attempt_id()
        {
            last_of_attempt.insert(attempt, index);
        }
    }
    for index in last_of_attempt.into_values() {
        let entry = &entries[index];
        let has_phase = matches!(&entry.item.body, ItemBody::AssistantMessage(message) if message.phase.is_some());
        let was_finished = entry.item.completed_at.zip(entry.attempt.as_ref().and_then(|attempt| attempt.completed_at));
        if entry.reply().is_some_and(|reply| !reply.streaming)
            && !has_phase
            && entry.item.status == ItemStatus::Completed
            && was_finished.is_some_and(|(completed, replaced)| completed < replaced)
        {
            answers.insert(index);
        }
    }
    answers
}

fn attempt_folds(
    entries: &[Entry],
    failed: &FxHashSet<Id>,
    live: &FxHashSet<usize>,
    answers: &FxHashSet<usize>,
) -> Vec<Fold> {
    if !entries.iter().any(Entry::is_superseded) {
        return Vec::new();
    }
    let answered: FxHashSet<&Id> = answers.iter().filter_map(|index| entries[*index].attempt_id()).collect();
    let mut folds: Vec<Fold> = Vec::new();
    for (index, entry) in entries.iter().enumerate() {
        let Some(attempt) = entry.attempt.as_ref().filter(|attempt| attempt.status == RunStatus::Superseded) else {
            continue;
        };
        let stays = matches!(entry.body, Body::Prompt(_) | Body::Page(_) | Body::Sent(_))
            || matches!(entry.item.body, ItemBody::Handoff(_) | ItemBody::SystemNotice(_))
            || entry.is_persistent_card()
            || live.contains(&index);
        if stays || answered.contains(&attempt.id) || failed.contains(&attempt.run_id) {
            continue;
        }
        match folds.iter_mut().find(|fold| fold.key == attempt.id) {
            Some(fold) => fold.hidden.push(index),
            None => folds.push(Fold {
                key: attempt.id.clone(),
                anchor: index,
                created_at: entry.created_at,
                label: "Superseded attempt".into(),
                hidden: vec![index],
            }),
        }
    }
    folds
}

/// Remembers which turn started which subagent, to tell where their notices belong.
#[derive(Default)]
struct Launches<'a> {
    tasks: FxHashMap<&'a Id, Id>,
    threads: FxHashMap<&'a Id, Id>,
}

impl<'a> Launches<'a> {
    fn record(&mut self, entry: &'a Entry, turn: &Id) {
        if let ItemBody::Subagent(subagent) = &entry.item.body {
            if let Some(id) = &subagent.subagent_id {
                self.tasks.insert(id, turn.clone());
            }
            if let Some(id) = &subagent.child_thread_id {
                self.threads.insert(id, turn.clone());
            }
        }
    }

    fn were_from(&self, notification: &Notification, turn: &Id) -> bool {
        let Some(source) = notification.source.as_ref().filter(|_| notification.outcome != ItemStatus::Unknown) else {
            return false;
        };
        match notification.kind() {
            NotificationKind::DelegatedTask => {
                !source.task_ids.is_empty() && source.task_ids.iter().all(|id| self.tasks.get(id) == Some(turn))
            }
            NotificationKind::Subagent => {
                let from_thread = || self.threads.get(source.child_thread_id.as_ref()?);
                notification.source_run_id.as_ref().or_else(from_thread) == Some(turn)
            }
            _ => false,
        }
    }
}

/// `with_cards` also counts cards that never fold, which are still work between two replies.
fn group(entries: &[Entry], with_cards: bool, separate_wakes: &FxHashSet<Id>) -> (Vec<Turn>, Vec<usize>) {
    let mut first_prompt: FxHashMap<&Id, usize> = FxHashMap::default();
    for (index, entry) in entries.iter().enumerate().filter(|(_, entry)| entry.starts_response()) {
        if let Some(run_id) = &entry.run_id {
            first_prompt.entry(run_id).or_insert(index);
        }
    }
    let mut turns: Vec<Turn> = Vec::new();
    let mut turn_of: FxHashMap<Id, usize> = FxHashMap::default();
    let mut repeated = Vec::new();
    let mut wake_targets: FxHashMap<Id, Id> = FxHashMap::default();
    let mut launches = Launches::default();
    let mut runless: Option<Id> = None;
    let mut response: Option<Id> = None;
    let mut boundary: Option<(Ts, usize)> = None;
    let mut previous: Option<Id> = None;
    for (index, entry) in entries.iter().enumerate() {
        let wakes = match (&entry.item.body, &entry.run_id, &previous) {
            (ItemBody::Notification(notification), Some(run_id), Some(previous))
                if run_id != previous
                    && !separate_wakes.contains(run_id)
                    && launches.were_from(notification, previous) =>
            {
                Some((notification, run_id, previous.clone()))
            }
            _ => None,
        };
        if let Some((notification, run_id, target)) = wakes {
            if notification.outcome == ItemStatus::Completed && notification.kind() == NotificationKind::DelegatedTask {
                repeated.push(index);
            }
            wake_targets.insert(run_id.clone(), target);
        } else if entry.starts_response() {
            boundary = (index + 1 < entries.len()).then_some((entry.created_at, index + 1));
            runless = if entry.run_id.is_none() { Some(format!("runless:{}", entry.id).into()) } else { None };
            response = entry.run_id.clone().or_else(|| runless.clone());
            previous = response.clone();
            continue;
        }
        let target = |own: &Id| wake_targets.get(own).unwrap_or(own).clone();
        if entry.is_steer() {
            let key = entry.run_id.as_ref().or(response.as_ref()).map(target);
            if let Some(turn) = key.and_then(|key| turn_of.get(&key)).map(|turn| &mut turns[*turn]) {
                let at = turn.entries.len();
                // Steers in a row split the work once, after the last of them.
                turn.steers.pop_if(|(start, _)| *start == at);
                turn.steers.push((at, index));
            }
            continue;
        }
        let is_grouped = match &entry.body {
            Body::Work(_) => !matches!(entry.item.body, ItemBody::SystemNotice(_)),
            Body::Reply(_) | Body::Subagent => true,
            _ => entry.is_persistent_card(),
        };
        let own = if is_grouped {
            entry.run_id.as_ref().or(runless.as_ref())
        } else if with_cards && !matches!(entry.body, Body::Work(_) | Body::Prompt(_)) {
            response.as_ref()
        } else {
            None
        };
        let Some(own) = own else {
            continue;
        };
        // A subagent that resumes keeps its position and folds with the turn around it.
        let is_early = first_prompt.get(own).is_some_and(|prompt| *prompt > index);
        let own = response.as_ref().filter(|_| is_early).unwrap_or(own);
        let key = target(own);
        launches.record(entry, &key);
        let turn = *turn_of.entry(key.clone()).or_insert_with(|| {
            let started = boundary.take();
            turns.push(Turn {
                key: key.clone(),
                entries: Vec::new(),
                start: started.map(|(at, _)| at),
                anchor: started.map_or(index, |(_, anchor)| anchor),
                steers: Vec::new(),
                wakes: Vec::new(),
            });
            turns.len() - 1
        });
        let turn = &mut turns[turn];
        if *own != key && turn.wakes.last().is_none_or(|(_, run_id)| run_id != own) {
            turn.wakes.push((turn.entries.len(), own.clone()));
        }
        turn.entries.push(index);
        previous = Some(key);
    }
    (turns, repeated)
}

impl Turn {
    fn is_streaming(&self, entries: &[Entry]) -> bool {
        self.entries.iter().any(|index| entries[*index].reply().is_some_and(|reply| reply.streaming))
    }

    /// The position of the last reply among the turn's entries.
    fn terminal(&self, terminal: &FxHashSet<usize>) -> Option<usize> {
        self.entries.iter().rposition(|index| terminal.contains(index))
    }

    fn steps<'a>(&self, entries: &'a [Entry]) -> Vec<Step<'a>> {
        let mut steps = Vec::with_capacity(self.entries.len() + 2);
        for position in 0..=self.entries.len() {
            if self.steers.iter().any(|(start, _)| *start == position) {
                steps.push(Step::Steer);
            }
            if self.wakes.iter().any(|(start, _)| *start == position) {
                steps.push(Step::Wake);
            }
            let Some(&index) = self.entries.get(position) else {
                break;
            };
            let entry = &entries[index];
            steps.push(match &entry.item.body {
                ItemBody::AssistantMessage(message) => {
                    if entry.reply().is_some_and(|reply| reply.is_blank() && !reply.streaming) {
                        continue;
                    }
                    Step::Reply {
                        entry: index,
                        text: &message.text,
                        is_async: message.is_async(),
                        phase: message.phase.as_deref(),
                    }
                }
                _ if entry.is_answered_question() => Step::Answer,
                ItemBody::Reasoning(_) => Step::Thought,
                ItemBody::UserInput(_)
                | ItemBody::Approval(_)
                | ItemBody::Secret(_)
                | ItemBody::LinkRequest
                | ItemBody::FeedbackRequest
                | ItemBody::HandoffRequest => Step::Pause,
                ItemBody::Subagent(_) => Step::Subagent,
                ItemBody::DynamicTool(tool) => Step::Work(tool.tool_name.as_deref()),
                _ => Step::Work(None),
            });
        }
        steps
    }
}

impl Turns {
    pub fn new(entries: &[Entry], runs: &Runs) -> Self {
        let response = last_response(entries).map_or(0, |index| index + 1);
        let mut active = FxHashSet::default();
        if let Some(run_id) = &runs.unsettled {
            active.insert(run_id.clone());
            if runs.is_working {
                active.extend(entries[response..].iter().filter_map(|entry| entry.run_id.clone()));
            }
        }
        let mut failed: FxHashSet<Id> =
            entries.iter().filter(|entry| entry.is_run_failure()).filter_map(|entry| entry.run_id.clone()).collect();
        failed.extend(runs.latest.iter().filter(|run| run.status == RunStatus::Failed).map(|run| run.id.clone()));
        let terminal = terminal_replies(entries);
        let live = live_subagents(entries);
        let answers = answers(entries);
        let attempt_folds = attempt_folds(entries, &failed, &live, &answers);
        // A wake keeps its own response while it is answering, or when it did not complete.
        let mut separate_wakes = active.clone();
        separate_wakes
            .extend(runs.latest.iter().filter(|run| run.status != RunStatus::Completed).map(|run| run.id.clone()));
        let (turns, repeated) = group(entries, false, &separate_wakes);
        let mut kept = answers;
        for turn in group(entries, true, &separate_wakes).0.iter().filter(|turn| !turn.is_streaming(entries)) {
            kept.extend(replies::retained(&turn.steps(entries)));
        }
        let mut trailing = FxHashSet::default();
        let mut folds = Vec::new();
        let stops = stops(entries);
        for turn in turns.iter().filter(|turn| !active.contains(&turn.key) && !turn.is_streaming(entries)) {
            let last_reply = turn.terminal(&terminal);
            for &index in last_reply.map_or(&[][..], |last| &turn.entries[last + 1..]) {
                let entry = &entries[index];
                if entry.work().is_some_and(|work| work.is_running() || work.failed) && !entry.is_compaction() {
                    trailing.insert(index);
                }
            }
            // A stopped turn stays open until the next one starts.
            let is_latest = runs.latest.as_ref().is_none_or(|run| run.id == turn.key);
            if !(stops.contains_key(&turn.key) && is_latest) {
                turn.fold(entries, runs, last_reply, &live, &kept, &stops, &mut folds);
            }
        }
        Self {
            turns,
            repeated,
            folds,
            attempt_folds,
            terminal,
            trailing,
            active,
            failed,
            header: if runs.is_working { response } else { entries.len() },
        }
    }
}

/// Runs the user stopped, with the time the stop took effect.
fn stops(entries: &[Entry]) -> FxHashMap<Id, Option<Ts>> {
    let mut stops: FxHashMap<Id, Option<Ts>> = FxHashMap::default();
    for entry in entries {
        if !matches!(entry.item.body, ItemBody::InterruptRequest | ItemBody::InterruptResult(_)) {
            continue;
        }
        if let Some(run_id) = &entry.run_id {
            let stop = stops.entry(run_id.clone()).or_default();
            if matches!(entry.item.body, ItemBody::InterruptResult(_)) {
                *stop = (*stop).max(Some(entry.created_at));
            }
        }
    }
    stops
}

impl Turn {
    #[expect(clippy::too_many_arguments, reason = "these are the facts of one analysis")]
    fn fold(
        &self,
        entries: &[Entry],
        runs: &Runs,
        last_reply: Option<usize>,
        live: &FxHashSet<usize>,
        kept: &FxHashSet<usize>,
        stops: &FxHashMap<Id, Option<Ts>>,
        folds: &mut Vec<Fold>,
    ) {
        let newest_compaction = self.entries.iter().rev().find(|index| entries[**index].is_compaction());
        let is_hidden = |position: usize, index: usize| {
            let entry = &entries[index];
            if last_reply == Some(position) {
                return false;
            }
            let is_done = entry.work().is_some_and(|work| !work.is_running() && !work.failed);
            if last_reply.is_some_and(|last| position > last) && !is_done && !entry.is_compaction() {
                return false;
            }
            let is_own_notice = entry.is_notification() && entry.run_id.as_ref() == Some(&self.key);
            !(newest_compaction == Some(&index)
                || entry.is_persistent_card()
                || live.contains(&index)
                || kept.contains(&index)
                || entry.is_run_failure()
                || is_own_notice
                || entry.is_answered_question())
        };
        let hidden: Vec<bool> =
            self.entries.iter().enumerate().map(|(position, index)| is_hidden(position, *index)).collect();
        // Folding nothing but dividers would only trade one line for another.
        let hides_work =
            |from: usize, to: usize| (from..to).any(|at| hidden[at] && !entries[self.entries[at]].is_compaction());
        let hidden_in = |from: usize, to: usize| -> Vec<usize> {
            (from..to).filter(|at| hidden[*at]).map(|at| self.entries[at]).collect()
        };
        let count = self.entries.len();
        if !hides_work(0, count) {
            return;
        }
        // Background work started a subagent after the turn was over. That is not the turn's time.
        let is_late = |position: usize| {
            last_reply.is_none_or(|last| position > last)
                && last_reply.is_some()
                && matches!(entries[self.entries[position]].body, Body::Subagent)
        };
        let end_of = |from: usize, to: usize| {
            (from..to).filter(|at| !is_late(*at)).map(|at| entries[self.entries[at]].ended_at()).max()
        };
        let first = &entries[self.entries[0]];
        let stopped_at = stops.get(&self.key).copied().flatten();
        let last_entry = (0..count).rev().find(|at| !is_late(*at)).unwrap_or(count - 1);
        let last_end = entries[self.entries[last_entry]].ended_at();
        let reply_end = last_reply.map(|last| entries[self.entries[last]].item.updated_at);
        let turn_end = last_end.max(stopped_at.unwrap_or(last_end)).max(reply_end.unwrap_or(last_end));
        let cut_off = runs.cut_off.as_ref().filter(|run| run.id == self.key).and_then(|run| run.started_at);
        let start = self.start.or(cut_off).unwrap_or(first.created_at);
        let mut spans = vec![(&self.key, 0, start)];
        spans.extend(self.wakes.iter().map(|(at, run_id)| (run_id, *at, entries[self.entries[*at]].created_at)));
        let mut elapsed = 0;
        for (number, (run_id, from, start)) in spans.iter().enumerate() {
            let latest = runs.latest.as_ref().filter(|run| run.id == **run_id);
            elapsed += match latest.and_then(|run| run.started_at.zip(run.completed_at)) {
                Some((started, completed)) => completed.since(started),
                None => {
                    let end = match spans.get(number + 1) {
                        Some((_, next, _)) => end_of(*from, *next).unwrap_or(*start),
                        None => turn_end,
                    };
                    end.since(*start)
                }
            }
            .max(0);
        }
        let was_interrupted =
            runs.latest.as_ref().is_some_and(|run| run.id == self.key && run.status == RunStatus::Interrupted);
        let duration = whole_seconds(elapsed);
        let label = if stops.contains_key(&self.key) || was_interrupted {
            format!("You stopped after {duration}")
        } else {
            format!("Worked for {duration}")
        };
        let first_steer = self.steers.first().map_or(count, |(at, _)| *at);
        folds.push(Fold {
            key: self.key.clone(),
            anchor: self.anchor,
            created_at: self.start.unwrap_or(first.created_at),
            label: label.into(),
            hidden: hidden_in(0, first_steer),
        });
        for (number, (from, steer)) in self.steers.iter().enumerate() {
            let next = self.steers.get(number + 1);
            let to = next.map_or(count, |(at, _)| *at);
            if *from >= to || !hides_work(*from, to) {
                continue;
            }
            let steer = &entries[*steer];
            let stopped_at = stopped_at.filter(|_| next.is_none());
            let end = end_of(*from, to).into_iter().chain(stopped_at).max().unwrap_or(steer.created_at);
            folds.push(Fold {
                key: format!("{}:steer:{}", self.key, steer.id).into(),
                anchor: self.entries[*from],
                created_at: steer.created_at,
                label: format!("Continued for {}", whole_seconds(end.since(steer.created_at).max(0))).into(),
                hidden: hidden_in(*from, to),
            });
        }
    }
}
