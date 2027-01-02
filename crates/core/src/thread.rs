//! One thread's runs and items, kept current by `orchestration.subscribeThread`.

use std::{borrow::Cow, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use crate::{
    model::{
        Attempt, Id, InputIntent, ItemBody, ItemStatus, Node, Run, RunStatus, RuntimeRequest, SubagentRecord, TurnItem,
        VisibleItem, nullable,
    },
    shell::Applied,
    time::Ts,
};

/// Everything the server sent about one thread, reduced to what the timeline shows.
#[derive(Clone, Debug)]
pub struct ThreadState {
    pub id: Id,
    pub runs: Vec<Run>,
    pub attempts: Vec<Attempt>,
    pub nodes: FxHashMap<Id, Node>,
    pub requests: Vec<RuntimeRequest>,
    pub subagents: Vec<SubagentRecord>,
    /// The timeline in order.
    pub visible: Vec<VisibleItem>,
    /// Every known item of this thread, also those the timeline hides.
    items: FxHashMap<Id, Arc<TurnItem>>,
    sequence: u64,
    event_log_id: Option<Arc<str>>,
    /// Loads the turns before the first visible item.
    history_cursor: Option<Arc<str>>,
    gap: Option<Gap>,
    newest_ordinal: Option<f64>,
    loaded: bool,
}

/// Work that is not loaded, between a long turn's prompt and what shows after it.
#[derive(Clone, Debug)]
struct Gap {
    cursor: Arc<str>,
    /// The prompt's ordinal.
    after: f64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawStreamItem<'a> {
    #[serde(default, borrow)]
    kind: Option<Cow<'a, str>>,
    #[serde(default)]
    sequence: Option<u64>,
    #[serde(default)]
    event_log_id: Option<Arc<str>>,
    #[serde(default, borrow)]
    event: Option<RawEvent<'a>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawEvent<'a> {
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(default, borrow)]
    thread_id: Option<Cow<'a, str>>,
    #[serde(borrow)]
    payload: &'a RawValue,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawTextDelta<'a> {
    #[serde(borrow)]
    target: Cow<'a, str>,
    id: Id,
    #[serde(default)]
    mirror_item_id: Option<Id>,
    /// Counted in UTF-16 code units, as JavaScript counts.
    offset: usize,
    #[serde(borrow)]
    chunk: Cow<'a, str>,
    occurred_at: Ts,
    #[serde(default)]
    updated_at: Option<Ts>,
    #[serde(default)]
    mirror_updated_at: Option<Ts>,
    #[serde(default, deserialize_with = "nullable")]
    done: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSnapshot<'a> {
    snapshot_sequence: u64,
    #[serde(default)]
    event_log_id: Option<Arc<str>>,
    #[serde(borrow)]
    projection: RawProjection<'a>,
    #[serde(default)]
    history_cursor: Option<Arc<str>>,
    #[serde(default)]
    history_gap_cursor: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    has_more_history: bool,
    #[serde(default)]
    latest_local_turn_ordinal: Option<f64>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawProjection<'a> {
    #[serde(default, borrow, deserialize_with = "nullable")]
    runs: Vec<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    attempts: Vec<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    nodes: Vec<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    subagents: Vec<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    runtime_requests: Vec<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    turn_items: Vec<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    visible_turn_items: Vec<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawHistoryPage<'a> {
    #[serde(borrow)]
    items: Vec<&'a RawValue>,
    #[serde(default)]
    next_cursor: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    has_more_history: bool,
    #[serde(default, borrow, deserialize_with = "nullable")]
    subagents: Vec<&'a RawValue>,
}

fn parse<T: DeserializeOwned>(raw: &RawValue) -> Option<T> {
    serde_json::from_str(raw.get()).ok()
}

fn parse_all<T: DeserializeOwned>(raw: Vec<&RawValue>) -> Vec<T> {
    raw.into_iter().filter_map(parse).collect()
}

/// Replaces the record with the same id, or adds it at the end.
fn upsert<T>(records: &mut Vec<T>, record: T, id: impl Fn(&T) -> &Id) {
    match records.iter().rposition(|known| id(known) == id(&record)) {
        Some(index) => records[index] = record,
        None => records.push(record),
    }
}

impl ThreadState {
    pub fn new(id: Id) -> Self {
        Self {
            id,
            runs: Vec::new(),
            attempts: Vec::new(),
            nodes: FxHashMap::default(),
            requests: Vec::new(),
            subagents: Vec::new(),
            visible: Vec::new(),
            items: FxHashMap::default(),
            sequence: 0,
            event_log_id: None,
            history_cursor: None,
            gap: None,
            newest_ordinal: None,
            loaded: false,
        }
    }

    /// Whether a snapshot arrived.
    pub fn is_loaded(&self) -> bool {
        self.loaded
    }

    /// Where a new subscription continues, or `None` when it needs a snapshot.
    pub fn resume_point(&self) -> Option<(u64, Option<&str>)> {
        self.loaded.then_some((self.sequence, self.event_log_id.as_deref()))
    }

    /// The next subscription starts over with a snapshot. What is shown stays until it arrives.
    pub fn require_snapshot(&mut self) {
        self.loaded = false;
    }

    /// Requests what comes before the oldest work that shows, or `None` when all is loaded.
    pub fn history_cursor(&self) -> Option<&Arc<str>> {
        self.gap.as_ref().map(|gap| &gap.cursor).or(self.history_cursor.as_ref())
    }

    /// Changes whenever a tool is done that may have changed files. It is the last one, and how
    /// many before it still run.
    pub fn last_work(&self) -> Option<(Id, usize)> {
        let (mut last, mut unfinished) = (None, 0);
        for VisibleItem { item, .. } in self.visible.iter().rev() {
            if !matches!(
                item.body,
                ItemBody::Command(_) | ItemBody::FileChange(_) | ItemBody::DynamicTool(_) | ItemBody::Subagent(_)
            ) {
                continue;
            }
            if !item.status.is_active() {
                last = last.or(Some(&item.id));
            } else if last.is_some() {
                unfinished += 1;
            }
        }
        last.map(|last| (last.clone(), unfinished))
    }

    pub fn run(&self, id: &str) -> Option<&Run> {
        self.runs.iter().rfind(|run| &*run.id == id)
    }

    pub fn item(&self, id: &str) -> Option<&Arc<TurnItem>> {
        self.items.get(id)
    }

    /// Applies one item of the subscription.
    pub fn apply(&mut self, raw: &str) -> Applied {
        let Ok(update) = serde_json::from_str::<RawStreamItem>(raw) else {
            return Applied::Unchanged;
        };
        let kind = update.kind.as_deref().unwrap_or_default();
        match kind {
            "snapshot" => return self.replace(raw),
            "synchronized" => {
                if update.event_log_id.is_some() {
                    self.event_log_id = update.event_log_id;
                }
                return Applied::Unchanged;
            }
            _ => {}
        }
        if !self.loaded {
            return Applied::Unchanged;
        }
        if update.sequence.is_some_and(|sequence| sequence <= self.sequence) {
            return Applied::Unchanged;
        }
        let applied = match (kind, &update.event) {
            ("text-delta", _) => serde_json::from_str(raw).map_or(Applied::Unchanged, |delta| self.append_text(&delta)),
            (_, Some(event)) if event.thread_id.as_deref().is_none_or(|id| id == &*self.id) => self.apply_event(event),
            _ => Applied::Unchanged,
        };
        if applied != Applied::OutOfSync {
            self.sequence = update.sequence.unwrap_or(self.sequence);
        }
        applied
    }

    /// Replaces everything with a snapshot, from the stream or from HTTP.
    pub fn replace(&mut self, raw: &str) -> Applied {
        let Ok(snapshot) = serde_json::from_str::<RawSnapshot>(raw) else {
            return Applied::Unchanged;
        };
        let projection = snapshot.projection;
        self.visible =
            projection.visible_turn_items.iter().filter_map(|raw| VisibleItem::parse(raw.get(), &self.id)).collect();
        self.items = self
            .visible
            .iter()
            .filter(|row| !row.inherited)
            .map(|row| (row.item.id.clone(), row.item.clone()))
            .collect();
        for raw in projection.turn_items {
            #[derive(Deserialize)]
            struct Identified<'a> {
                #[serde(borrow)]
                id: Cow<'a, str>,
            }
            // Most items were just read as part of the timeline.
            let is_known =
                serde_json::from_str::<Identified>(raw.get()).is_ok_and(|item| self.items.contains_key(&*item.id));
            if !is_known && let Some(item) = TurnItem::parse(raw.get()) {
                self.items.insert(item.id.clone(), Arc::new(item));
            }
        }
        self.runs = parse_all(projection.runs);
        self.attempts = parse_all(projection.attempts);
        self.nodes = parse_all::<Node>(projection.nodes).into_iter().map(|node| (node.id.clone(), node)).collect();
        self.subagents = parse_all(projection.subagents);
        self.requests = parse_all(projection.runtime_requests);
        self.sequence = snapshot.snapshot_sequence;
        if snapshot.event_log_id.is_some() {
            self.event_log_id = snapshot.event_log_id;
        }
        self.history_cursor = snapshot.history_cursor.filter(|_| snapshot.has_more_history);
        // With a gap, the window starts with the prompt of its newest turn.
        let prompt = self.visible.first().filter(|_| self.visible.len() > 1).map(|row| row.item.ordinal);
        self.gap = snapshot.history_gap_cursor.zip(prompt).map(|(cursor, after)| Gap { cursor, after });
        self.newest_ordinal = snapshot.latest_local_turn_ordinal;
        self.loaded = true;
        Applied::Changed
    }

    /// Adds a page of older work. `cursor` is the one the page was requested with.
    pub fn add_history(&mut self, raw: &str, cursor: &str) -> Applied {
        // A snapshot since the request replaced the thread and its cursor.
        if self.history_cursor().map(|current| &**current) != Some(cursor) {
            return Applied::Unchanged;
        }
        let Ok(page) = serde_json::from_str::<RawHistoryPage>(raw) else {
            return Applied::OutOfSync;
        };
        let mut shown: FxHashSet<(Id, Id)> =
            self.visible.iter().map(|row| (row.source_thread_id.clone(), row.item.id.clone())).collect();
        let mut rows = Vec::with_capacity(page.items.len() + self.visible.len());
        let mut oldest = f64::INFINITY;
        for raw in page.items {
            let Some(mut row) = VisibleItem::parse(raw.get(), &self.id) else {
                continue;
            };
            oldest = oldest.min(row.item.ordinal);
            if !shown.insert((row.source_thread_id.clone(), row.item.id.clone())) {
                continue;
            }
            if !row.inherited {
                // What the stream said since is newer than the page.
                if let Some(known) = self.items.get(&row.item.id) {
                    row.item = known.clone();
                }
                if !self.shows(&row.item) {
                    continue;
                }
                self.items.insert(row.item.id.clone(), row.item.clone());
            }
            rows.push(row);
        }
        for subagent in parse_all::<SubagentRecord>(page.subagents) {
            if !self.subagents.iter().any(|known| known.id == subagent.id) {
                self.subagents.push(subagent);
            }
        }
        let next = page.next_cursor.filter(|_| page.has_more_history);
        if let Some(mut gap) = self.gap.take() {
            // The page ends where the gap does, and can start before the prompt.
            let inside = rows.iter().position(|row| row.item.ordinal > gap.after).unwrap_or(rows.len());
            let prompt = self.visible.iter().position(|row| row.item.ordinal > gap.after).unwrap_or(self.visible.len());
            self.visible.splice(prompt..prompt, rows.drain(inside..));
            match next {
                Some(next) if oldest > gap.after => {
                    gap.cursor = next;
                    self.gap = Some(gap);
                }
                next if oldest < gap.after || next.is_none() => self.history_cursor = next,
                _ => {}
            }
        } else {
            self.history_cursor = next;
        }
        self.visible.splice(0..0, rows);
        Applied::Changed
    }

    fn apply_event(&mut self, event: &RawEvent) -> Applied {
        match &*event.kind {
            "run.created" | "run.updated" => {
                let Some(run) = parse::<Run>(event.payload) else {
                    return Applied::Unchanged;
                };
                let was_queued = self.run(&run.id).is_some_and(|known| known.status == RunStatus::Queued);
                let started = (was_queued && run.status != RunStatus::Queued).then(|| run.id.clone());
                upsert(&mut self.runs, run, |run| &run.id);
                self.hide_rows();
                if let Some(run_id) = started {
                    self.show_queued_prompts(&run_id);
                }
            }
            "run-attempt.created" | "run-attempt.updated" => {
                let Some(attempt) = parse::<Attempt>(event.payload) else {
                    return Applied::Unchanged;
                };
                upsert(&mut self.attempts, attempt, |attempt| &attempt.id);
                self.hide_rows();
            }
            "node.updated" => {
                let Some(node) = parse::<Node>(event.payload) else {
                    return Applied::Unchanged;
                };
                if self.nodes.get(&node.id) == Some(&node) {
                    return Applied::Unchanged;
                }
                self.nodes.insert(node.id.clone(), node);
            }
            "runtime-request.updated" => {
                let Some(request) = parse::<RuntimeRequest>(event.payload) else {
                    return Applied::Unchanged;
                };
                upsert(&mut self.requests, request, |request| &request.id);
            }
            "subagent.updated" => {
                let Some(subagent) = parse::<SubagentRecord>(event.payload) else {
                    return Applied::Unchanged;
                };
                upsert(&mut self.subagents, subagent, |subagent| &subagent.id);
            }
            "turn-item.updated" => return self.update_item(event.payload.get()),
            _ => return Applied::Unchanged,
        }
        Applied::Changed
    }

    fn update_item(&mut self, raw: &str) -> Applied {
        let Some(mut item) = TurnItem::parse(raw) else {
            return Applied::Unchanged;
        };
        let known = self.items.get(&item.id);
        // A collapsed preview must not take away the longer text that already streamed in.
        if let (ItemBody::Reasoning(new), Some(ItemBody::Reasoning(old))) =
            (&mut item.body, known.map(|known| &known.body))
            && new.text_omitted
            && !old.text_omitted
            && old.text.len() > new.text.len()
            && is_preview_of(&new.text, &old.text)
        {
            new.text = old.text.clone();
        }
        if known.is_none() && self.is_unloaded_history(&item) {
            return Applied::Unchanged;
        }
        if self.history_cursor.is_some() && self.newest_ordinal.is_none_or(|newest| item.ordinal > newest) {
            self.newest_ordinal = Some(item.ordinal);
        }
        let was_interrupt_request = known.is_some_and(|known| known.body == ItemBody::InterruptRequest);
        let item = Arc::new(item);
        self.items.insert(item.id.clone(), item.clone());
        // Interrupt requests decide whether other items show.
        if was_interrupt_request || item.body == ItemBody::InterruptRequest {
            self.hide_rows();
        }
        if self.shows(&item) {
            self.place(item);
        } else {
            self.visible.retain(|row| row.item.id != item.id);
        }
        Applied::Changed
    }

    fn append_text(&mut self, delta: &RawTextDelta) -> Applied {
        let item_id = if delta.target == "turn-item" { Some(&delta.id) } else { delta.mirror_item_id.as_ref() };
        // Messages and plans that no item mirrors are not shown.
        let Some(item_id) = item_id else {
            return Applied::Unchanged;
        };
        let Some(known) = self.items.get(item_id) else {
            return Applied::OutOfSync;
        };
        let record_matches = match (&*delta.target, &known.body) {
            ("turn-item", _) => true,
            ("message", ItemBody::AssistantMessage(message)) => message.message_id == delta.id,
            ("plan", ItemBody::ProposedPlan(plan)) => plan.plan_id == delta.id,
            _ => false,
        };
        let text = known.streaming_text().filter(|_| known.status == ItemStatus::Running);
        let Some(text) = text.filter(|text| record_matches && utf16_len(text) == delta.offset) else {
            return Applied::OutOfSync;
        };
        let text: Arc<str> = [text, &*delta.chunk].concat().into();
        let mut item = TurnItem::clone(known);
        match &mut item.body {
            ItemBody::AssistantMessage(message) if message.streaming => {
                message.text = text;
                message.streaming = !delta.done;
            }
            ItemBody::Reasoning(reasoning) if reasoning.streaming => {
                reasoning.text = text;
                reasoning.streaming = !delta.done;
            }
            ItemBody::ProposedPlan(plan) if plan.streaming => {
                plan.markdown = text;
                plan.streaming = !delta.done;
            }
            _ => return Applied::OutOfSync,
        }
        item.updated_at = delta.mirror_updated_at.or(delta.updated_at).unwrap_or(delta.occurred_at);
        if delta.done {
            item.status = ItemStatus::Completed;
            item.completed_at = Some(item.updated_at);
        }
        let item = Arc::new(item);
        self.items.insert(item.id.clone(), item.clone());
        if self.shows(&item) {
            self.place(item);
        }
        Applied::Changed
    }

    /// Puts an item where its ordinal says, replacing its previous version.
    fn place(&mut self, item: Arc<TurnItem>) {
        // Streamed updates land on the newest rows.
        if let Some(index) = self.visible.iter().rposition(|row| row.item.id == item.id) {
            let row = &mut self.visible[index];
            if !row.inherited && row.item.ordinal == item.ordinal {
                row.item = item;
                return;
            }
            self.visible.remove(index);
        }
        let is_later = |row: &VisibleItem| {
            !row.inherited && row.item.ordinal.total_cmp(&item.ordinal).then_with(|| row.item.id.cmp(&item.id)).is_gt()
        };
        // Usually nothing is later.
        let index = match self.visible.iter().rposition(|row| !row.inherited) {
            Some(last) if is_later(&self.visible[last]) => self.visible.iter().position(is_later),
            _ => None,
        };
        let row = VisibleItem {
            inherited: false,
            source_thread_id: item.thread_id.clone().unwrap_or_else(|| self.id.clone()),
            item,
        };
        self.visible.insert(index.unwrap_or(self.visible.len()), row);
    }

    /// Whether the timeline shows the item at all.
    fn shows(&self, item: &TurnItem) -> bool {
        let Some(run_id) = item.run_id.as_deref() else {
            return true;
        };
        if let Some(run) = self.run(run_id) {
            let is_held =
                run.status == RunStatus::Queued || (run.status == RunStatus::Cancelled && run.started_at.is_none());
            match &item.body {
                _ if run.status == RunStatus::RolledBack => return false,
                ItemBody::UserMessage(message) if is_held && message.input_intent == InputIntent::QueuedTurn => {
                    return false;
                }
                _ => {}
            }
        }
        // A replaced attempt ends like an interrupted one, though nobody stopped it.
        let ended_by_replacement = matches!(item.body, ItemBody::InterruptResult(_))
            && item.node_id.is_some()
            && self.attempts.iter().any(|attempt| {
                attempt.status == RunStatus::Superseded
                    && &*attempt.run_id == run_id
                    && attempt.root_node_id == item.node_id
            })
            && !self.items.values().any(|other| {
                other.body == ItemBody::InterruptRequest
                    && other.status != ItemStatus::Cancelled
                    && other.run_id.as_deref() == Some(run_id)
            });
        !ended_by_replacement
    }

    fn hide_rows(&mut self) {
        let mut visible = std::mem::take(&mut self.visible);
        visible.retain(|row| row.inherited || self.shows(&row.item));
        self.visible = visible;
    }

    /// A queued prompt joins the timeline once its run starts.
    fn show_queued_prompts(&mut self, run_id: &str) {
        let prompts: Vec<Arc<TurnItem>> = self
            .items
            .values()
            .filter(|item| {
                item.run_id.as_deref() == Some(run_id)
                    && matches!(&item.body, ItemBody::UserMessage(message) if message.input_intent == InputIntent::QueuedTurn)
                    && self.shows(item)
            })
            .cloned()
            .collect();
        for prompt in prompts {
            self.place(prompt);
        }
    }

    /// Updates can concern turns before the loaded window. They come with their history page.
    fn is_unloaded_history(&self, item: &TurnItem) -> bool {
        if let Some(gap) = &self.gap
            && item.ordinal > gap.after
        {
            let mut after = self.visible.iter().filter(|row| !row.inherited && row.item.ordinal > gap.after);
            return after.next().is_some_and(|row| item.ordinal < row.item.ordinal);
        }
        if self.history_cursor.is_none() {
            return false;
        }
        if let Some(run_id) = item.run_id.as_deref() {
            // Items of an unfinished run are new, whatever ordinal the run got when it was queued.
            if self.run(run_id).is_some_and(|run| run.status.is_unfinished()) {
                return false;
            }
            let is_loaded = self.visible.iter().any(|row| {
                !row.inherited && row.item.run_id.as_deref() == Some(run_id) && row.item.ordinal <= item.ordinal
            });
            if is_loaded {
                return false;
            }
        }
        if self.newest_ordinal.is_some_and(|newest| item.ordinal <= newest) {
            return true;
        }
        let oldest =
            self.visible.iter().filter(|row| !row.inherited).map(|row| row.item.ordinal).min_by(f64::total_cmp);
        oldest.is_some_and(|oldest| item.ordinal < oldest)
    }
}

fn utf16_len(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.encode_utf16().count() }
}

/// Whether a shortened text is the start of the full one, whitespace aside.
fn is_preview_of(preview: &str, text: &str) -> bool {
    let preview = preview.strip_suffix('…').unwrap_or(preview);
    let mut words = text.split_whitespace();
    let mut expected = preview.split_whitespace().peekable();
    while let Some(word) = expected.next() {
        let Some(actual) = words.next() else {
            return false;
        };
        let matches = if expected.peek().is_some() { actual == word } else { actual.starts_with(word) };
        if !matches {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: &str = "2026-01-01T00:00:00.000Z";

    fn item(id: &str, run: &str, ordinal: u32, extra: &str) -> String {
        format!(
            r#"{{"id":"{id}","threadId":"t","runId":"{run}","nodeId":"n","ordinal":{ordinal},"status":"completed","updatedAt":"{AT}",{extra}}}"#
        )
    }

    fn reply(id: &str, run: &str, ordinal: u32) -> String {
        item(
            id,
            run,
            ordinal,
            &format!(r#""type":"assistant_message","messageId":"m-{id}","text":"{id}","streaming":false"#),
        )
    }

    fn row(item: &str) -> String {
        format!(r#"{{"position":0,"visibility":"local","sourceThreadId":"t","item":{item}}}"#)
    }

    fn run(id: &str, status: &str) -> String {
        let started = if status == "queued" { "null".into() } else { format!("\"{AT}\"") };
        format!(r#"{{"id":"{id}","status":"{status}","requestedAt":"{AT}","startedAt":{started}}}"#)
    }

    fn state(runs: &[String], items: &[String], more: bool) -> ThreadState {
        let rows: Vec<String> = items.iter().map(|item| row(item)).collect();
        let mut state = ThreadState::new("t".into());
        let snapshot = format!(
            r#"{{"kind":"snapshot","snapshotSequence":10,"eventLogId":"log","hasMoreHistory":{more},"historyCursor":{},
                "latestLocalTurnOrdinal":null,"projection":{{"runs":[{}],"turnItems":[{}],"visibleTurnItems":[{}]}}}}"#,
            if more { "\"c1\"" } else { "null" },
            runs.join(","),
            items.join(","),
            rows.join(","),
        );
        assert_eq!(state.apply(&snapshot), Applied::Changed);
        state
    }

    fn event(sequence: u64, kind: &str, payload: &str) -> String {
        format!(
            r#"{{"kind":"event","sequence":{sequence},"event":{{"type":"{kind}","threadId":"t","occurredAt":"{AT}","payload":{payload}}}}}"#
        )
    }

    fn ids(state: &ThreadState) -> Vec<&str> {
        state.visible.iter().map(|row| &*row.item.id).collect()
    }

    #[test]
    fn finished_tools_may_have_changed_files() {
        let command = |id: &str, ordinal, status: &str| {
            item(id, "r", ordinal, r#""type":"command_execution","input":"ls""#)
                .replace(r#""status":"completed""#, &format!(r#""status":"{status}""#))
        };
        let items = [command("a", 1, "running"), command("b", 2, "completed"), reply("c", "r", 3)];
        let mut state = state(&[run("r", "running")], &items, false);
        assert!(matches!(state.visible[0].item.body, ItemBody::Command(_)));
        assert_eq!(state.last_work(), Some(("b".into(), 1)));
        state.apply(&event(11, "turn-item.updated", &command("d", 4, "running")));
        assert_eq!(state.last_work(), Some(("b".into(), 1)), "what comes after it is not done yet");
        state.apply(&event(12, "turn-item.updated", &command("a", 1, "failed")));
        assert_eq!(state.last_work(), Some(("b".into(), 0)));
    }

    #[test]
    fn items_are_replaced_appended_and_inserted_by_ordinal() {
        let mut state = state(&[run("r", "running")], &[reply("a", "r", 1), reply("c", "r", 3)], false);
        assert_eq!(state.apply(&event(11, "turn-item.updated", &reply("d", "r", 4))), Applied::Changed);
        assert_eq!(state.apply(&event(12, "turn-item.updated", &reply("b", "r", 2))), Applied::Changed);
        assert_eq!(ids(&state), ["a", "b", "c", "d"]);
        state.apply(&event(13, "turn-item.updated", &reply("a", "r", 5)));
        assert_eq!(ids(&state), ["b", "c", "d", "a"], "a new ordinal moves the item");
        assert_eq!(
            state.apply(&event(13, "turn-item.updated", &reply("e", "r", 6))),
            Applied::Unchanged,
            "already seen"
        );
        assert_eq!(state.resume_point(), Some((13, Some("log"))));
        assert_eq!(state.apply(&event(14, "something.new", "{}")), Applied::Unchanged);
        assert_eq!(state.resume_point(), Some((14, Some("log"))));
    }

    #[test]
    fn text_deltas_append_and_finish() {
        let streaming =
            item("a", "r", 1, r#""type":"assistant_message","messageId":"m","text":"héé 😀","streaming":true"#)
                .replace("completed", "running");
        let mut state = state(&[run("r", "running")], &[streaming], false);
        let delta = |sequence: u64, offset: usize, chunk: &str, done: bool| {
            format!(
                r#"{{"kind":"text-delta","sequence":{sequence},"target":"message","id":"m","mirrorItemId":"a","offset":{offset},"chunk":"{chunk}","occurredAt":"{AT}","done":{done}}}"#
            )
        };
        assert_eq!(state.apply(&delta(11, 6, " x", false)), Applied::Changed);
        assert_eq!(state.apply(&delta(12, 8, "y", true)), Applied::Changed);
        let item = &state.visible[0].item;
        assert_eq!((&**item.streaming_text().unwrap(), item.status), ("héé 😀 xy", ItemStatus::Completed));
        assert_eq!(state.apply(&delta(13, 9, "z", false)), Applied::OutOfSync, "a finished text does not grow");
        assert_eq!(state.resume_point().unwrap().0, 12);
    }

    #[test]
    fn queued_prompts_wait_for_their_run() {
        let prompt =
            item("p", "q", 2, r#""type":"user_message","messageId":"m","inputIntent":"queued_turn","text":"next""#);
        let mut state = state(&[run("r", "running")], &[reply("a", "r", 1)], false);
        state.apply(&event(11, "run.created", &run("q", "queued")));
        state.apply(&event(12, "turn-item.updated", &prompt));
        assert_eq!(ids(&state), ["a"]);
        state.apply(&event(13, "run.updated", &run("q", "running")));
        assert_eq!(ids(&state), ["a", "p"]);
        state.apply(&event(14, "run.updated", &run("q", "rolled_back")));
        assert_eq!(ids(&state), ["a"]);
    }

    #[test]
    fn updates_before_the_loaded_window_are_left_to_history() {
        let runs = [run("old", "completed"), run("r", "completed")];
        let mut state = state(&runs, &[reply("c", "r", 30), reply("d", "r", 40)], true);
        assert_eq!(state.apply(&event(11, "turn-item.updated", &reply("a", "old", 10))), Applied::Unchanged);
        assert_eq!(state.apply(&event(12, "turn-item.updated", &reply("e", "r", 50))), Applied::Changed);
        let page = format!(
            r#"{{"items":[{},{},{}],"nextCursor":"c2","hasMoreHistory":true}}"#,
            row(&reply("a", "old", 10)),
            row(&reply("b", "old", 20)),
            row(&reply("c", "r", 30))
        );
        assert_eq!(state.add_history(&page, "stale"), Applied::Unchanged);
        assert_eq!(state.add_history(&page, "c1"), Applied::Changed);
        assert_eq!(ids(&state), ["a", "b", "c", "d", "e"]);
        assert_eq!(state.history_cursor().map(|cursor| &**cursor), Some("c2"));
    }

    #[test]
    fn a_long_turn_shows_its_prompt_before_the_work_in_between_loads() {
        let prompt =
            item("p", "r", 10, r#""type":"user_message","messageId":"m","inputIntent":"turn_start","text":"go""#);
        let mut state = ThreadState::new("t".into());
        state.replace(&format!(
            r#"{{"snapshotSequence":10,"hasMoreHistory":true,"historyCursor":"top","historyGapCursor":"gap",
                "projection":{{"runs":[{}],"visibleTurnItems":[{},{}]}}}}"#,
            run("r", "running"),
            row(&prompt),
            row(&reply("d", "r", 40)),
        ));
        assert_eq!(
            state.apply(&event(11, "turn-item.updated", &reply("c", "r", 30))),
            Applied::Unchanged,
            "in the gap"
        );
        assert_eq!(state.apply(&event(12, "turn-item.updated", &reply("e", "r", 50))), Applied::Changed);
        let page = |items: &[String], next: &str| {
            let rows: Vec<String> = items.iter().map(|item| row(item)).collect();
            format!(r#"{{"items":[{}],"nextCursor":"{next}","hasMoreHistory":true}}"#, rows.join(","))
        };
        assert_eq!(state.add_history(&page(&[reply("c", "r", 30)], "gap2"), "gap"), Applied::Changed);
        assert_eq!(ids(&state), ["p", "c", "d", "e"]);
        let rest = [reply("a", "old", 5), prompt.clone(), reply("b", "r", 20)];
        assert_eq!(state.add_history(&page(&rest, "top2"), "gap2"), Applied::Changed);
        assert_eq!(ids(&state), ["a", "p", "b", "c", "d", "e"]);
        assert_eq!(state.history_cursor().map(|cursor| &**cursor), Some("top2"));
    }

    #[test]
    fn replaced_attempts_do_not_look_stopped() {
        let result = item("x", "r", 2, r#""type":"run_interrupt_result""#);
        let mut state = state(&[run("r", "running")], &[reply("a", "r", 1), result], false);
        assert_eq!(ids(&state), ["a", "x"]);
        let attempt = r#"{"id":"at","runId":"r","rootNodeId":"n","status":"superseded"}"#;
        state.apply(&event(11, "run-attempt.updated", attempt));
        assert_eq!(ids(&state), ["a"]);
    }

    #[test]
    fn reasoning_previews_keep_the_streamed_text() {
        let thought = |text: &str, omitted: bool| {
            item(
                "a",
                "r",
                1,
                &format!(r#""type":"reasoning","text":"{text}","textOmitted":{omitted},"streaming":false"#),
            )
        };
        let mut state = state(&[run("r", "running")], &[thought("One  two three four", false)], false);
        state.apply(&event(11, "turn-item.updated", &thought("One two thr…", true)));
        assert_eq!(&**state.visible[0].item.streaming_text().unwrap(), "One  two three four");
        state.apply(&event(12, "turn-item.updated", &thought("Other", true)));
        assert_eq!(&**state.visible[0].item.streaming_text().unwrap(), "Other");
    }
}
