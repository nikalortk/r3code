//! The rows of a thread's list.
//!
//! [`Timeline`] holds what depends on the thread alone. [`Timeline::rows`] adds what the user
//! opened, in one pass over the entries, so that a click never waits for anything else.

use std::{
    ops::{Deref, Range},
    sync::Arc,
};

use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    Icon,
    agent::Agent,
    entry::{Body, Cache, Entry, IdleCompaction, Page, Prompt, Reply},
    summary, t3,
    turns::{Fold, INLINE_SUBAGENTS, Runs, Turns},
    work::{Status, ViewedImage, Work},
};
use crate::{
    markdown::{Block, Document},
    model::{Id, ItemBody, ItemStatus, RunStatus, TurnItem},
    thread::ThreadState,
    time::{Ts, tokens},
};

/// Shared data that only equals itself, which keeps comparing rows cheap.
#[derive(Debug)]
pub struct Same<T: ?Sized>(pub Arc<T>);

impl<T: ?Sized> Clone for Same<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}

impl<T: ?Sized> PartialEq for Same<T> {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl<T: ?Sized> Deref for Same<T> {
    type Target = T;

    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T: ?Sized> From<&Arc<T>> for Same<T> {
    fn from(shared: &Arc<T>) -> Self {
        Self(shared.clone())
    }
}

/// Something a click opens, by the turn, attempt or entry it belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Toggle {
    Turn(Id),
    Attempt(Id),
    /// A run of steps, by its first one.
    Group(Id),
    /// The subagents of a turn beyond the first few.
    Agents(Id),
    /// One step's details, or the whole text of a long prompt.
    Entry(Id),
    /// All of a long command. This only matters inside of a step's details.
    Command(Id),
}

pub type Open = FxHashSet<Toggle>;

/// Tells rows apart across versions of a timeline.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct RowId {
    pub owner: Id,
    pub part: Part,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    Entry,
    Block(u32),
    Meta,
    Fold,
    Attempt,
    Group,
    Details,
    Images,
    More,
    /// The line that says for how long the agent has worked. There is only one.
    Working,
    /// What the agent is doing right now. There is only one.
    Activity,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: RowId,
    pub kind: Kind,
    /// Space below, in pixels.
    pub below: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Prompt {
        prompt: Same<Prompt>,
        item: Same<TurnItem>,
        open: bool,
        /// The user sent several in a row, which share one block.
        joins_previous: bool,
        joins_next: bool,
        /// The prompt above steered the agent too, so that the label shows once.
        continues_steer: bool,
    },
    /// One paragraph, list or other block of a reply. Long replies only lay out what shows.
    Block {
        block: Same<Block>,
        /// The reply's id, by which its rows show their meta line together.
        reply: Id,
        is_first: bool,
    },
    Meta {
        reply: Same<Reply>,
        item: Same<TurnItem>,
        id: Id,
        /// Tools followed the reply, so the line stands below them and always shows.
        after_tools: bool,
    },
    /// Says that a reply that is not its turn's last one was cut off.
    Interrupted,
    Fold {
        label: Arc<str>,
        toggle: Toggle,
        open: bool,
        created_at: Ts,
        /// Subagents that still run, though the turn is over.
        agents: usize,
    },
    Attempt {
        label: Arc<str>,
        toggle: Toggle,
        open: bool,
    },
    Working {
        since: Option<Ts>,
        compacting: bool,
    },
    Work {
        work: Same<Work>,
        created_at: Ts,
        toggle: Toggle,
        open: bool,
        is_running: bool,
        /// A line of an open group.
        nested: bool,
    },
    Approval(Same<Work>),
    Details {
        work: Same<Work>,
        is_running: bool,
        place: Place,
    },
    Group(Group),
    /// The agent works, but on nothing that has a line of its own.
    Thinking {
        toggle: Option<Toggle>,
        open: bool,
        /// Subagents whose results the agent waits for.
        waiting_on: usize,
        is_live: bool,
    },
    Compaction(Compaction),
    Images(Vec<ViewedImage>),
    Subagent(Arc<Agent>),
    MoreSubagents {
        toggle: Toggle,
        count: usize,
        open: bool,
    },
    Event {
        item: Same<TurnItem>,
        inherited: bool,
    },
    Page(Same<Page>),
    Plan {
        document: Same<Document>,
        toggle: Toggle,
        open: bool,
    },
}

/// Where a step's details stand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Below a step with a line of its own.
    Alone,
    /// Below a line of an open group.
    InGroup,
    /// Instead of the lines of an open group, which has nothing but thoughts.
    InsteadOfLines,
}

/// A run of steps in one line.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub works: Vec<Same<Work>>,
    pub toggle: Toggle,
    pub open: bool,
    pub created_at: Ts,
    /// The last step went wrong.
    pub failed: bool,
    /// Set while the agent is at it.
    pub live: Option<Live>,
}

impl Group {
    /// "Read 3 files and ran 2 commands"
    pub fn label(&self) -> Arc<str> {
        match self.works.as_slice() {
            [only] if !only.is_tool() => only.label.clone(),
            works => summary::label(&works.iter().map(|work| &**work).collect::<Vec<_>>()).into(),
        }
    }

    pub fn icon(&self) -> Icon {
        summary::icon(&self.works.iter().map(|work| &**work).collect::<Vec<_>>())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Live {
    /// The step the line names.
    pub work: Same<Work>,
    pub thought: Option<Same<Work>>,
    pub is_active: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Compaction {
    pub label: Arc<str>,
    /// How full the context was before and after.
    pub tokens: Option<(Arc<str>, Arc<str>)>,
    pub failure: Option<Arc<str>>,
    pub failed: bool,
    pub is_active: bool,
}

/// A thread's entries, with everything about their rows that does not depend on what is open.
#[derive(Debug)]
pub struct Timeline {
    entries: Vec<Entry>,
    /// Prompts the agent has not read yet. They wait below everything else.
    pending: Vec<Entry>,
    turns: Turns,
    runs: Runs,
    since: Option<Ts>,
    /// Approvals the user has not answered.
    approvals: FxHashSet<usize>,
    compactions: Compactions,
    waiting_on: usize,
    /// Runs that answered with a page, so that an empty reply needs no words.
    pages: FxHashSet<Id>,
    /// By the entries that started them.
    agents: FxHashMap<Id, Arc<Agent>>,
}

#[derive(Debug, Default)]
struct Compactions {
    /// Runs of a `/compact` prompt, with T3 Code's reason if it sent the prompt itself.
    prompted: FxHashMap<Id, Option<IdleCompaction>>,
    /// Runs with a compaction of their own.
    compacted: FxHashSet<Id>,
    is_active: bool,
    /// The run in progress was only there to compact, and has.
    is_finished: bool,
    /// The `/compact` run in progress.
    running: Option<Id>,
    /// Set when it holds back a prompt of the user. The working line then says so.
    on_return: Option<Id>,
}

impl Timeline {
    pub fn new(thread: &ThreadState, cache: &mut Cache, workspace_root: Option<&Arc<str>>) -> Self {
        let all = cache.entries(thread, workspace_root);
        let is_working = |run: &&crate::model::Run| {
            matches!(run.status, RunStatus::Preparing | RunStatus::Starting | RunStatus::Running | RunStatus::Waiting)
        };
        let running = thread.runs.iter().rfind(is_working);
        let latest = thread.runs.iter().rfind(|run| run.status != RunStatus::Queued);
        let unsettled = running.or(latest.filter(|run| run.completed_at.is_none()));
        let cut_off =
            thread.history_cursor().and_then(|_| thread.run(all.iter().find_map(|entry| entry.run_id.as_ref())?));
        let runs = Runs {
            unsettled: unsettled.map(|run| run.id.clone()),
            is_working: running.is_some(),
            latest: latest.cloned(),
            cut_off: cut_off.filter(|run| run.completed_at.is_some()).cloned(),
        };
        let since = running.and_then(|run| run.work_started_at.or(run.started_at).or(run.requested_at));
        let is_pending = |entry: &Entry| {
            entry.prompt().is_some_and(|prompt| prompt.is_steer && prompt.is_pending) && entry.run_id == runs.unsettled
        };
        let (pending, entries): (Vec<Entry>, Vec<Entry>) = all.into_iter().partition(is_pending);
        let entries = without_repetition(entries);
        let turns = Turns::new(&entries, &runs);
        let is_open = |id: &Id| {
            thread.requests.iter().any(|request| request.id == *id && request.status.as_deref() == Some("pending"))
        };
        let approvals = entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| matches!(&entry.item.body, ItemBody::Approval(approval) if approval.request_id.as_ref().is_some_and(is_open)))
            .map(|(index, _)| index)
            .collect();
        let pages =
            entries.iter().filter(|entry| matches!(entry.body, Body::Page(_))).filter_map(|entry| entry.run_id.clone());
        let agents = entries.iter().filter_map(|entry| {
            let ItemBody::Subagent(subagent) = &entry.item.body else { return None };
            let record = thread.subagents.iter().find(|record| Some(&record.id) == subagent.subagent_id.as_ref());
            Some((entry.id.clone(), Arc::new(Agent::new(&entry.item, subagent, record))))
        });
        Self {
            agents: agents.collect(),
            pages: pages.collect(),
            compactions: Compactions::new(&entries, &runs),
            waiting_on: waiting_on(&entries, &runs),
            entries,
            pending,
            turns,
            runs,
            since,
            approvals,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty() && self.pending.is_empty()
    }

    pub fn is_working(&self) -> bool {
        self.runs.is_working
    }

    /// Whether the agent could go on where it was stopped.
    pub fn can_resume(&self) -> bool {
        let Some(run) = self.runs.latest.as_ref().filter(|_| !self.runs.is_working && self.approvals.is_empty()) else {
            return false;
        };
        let hit_limit = |entry: &Entry| match &entry.item.body {
            ItemBody::Error(error) => entry.run_id.as_ref() == Some(&run.id) && error.failure.is_usage_limit(),
            _ => false,
        };
        match run.status {
            RunStatus::Interrupted => true,
            RunStatus::Failed => self.entries.iter().rev().any(hit_limit),
            _ => false,
        }
    }

    /// The latest reply, while the agent is writing it.
    pub fn is_streaming(&self) -> bool {
        self.entries.last().and_then(Entry::reply).is_some_and(|reply| reply.streaming)
    }

    /// Finds a reply by the id that its rows carry.
    pub fn reply(&self, id: &Id) -> Option<&Arc<Reply>> {
        self.entries.iter().rfind(|entry| entry.id == *id)?.reply()
    }

    pub fn rows(&self, open: &Open) -> Vec<Row> {
        Builder::new(self, open).build()
    }

    fn is_active_run(&self, run_id: Option<&Id>) -> bool {
        run_id.is_some_and(|run_id| self.turns.active.contains(run_id))
    }

    /// Whether the entry is what the agent is doing right now.
    fn is_running_now(&self, entry: &Entry) -> bool {
        self.runs.is_working && entry.is_running() && entry.run_id.is_some() && entry.run_id == self.runs.unsettled
    }

    /// Whether the entry always gets a line of its own instead of joining a group.
    fn stands_alone(&self, index: usize) -> bool {
        let entry = &self.entries[index];
        match &entry.item.body {
            ItemBody::Error(_) => entry.item.status == ItemStatus::Failed,
            ItemBody::SystemNotice(_) | ItemBody::TodoList(_) => true,
            ItemBody::Notification(notification) => {
                let joins = self.runs.is_working
                    && self.is_active_run(entry.run_id.as_ref())
                    && notification.is_command_completion();
                !joins
            }
            ItemBody::Approval(_) => self.approvals.contains(&index),
            ItemBody::UserInput(input) => input.question_answer.is_some(),
            _ => false,
        }
    }
}

/// Drops empty replies next to real ones, and calls that only started a subagent with its own card.
fn without_repetition(mut entries: Vec<Entry>) -> Vec<Entry> {
    let is_blank = |entry: &Entry| entry.reply().is_some_and(|reply| reply.is_blank() && !reply.streaming);
    if entries.iter().any(is_blank) {
        let answered: FxHashSet<Id> = entries
            .iter()
            .filter(|entry| entry.reply().is_some_and(|reply| !reply.is_blank()))
            .filter_map(|entry| entry.run_id.clone())
            .collect();
        entries.retain(|entry| {
            !(is_blank(entry) && entry.run_id.as_ref().is_some_and(|run_id| answered.contains(run_id)))
        });
    }
    let last = entries.len().saturating_sub(1);
    for (index, entry) in entries.iter_mut().enumerate() {
        entry.moved_on = index != last && entry.work().is_some_and(|work| work.is_reasoning() && work.is_running());
    }
    let started: FxHashSet<(Id, Id)> = entries
        .iter()
        .filter_map(|entry| match &entry.item.body {
            ItemBody::Subagent(subagent) if subagent.origin.as_deref() == Some("app_owned") => {
                Some((entry.run_id.clone()?, subagent.subagent_id.clone()?))
            }
            _ => None,
        })
        .collect();
    if started.is_empty() {
        return entries;
    }
    entries.retain(|entry| {
        let (Some(work), ItemBody::DynamicTool(tool), Some(run_id)) = (entry.work(), &entry.item.body, &entry.run_id)
        else {
            return true;
        };
        let is_delegation = work.t3_tool.is_some_and(|tool| tool.summary == "delegate")
            && !work.failed
            && matches!(entry.item.status, ItemStatus::Running | ItemStatus::Completed);
        let task_id = || t3::result_data(&tool.output)?.get("taskId")?.as_str().map(Id::from);
        !(is_delegation && task_id().is_some_and(|task_id| started.contains(&(run_id.clone(), task_id))))
    });
    entries
}

/// Subagents that run at the end of the current run, after which the agent has nothing else to do.
fn waiting_on(entries: &[Entry], runs: &Runs) -> usize {
    let Some(unsettled) = &runs.unsettled else {
        return 0;
    };
    let is_own = |entry: &&Entry| entry.run_id.as_ref() == Some(unsettled);
    entries
        .iter()
        .rev()
        .filter(|entry| !(is_own(entry) && entry.reply().is_some_and(|reply| !reply.streaming)))
        .take_while(|entry| is_own(entry) && matches!(entry.body, Body::Subagent))
        .filter(|entry| entry.is_live_subagent())
        .count()
}

impl Compactions {
    fn new(entries: &[Entry], runs: &Runs) -> Self {
        let mut prompted = FxHashMap::default();
        let mut compacted = FxHashSet::default();
        let mut is_running = false;
        for entry in entries {
            let Some(run_id) = &entry.run_id else {
                continue;
            };
            if let Some(reason) = entry.prompt().and_then(|prompt| prompt.compaction) {
                prompted.insert(run_id.clone(), reason);
            } else if entry.is_compaction() {
                compacted.insert(run_id.clone());
                is_running |= runs.is_working && entry.is_running() && Some(run_id) == runs.unsettled.as_ref();
            }
        }
        let current = runs.unsettled.as_ref().filter(|run_id| runs.is_working && prompted.contains_key(*run_id));
        let has_compacted = current.is_some_and(|run_id| compacted.contains(run_id)) && !is_running;
        let is_other_work = |entry: &Entry| {
            entry.run_id.as_ref() == current
                && !entry.is_compaction()
                && entry.prompt().is_none_or(|prompt| prompt.compaction.is_none())
        };
        let running = current.filter(|_| !has_compacted).cloned();
        let on_return = running.clone().filter(|run_id| prompted[run_id] == Some(IdleCompaction::OnReturn));
        Self {
            is_active: is_running || running.is_some(),
            is_finished: has_compacted && !entries.iter().any(is_other_work),
            running,
            on_return,
            prompted,
            compacted,
        }
    }

    fn hides_working_line(&self) -> bool {
        self.is_finished || (self.running.is_some() && self.on_return.is_none())
    }
}

/// The steps at the end of the response in progress.
#[derive(Default)]
struct Tail<'a> {
    entries: Range<usize>,
    steps: Vec<&'a Entry>,
    /// Where their line stands: the last step that shows.
    placement: Option<usize>,
    group: Option<Group>,
    /// The last step failed and nothing runs, so the agent is thinking about it.
    failed: Option<Group>,
}

/// A reply whose meta line may have to move below the tools after it.
struct PendingMeta<'a> {
    entry: &'a Entry,
    at: usize,
    has_tools: bool,
    after_tools: Option<usize>,
}

struct Builder<'a> {
    timeline: &'a Timeline,
    open: &'a Open,
    rows: Vec<Row>,
    folded: Vec<bool>,
    folded_attempt: Vec<bool>,
    folds: FxHashMap<usize, &'a Fold>,
    attempt_folds: FxHashMap<usize, &'a Fold>,
    /// Subagents that still run, by turn.
    agents: FxHashMap<&'a Id, usize>,
    more_agents: FxHashMap<usize, (Toggle, usize, bool)>,
    meta: Option<PendingMeta<'a>>,
    compaction: Option<(usize, Option<&'a Id>)>,
    has_activity: bool,
}

impl<'a> Builder<'a> {
    fn new(timeline: &'a Timeline, open: &'a Open) -> Self {
        let count = timeline.entries.len();
        let mut builder = Self {
            timeline,
            open,
            rows: Vec::with_capacity(count + count / 2),
            folded: vec![false; count],
            folded_attempt: vec![false; count],
            folds: timeline.turns.folds.iter().map(|fold| (fold.anchor, fold)).collect(),
            attempt_folds: timeline.turns.attempt_folds.iter().map(|fold| (fold.anchor, fold)).collect(),
            agents: FxHashMap::default(),
            more_agents: FxHashMap::default(),
            meta: None,
            compaction: None,
            has_activity: false,
        };
        for index in &timeline.turns.repeated {
            builder.folded[*index] = true;
        }
        for fold in timeline.turns.folds.iter().filter(|fold| !open.contains(&Toggle::Turn(fold.key.clone()))) {
            fold.hidden.iter().for_each(|index| builder.folded[*index] = true);
        }
        for fold in
            timeline.turns.attempt_folds.iter().filter(|fold| !open.contains(&Toggle::Attempt(fold.key.clone())))
        {
            fold.hidden.iter().for_each(|index| builder.folded_attempt[*index] = true);
        }
        for index in &timeline.approvals {
            builder.show(*index);
        }
        builder.fold_subagents();
        builder
    }

    fn show(&mut self, index: usize) {
        self.folded[index] = false;
        self.folded_attempt[index] = false;
    }

    fn is_shown(&self, index: usize) -> bool {
        !self.folded[index] && !self.folded_attempt[index]
    }

    /// Shows a few subagents of every turn and leaves the others to a line that opens.
    fn fold_subagents(&mut self) {
        let entries = &self.timeline.entries;
        for turn in &self.timeline.turns.turns {
            let subagents =
                || turn.entries.iter().copied().filter(|index| matches!(entries[*index].body, Body::Subagent));
            if subagents().next().is_none() {
                continue;
            }
            let (mut running, mut settled) = (Vec::new(), Vec::new());
            for index in subagents() {
                // These need the user, or tell what went wrong.
                if matches!(entries[index].item.status, ItemStatus::Failed | ItemStatus::Waiting) {
                    self.show(index);
                } else if self.is_shown(index) {
                    if entries[index].is_live_subagent() { running.push(index) } else { settled.push(index) }
                }
            }
            self.agents.insert(&turn.key, subagents().filter(|index| entries[*index].is_live_subagent()).count());
            running.append(&mut settled);
            if running.len() <= INLINE_SUBAGENTS {
                continue;
            }
            let toggle = Toggle::Agents(turn.key.clone());
            let is_open = self.open.contains(&toggle);
            let more = &running[INLINE_SUBAGENTS..];
            if !is_open {
                more.iter().for_each(|index| self.folded[*index] = true);
            }
            let count = more.len();
            if let Some(last) = subagents().rfind(|index| self.is_shown(*index)) {
                self.more_agents.insert(last, (toggle, count, is_open));
            }
        }
    }

    fn push(&mut self, owner: &Id, part: Part, kind: Kind) {
        self.rows.push(Row { id: RowId { owner: owner.clone(), part }, kind, below: 0.0 });
    }

    /// Notes that a step's line follows a reply of the same run, whose meta line then moves below.
    fn follow(&mut self, run_id: Option<&Id>, is_tool: bool) {
        if let Some(meta) = &mut self.meta
            && meta.entry.run_id.is_some()
            && meta.entry.run_id.as_ref() == run_id
        {
            meta.has_tools |= is_tool;
            if meta.has_tools {
                meta.after_tools = Some(self.rows.len());
            }
        }
    }

    fn place_meta(&mut self) {
        let Some(meta) = self.meta.take() else {
            return;
        };
        if let Body::Reply(reply) = &meta.entry.body {
            let kind = Kind::Meta {
                reply: reply.into(),
                item: (&meta.entry.item).into(),
                id: meta.entry.id.clone(),
                after_tools: meta.after_tools.is_some(),
            };
            let row = Row { id: RowId { owner: meta.entry.id.clone(), part: Part::Meta }, kind, below: 0.0 };
            self.rows.insert(meta.after_tools.unwrap_or(meta.at), row);
        }
    }

    fn build(mut self) -> Vec<Row> {
        let timeline = self.timeline;
        let entries = &timeline.entries;
        let header = timeline.turns.header;
        let mut tail = self.tail();
        let mut index = 0;
        while index < entries.len() {
            let entry = &entries[index];
            if timeline.runs.is_working && index == header {
                self.push_working();
            }
            if tail.placement == Some(index)
                && let Some(group) = tail.group.take()
            {
                let is_active = group.live.as_ref().is_some_and(|live| live.is_active);
                self.has_activity |= is_active;
                let anchor = &entries[tail.entries.start];
                // Keeps its identity while the steps it stands for change.
                let id = if is_active { activity() } else { RowId { owner: anchor.id.clone(), part: Part::Group } };
                self.push_group(anchor, id, group, &tail.steps, None);
            }
            if let Some(fold) = self.folds.get(&index).copied() {
                let toggle = Toggle::Turn(fold.key.clone());
                let kind = Kind::Fold {
                    label: fold.label.clone(),
                    open: self.open.contains(&toggle),
                    toggle,
                    created_at: fold.created_at,
                    agents: self.agents.get(&fold.key).copied().unwrap_or(0),
                };
                self.push(&fold.key, Part::Fold, kind);
            }
            index += 1;
            let is_hidden_event = match &entry.item.body {
                ItemBody::InterruptRequest => true,
                // The divider of a stopped compaction already says that it stopped.
                ItemBody::InterruptResult(_) => entry.run_id.as_ref().is_some_and(|run_id| {
                    timeline.compactions.prompted.contains_key(run_id)
                        && timeline.compactions.compacted.contains(run_id)
                }),
                _ => false,
            };
            let at = index - 1;
            if is_hidden_event || self.folded[at] {
                continue;
            }
            if let Some(fold) = self.attempt_folds.get(&at).copied() {
                let toggle = Toggle::Attempt(fold.key.clone());
                let kind = Kind::Attempt { label: fold.label.clone(), open: self.open.contains(&toggle), toggle };
                self.push(&fold.key, Part::Attempt, kind);
            }
            if self.folded_attempt[at] || tail.entries.contains(&at) {
                continue;
            }
            match &entry.body {
                Body::Work(_) if entry.is_compaction() => self.push_compaction(entry),
                Body::Work(work) if timeline.approvals.contains(&at) => {
                    self.push(&entry.id, Part::Entry, Kind::Approval(work.into()));
                    self.follow(entry.run_id.as_ref(), true);
                }
                Body::Work(work) if timeline.stands_alone(at) => self.push_work(entry, work),
                Body::Work(_) => index = self.push_steps(at, &tail),
                Body::Plan(document) => {
                    let toggle = Toggle::Entry(entry.id.clone());
                    let kind = Kind::Plan { document: document.into(), open: self.open.contains(&toggle), toggle };
                    self.push(&entry.id, Part::Entry, kind);
                }
                Body::Page(page) => self.push(&entry.id, Part::Entry, Kind::Page(page.into())),
                Body::Sent(document) => self.push_blocks(&entry.id, document),
                Body::Subagent => {
                    if let Some(agent) = timeline.agents.get(&entry.id) {
                        self.push(&entry.id, Part::Entry, Kind::Subagent(agent.clone()));
                    }
                    if let Some((toggle, count, open)) = self.more_agents.remove(&at) {
                        self.push(&entry.id, Part::More, Kind::MoreSubagents { toggle, count, open });
                    }
                }
                Body::Event if is_pending_secret(entry) => {}
                Body::Event => self.push_event(entry),
                Body::Prompt(prompt) => self.push_prompt(entry, prompt),
                Body::Reply(reply) => self.push_reply(at, entry, reply),
            }
        }
        if timeline.runs.is_working {
            if header == entries.len() {
                self.push_working();
            }
            self.push_thinking(&mut tail);
        }
        for entry in entries.iter().filter(|entry| is_pending_secret(entry)) {
            self.push_event(entry);
        }
        for entry in &timeline.pending {
            if let Body::Prompt(prompt) = &entry.body {
                self.place_meta();
                self.push_message(entry, prompt);
            }
        }
        self.place_meta();
        self.join_rows();
        self.rows
    }

    /// Finds the steps at the end of the current response, and which of them the live line names.
    fn tail(&self) -> Tail<'a> {
        let timeline = self.timeline;
        let entries = &timeline.entries;
        let count = entries.len();
        if !timeline.runs.is_working || timeline.runs.unsettled.is_none() {
            return Tail::default();
        }
        let mut start = count;
        while start > timeline.turns.header {
            let entry = &entries[start - 1];
            let belongs = entry.work().is_some()
                && !timeline.stands_alone(start - 1)
                && !entry.is_compaction()
                && timeline.is_active_run(entry.run_id.as_ref())
                && self.is_shown(start - 1)
                && !self.folds.contains_key(&(start - 1))
                && !self.attempt_folds.contains_key(&(start - 1))
                && entry.attempt_id() == entries[count - 1].attempt_id();
            if !belongs {
                break;
            }
            start -= 1;
        }
        let steps: Vec<&Entry> = entries[start..].iter().filter(|entry| entry.is_listed(true)).collect();
        let Some(last) = entries[start..].iter().rposition(|entry| entry.is_listed(true) && !entry.is_notification())
        else {
            return Tail::default();
        };
        let placement = start + last;
        let latest = &entries[placement];
        let running = latest_running(steps.iter().copied().filter(|entry| entry.is_running()));
        let succeeded = latest.work().is_some_and(|work| {
            work.is_tool() && !work.failed && (work.status == Some(Status::Completed) || latest.moved_on)
        });
        let is_active = running.is_some() || (succeeded && timeline.approvals.is_empty());
        let failed =
            running.is_none() && latest.work().is_some_and(|work| work.failed && work.status != Some(Status::Declined));
        let thought = steps.iter().rev().filter_map(|entry| entry.work()).find(|work| work.has_thought());
        let anchor = &entries[start];
        let Some(work) = running.unwrap_or(latest).work() else {
            return Tail::default();
        };
        let live = Live { work: work.into(), thought: thought.map(Into::into), is_active };
        let group = self.group(anchor, &steps, Some(live));
        let (group, failed) = if failed { (None, Some(group)) } else { (Some(group), None) };
        Tail { entries: start..count, steps, placement: Some(placement), group, failed }
    }

    fn group(&self, anchor: &Entry, entries: &[&Entry], live: Option<Live>) -> Group {
        let works: Vec<Same<Work>> = entries.iter().filter_map(|entry| entry.work()).map(Into::into).collect();
        let toggle = Toggle::Group(anchor.id.clone());
        Group {
            open: self.open.contains(&toggle),
            toggle,
            created_at: anchor.created_at,
            failed: works.iter().rev().find(|work| work.is_tool()).is_some_and(|work| work.failed),
            works,
            live,
        }
    }

    /// Adds a group's line, its steps if it is open, and the images they looked at.
    fn push_group(&mut self, anchor: &Entry, id: RowId, group: Group, steps: &[&Entry], run_id: Option<&Id>) {
        let is_open = group.open;
        self.rows.push(Row { id, kind: Kind::Group(group), below: 0.0 });
        self.follow(run_id, true);
        if is_open {
            self.push_steps_of(steps);
            self.follow(run_id, false);
        }
        self.push_images(anchor, steps);
    }

    fn push_steps_of(&mut self, steps: &[&Entry]) {
        // Nothing but thoughts opens to the thoughts themselves.
        let only_thoughts = steps.iter().all(|entry| entry.work().is_some_and(|work| work.is_reasoning()));
        for entry in steps {
            let Some(work) = entry.work() else {
                continue;
            };
            if only_thoughts {
                let kind =
                    Kind::Details { work: work.into(), is_running: entry.is_running(), place: Place::InsteadOfLines };
                self.push(&entry.id, Part::Details, kind);
            } else {
                self.push_step(entry, work, true);
            }
        }
    }

    fn push_images(&mut self, anchor: &Entry, steps: &[&Entry]) {
        let mut images: Vec<ViewedImage> = Vec::new();
        for image in steps.iter().filter_map(|entry| entry.work()?.viewed_image.as_ref()) {
            match images.iter_mut().find(|known| known.path == image.path) {
                // A later look at the same file knows more about it.
                Some(known) => {
                    known.pending &= image.pending;
                    known.dimensions = image.dimensions.or(known.dimensions);
                }
                None => images.push(image.clone()),
            }
        }
        if !images.is_empty() {
            self.push(&anchor.id, Part::Images, Kind::Images(images));
        }
    }

    fn push_step(&mut self, entry: &Entry, work: &Arc<Work>, nested: bool) {
        let toggle = Toggle::Entry(entry.id.clone());
        let open = self.open.contains(&toggle);
        let is_running = entry.is_running();
        let kind = Kind::Work { work: work.into(), created_at: entry.created_at, toggle, open, is_running, nested };
        self.push(&entry.id, Part::Entry, kind);
        if open && !work.is_only_label() {
            let place = if nested { Place::InGroup } else { Place::Alone };
            self.push(&entry.id, Part::Details, Kind::Details { work: work.into(), is_running, place });
        }
    }

    fn push_work(&mut self, entry: &Entry, work: &Arc<Work>) {
        self.push_step(entry, work, false);
        let is_tool = work.is_tool() || (work.failed && matches!(work.item.body, ItemBody::Error(_)));
        self.follow(entry.run_id.as_ref(), is_tool);
    }

    /// Adds the steps from `start` that belong together. Returns the index after them.
    fn push_steps(&mut self, start: usize, tail: &Tail<'a>) -> usize {
        let timeline = self.timeline;
        let entries = &timeline.entries;
        let first = &entries[start];
        let mut end = start + 1;
        if !timeline.turns.trailing.contains(&start) {
            while end < entries.len() && end != timeline.turns.header {
                let entry = &entries[end];
                let belongs = entry.work().is_some()
                    && !timeline.turns.trailing.contains(&end)
                    && !entry.is_compaction()
                    && !timeline.stands_alone(end)
                    && !tail.entries.contains(&end)
                    && self.is_shown(end)
                    && !self.folds.contains_key(&end)
                    && !self.attempt_folds.contains_key(&end)
                    && entry.run_id == first.run_id
                    && entry.attempt_id() == first.attempt_id();
                if !belongs {
                    break;
                }
                end += 1;
            }
        }
        let is_active = |entry: &Entry| {
            let failed_since = entry.is_running()
                && entry.run_id != timeline.runs.unsettled
                && entry.run_id.as_ref().is_some_and(|run_id| timeline.turns.failed.contains(run_id));
            timeline.is_running_now(entry) || failed_since
        };
        let visible: Vec<&Entry> =
            entries[start..end].iter().filter(|entry| entry.is_listed(is_active(entry))).collect();
        let run_id = first.run_id.as_ref();
        let running = latest_running(visible.iter().copied().filter(|entry| timeline.is_running_now(entry)));
        match (running.and_then(Entry::work), visible.as_slice()) {
            (_, []) => {}
            (Some(work), visible) => {
                self.has_activity = true;
                let live = Live { work: work.into(), thought: None, is_active: true };
                let group = self.group(first, visible, Some(live));
                let id = RowId { owner: first.id.clone(), part: Part::Group };
                self.push_group(first, id, group, visible, None);
            }
            (None, visible_only @ [only])
                if only.is_notification() || only.work().is_some_and(|work| work.is_tool()) =>
            {
                if let Some(work) = only.work() {
                    self.push_work(only, work);
                    self.push_images(first, visible_only);
                }
            }
            (None, visible) => {
                let group = self.group(first, visible, None);
                let id = RowId { owner: first.id.clone(), part: Part::Group };
                self.push_group(first, id, group, visible, run_id);
            }
        }
        end
    }

    fn push_working(&mut self) {
        let compactions = &self.timeline.compactions;
        if !compactions.hides_working_line() {
            let compacting = compactions.on_return.is_some();
            self.push(&"".into(), Part::Working, Kind::Working { since: self.timeline.since, compacting });
        }
    }

    fn push_thinking(&mut self, tail: &mut Tail<'a>) {
        let timeline = self.timeline;
        let compactions = &timeline.compactions;
        if timeline.is_streaming() || compactions.is_active || compactions.is_finished {
            return;
        }
        let is_live = timeline.approvals.is_empty();
        if let Some(group) = tail.failed.take() {
            let kind = Kind::Thinking { toggle: Some(group.toggle), open: group.open, waiting_on: 0, is_live };
            self.rows.push(Row { id: activity(), kind, below: 0.0 });
            if group.open {
                self.push_steps_of(&tail.steps);
            }
            self.push_images(&timeline.entries[tail.entries.start], &tail.steps);
        } else if !self.has_activity && is_live {
            let kind = Kind::Thinking { toggle: None, open: false, waiting_on: timeline.waiting_on, is_live };
            self.rows.push(Row { id: activity(), kind, below: 0.0 });
        }
    }

    fn push_compaction(&mut self, entry: &'a Entry) {
        let compactions = &self.timeline.compactions;
        let run_id = entry.run_id.as_ref();
        let is_active = self.timeline.is_running_now(entry);
        if is_active && run_id.is_some() && run_id == compactions.on_return.as_ref() {
            return;
        }
        let (Some(work), ItemBody::Compaction(compaction)) = (entry.work(), &entry.item.body) else {
            return;
        };
        let reason = run_id.and_then(|run_id| compactions.prompted.get(run_id)).copied().flatten();
        let failed = entry.item.status == ItemStatus::Failed;
        let is_done = entry.item.status == ItemStatus::Completed;
        let counts = compaction
            .before_token_count
            .zip(compaction.after_token_count)
            .filter(|_| entry.item.status != ItemStatus::Running);
        let label = match reason {
            Some(reason) if is_active => compacting_for(reason),
            Some(reason) if is_done || counts.is_some() => compacted_for(reason),
            _ if counts.is_some() => "Context compacted",
            _ => &work.label,
        };
        let row = Row {
            id: RowId { owner: entry.id.clone(), part: Part::Entry },
            kind: Kind::Compaction(Compaction {
                label: label.into(),
                tokens: counts.map(|(before, after)| (tokens(before).into(), tokens(after).into())),
                failure: compaction.summary.clone().filter(|summary| failed && !summary.trim().is_empty()),
                failed,
                is_active,
            }),
            below: 0.0,
        };
        // Several in a row say no more than the last one.
        let replaces = self.compaction == Some((self.rows.len(), run_id))
            && matches!(self.rows.last(), Some(Row { kind: Kind::Compaction(previous), .. }) if !previous.failed);
        if replaces {
            self.rows.pop();
        }
        self.rows.push(row);
        self.compaction = Some((self.rows.len(), run_id));
    }

    fn push_event(&mut self, entry: &Entry) {
        let kind = Kind::Event { item: (&entry.item).into(), inherited: entry.inherited };
        self.push(&entry.id, Part::Entry, kind);
        if matches!(entry.item.body, ItemBody::InterruptResult(_)) {
            self.follow(entry.run_id.as_ref(), true);
        }
    }

    fn push_prompt(&mut self, entry: &'a Entry, prompt: &Arc<Prompt>) {
        let compactions = &self.timeline.compactions;
        if let (Some(reason), Some(run_id)) = (prompt.compaction, &entry.run_id) {
            if compactions.compacted.contains(run_id) || compactions.on_return.as_ref() == Some(run_id) {
                return;
            }
            let is_active = compactions.running.as_ref() == Some(run_id);
            let label = match reason {
                Some(reason) if is_active => compacting_for(reason),
                _ if is_active => "Compacting context",
                _ => "Context compaction",
            };
            let row = Compaction { label: label.into(), tokens: None, failure: None, failed: false, is_active };
            self.push(&entry.id, Part::Entry, Kind::Compaction(row));
            self.compaction = Some((self.rows.len(), Some(run_id)));
            return;
        }
        self.place_meta();
        self.push_message(entry, prompt);
    }

    fn push_message(&mut self, entry: &Entry, prompt: &Arc<Prompt>) {
        let kind = Kind::Prompt {
            prompt: prompt.into(),
            item: (&entry.item).into(),
            open: self.open.contains(&Toggle::Entry(entry.id.clone())),
            joins_previous: false,
            joins_next: false,
            continues_steer: false,
        };
        self.push(&entry.id, Part::Entry, kind);
    }

    fn push_blocks(&mut self, id: &Id, document: &Document) {
        for (index, block) in document.blocks.iter().enumerate() {
            let kind = Kind::Block { block: block.into(), reply: id.clone(), is_first: index == 0 };
            self.push(id, Part::Block(index as u32), kind);
        }
    }

    fn push_reply(&mut self, index: usize, entry: &'a Entry, reply: &Arc<Reply>) {
        self.place_meta();
        let run_id = entry.run_id.as_ref();
        let is_blank = !reply.streaming && reply.is_blank();
        if is_blank && !run_id.is_some_and(|run_id| self.timeline.pages.contains(run_id)) {
            let document = Document::parse(&"(empty response)".into(), crate::markdown::Flavor::Reply, None);
            self.push_blocks(&entry.id, &document);
        } else {
            self.push_blocks(&entry.id, &reply.document);
        }
        if self.timeline.turns.terminal.contains(&index) && !self.timeline.is_active_run(run_id) {
            self.meta = Some(PendingMeta { entry, at: self.rows.len(), has_tools: false, after_tools: None });
        } else if entry.item.status == ItemStatus::Interrupted {
            self.push(&entry.id, Part::Meta, Kind::Interrupted);
        }
    }

    /// Settles what depends on neighbours: the space between rows, and prompts sent in a row.
    fn join_rows(&mut self) {
        for index in 0..self.rows.len() {
            fn own(row: Option<&Row>) -> Option<&Prompt> {
                match &row?.kind {
                    Kind::Prompt { prompt, .. } if prompt.is_own() => Some(prompt),
                    _ => None,
                }
            }
            let next_is_own = own(self.rows.get(index + 1)).is_some();
            let previous = index.checked_sub(1).and_then(|index| own(self.rows.get(index)));
            let (previous_is_own, previous_is_steer) =
                (previous.is_some(), previous.is_some_and(|prompt| prompt.is_steer));
            self.rows[index].below = space_below(&self.rows[index], self.rows.get(index + 1));
            if let Kind::Prompt { prompt, joins_previous, joins_next, continues_steer, .. } = &mut self.rows[index].kind
                && prompt.is_own()
            {
                *joins_previous = previous_is_own;
                *joins_next = next_is_own;
                *continues_steer = previous_is_steer && prompt.is_steer;
            }
        }
    }
}

/// The line about what the agent is doing right now.
fn activity() -> RowId {
    RowId { owner: "".into(), part: Part::Activity }
}

fn is_pending_secret(entry: &Entry) -> bool {
    !entry.inherited
        && matches!(&entry.item.body, ItemBody::Secret(secret) if secret.secret_status.as_deref() == Some("pending"))
}

/// The newest step that runs. Reads and searches end at once, so they only count without others.
fn latest_running<'a>(running: impl DoubleEndedIterator<Item = &'a Entry>) -> Option<&'a Entry> {
    use super::work::Action;
    let mut latest = None;
    for entry in running.rev() {
        let action = entry.work().map_or(Action::Other, |work| work.action);
        if latest.is_none() {
            if !action.is_lookup() {
                return Some(entry);
            }
            latest = Some(entry);
        } else if !action.is_lookup() && action != Action::Update {
            return Some(entry);
        }
    }
    latest
}

fn compacting_for(reason: IdleCompaction) -> &'static str {
    match reason {
        IdleCompaction::BeforeCacheExpires => "Compacting before the cache expires…",
        IdleCompaction::OnReturn => "Compacting…",
    }
}

fn compacted_for(reason: IdleCompaction) -> &'static str {
    match reason {
        IdleCompaction::BeforeCacheExpires => "Auto-compacted before cache expiry",
        IdleCompaction::OnReturn => "Context compacted before sending",
    }
}

/// Lines of the work log stand close together.
fn is_log(kind: &Kind) -> bool {
    match kind {
        Kind::Work { .. }
        | Kind::Approval(_)
        | Kind::Details { .. }
        | Kind::Group(_)
        | Kind::Thinking { .. }
        | Kind::Subagent(_)
        | Kind::MoreSubagents { .. } => true,
        Kind::Event { item, .. } => matches!(item.body, ItemBody::InterruptResult(_)),
        _ => false,
    }
}

fn space_below(row: &Row, next: Option<&Row>) -> f32 {
    let next = next.map(|next| &next.kind);
    match &row.kind {
        kind if is_log(kind) => {
            let is_open_header =
                matches!(kind, Kind::Group(Group { open: true, .. }) | Kind::Thinking { open: true, .. });
            let is_thought = |kind: &Kind| matches!(kind, Kind::Details { place: Place::InsteadOfLines, .. });
            let is_alone = !matches!(
                kind,
                Kind::Work { nested: true, .. } | Kind::Details { place: Place::InGroup | Place::InsteadOfLines, .. }
            );
            match next {
                _ if is_open_header => 0.0,
                Some(next) if is_thought(kind) && is_thought(next) => 4.0,
                Some(next) if is_log(next) => 0.0,
                _ if is_alone => 8.0,
                _ => 4.0,
            }
        }
        Kind::Fold { .. } | Kind::Working { .. } => 6.0,
        Kind::Prompt { prompt, .. } => {
            let is_grouped = prompt.is_own() && matches!(next, Some(Kind::Prompt { prompt, .. }) if prompt.is_own());
            if is_grouped { 4.0 } else { 16.0 }
        }
        Kind::Block { block, reply, .. } => match next {
            Some(Kind::Block { block: next, reply: following, .. }) if following == reply => block.gap_to(next),
            Some(Kind::Meta { after_tools: false, .. } | Kind::Interrupted) => 6.0,
            _ => 10.0,
        },
        Kind::Meta { after_tools: false, .. } => 18.0,
        Kind::Interrupted => 10.0,
        Kind::Compaction(_) | Kind::Event { .. } | Kind::Attempt { .. } | Kind::Page(_) | Kind::Images(_) => 8.0,
        _ => 16.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::Applied;

    /// Builds a thread from `(minute, type and fields)` items of run `r`, or of the run they name.
    fn timeline(runs: &str, items: &[(u32, &str)]) -> Timeline {
        let rows: Vec<String> = items
            .iter()
            .enumerate()
            .map(|(index, (minute, fields))| {
                let run = if fields.contains("\"runId\"") { "" } else { r#""runId":"r","# };
                let status = if fields.contains("\"status\"") { "" } else { r#""status":"completed","# };
                let at = format!("2026-01-01T00:{minute:02}:00.000Z");
                format!(
                    r#"{{"visibility":"local","sourceThreadId":"t","item":{{"id":"i{index}","messageId":"i{index}",{run}{status}
                        "ordinal":{index},"startedAt":"{at}","completedAt":"{at}","updatedAt":"{at}",{fields}}}}}"#
                )
            })
            .collect();
        let mut thread = ThreadState::new("t".into());
        let raw = format!(
            r#"{{"snapshotSequence":1,"projection":{{"runs":[{runs}],"visibleTurnItems":[{}]}}}}"#,
            rows.join(",")
        );
        assert_eq!(thread.replace(&raw), Applied::Changed);
        assert_eq!(thread.visible.len(), items.len(), "every item is valid");
        Timeline::new(&thread, &mut Cache::default(), None)
    }

    /// One word per row, with the label of those that have one.
    fn outline(rows: &[Row]) -> Vec<String> {
        let describe = |row: &Row| match &row.kind {
            Kind::Prompt { joins_next, .. } => format!("prompt{}", if *joins_next { "+" } else { "" }),
            Kind::Block { .. } => "text".into(),
            Kind::Meta { after_tools, .. } => format!("meta{}", if *after_tools { " below" } else { "" }),
            Kind::Fold { label, .. } => format!("fold {label}"),
            Kind::Working { .. } => "working".into(),
            Kind::Thinking { .. } => "thinking".into(),
            Kind::Work { work, nested, .. } => format!("{}{}", if *nested { "- " } else { "" }, work.label),
            Kind::Group(group) => match &group.live {
                Some(live) => format!("live {}", live.work.live_label),
                None => format!("group {}", group.label()),
            },
            Kind::Compaction(compaction) => format!("{}", compaction.label),
            other => format!("{other:?}").split([' ', '(']).next().unwrap_or_default().to_owned(),
        };
        rows.iter().map(describe).collect()
    }

    const DONE: &str = r#"{"id":"r","status":"completed","startedAt":"2026-01-01T00:00:00.000Z","completedAt":"2026-01-01T00:05:00.000Z"}"#;
    const RUNNING: &str = r#"{"id":"r","status":"running","startedAt":"2026-01-01T00:00:00.000Z"}"#;
    const PROMPT: &str = r#""type":"user_message","inputIntent":"turn_start","text":"go""#;
    const NOTE: &str = r#""type":"assistant_message","text":"Looking.""#;
    const ANSWER: &str = r#""type":"assistant_message","text":"Done.\n\nIt works.""#;
    const RUN: &str = r#""type":"command_execution","input":"ls","description":"List files","exitCode":0"#;
    const READ: &str = r#""type":"dynamic_tool","toolName":"Read","input":{"path":"a.rs"}"#;
    const THOUGHT: &str = r#""type":"reasoning","text":"Hm.""#;

    #[test]
    fn a_finished_turn_folds_its_work() {
        let timeline =
            timeline(DONE, &[(0, PROMPT), (1, THOUGHT), (2, RUN), (2, READ), (3, NOTE), (4, RUN), (5, ANSWER)]);
        let mut open = Open::default();
        let rows = timeline.rows(&open);
        assert_eq!(outline(&rows), ["prompt", "fold Worked for 5m 0s", "text", "text", "meta"]);
        assert_eq!((rows[2].below, rows[3].below, rows[4].below), (10.4, 6.0, 18.0));
        let Kind::Fold { toggle, .. } = &rows[1].kind else { panic!() };
        open.insert(toggle.clone());
        let rows = timeline.rows(&open);
        let work = ["group Ran 1 command and read 1 file", "text", "List files"];
        assert_eq!(outline(&rows)[2..5], work);
        let Kind::Group(group) = &rows[2].kind else { panic!() };
        open.insert(group.toggle.clone());
        let rows = timeline.rows(&open);
        assert_eq!(outline(&rows)[3..6], ["- Hm.", "- List files", "- Read a.rs"]);
        assert_eq!(rows[2..6].iter().map(|row| row.below).collect::<Vec<_>>(), [0.0, 0.0, 0.0, 4.0]);
    }

    #[test]
    fn thoughts_open_without_lines_of_their_own() {
        let timeline = timeline(DONE, &[(0, PROMPT), (1, THOUGHT), (2, THOUGHT), (3, NOTE), (5, ANSWER)]);
        let mut open = Open::default();
        for index in [1, 2] {
            let rows = timeline.rows(&open);
            let (Kind::Fold { toggle, .. } | Kind::Group(Group { toggle, .. })) = &rows[index].kind else { panic!() };
            open.insert(toggle.clone());
        }
        let rows = timeline.rows(&open);
        let places = rows.iter().filter_map(|row| match row.kind {
            Kind::Details { place, .. } => Some((place, row.below)),
            _ => None,
        });
        assert_eq!(places.collect::<Vec<_>>(), [(Place::InsteadOfLines, 4.0), (Place::InsteadOfLines, 4.0)]);
        assert_eq!(outline(&rows)[5], "text");
    }

    #[test]
    fn stopped_work_can_go_on() {
        let can_resume = |run: &str, items: &[(u32, &str)]| timeline(run, items).can_resume();
        let ended = |status: &str| DONE.replace(r#""completed""#, status);
        let error = |class: &str| {
            format!(r#""type":"error","status":"failed","failure":{{"class":"{class}","message":"No."}}"#)
        };
        assert!(can_resume(&ended(r#""interrupted""#), &[(0, PROMPT)]));
        assert!(can_resume(&ended(r#""failed""#), &[(0, PROMPT), (1, &error("usage_limit"))]));
        assert!(!can_resume(&ended(r#""failed""#), &[(0, PROMPT), (1, &error("provider_error"))]));
        assert!(!can_resume(DONE, &[(0, PROMPT), (5, ANSWER)]));
        assert!(!can_resume(RUNNING, &[(0, PROMPT)]));
    }

    #[test]
    fn a_running_turn_shows_what_the_agent_does() {
        let running = RUN.to_owned() + r#","status":"running""#;
        let rows = |items: &[(u32, &str)]| outline(&timeline(RUNNING, items).rows(&Open::default()));
        assert_eq!(rows(&[(0, PROMPT)]), ["prompt", "working", "thinking"]);
        assert_eq!(
            rows(&[(0, PROMPT), (1, NOTE), (2, &running)]),
            ["prompt", "working", "text", "live Running · List files"]
        );
        assert_eq!(rows(&[(0, PROMPT), (1, RUN), (2, NOTE)]), ["prompt", "working", "List files", "text", "thinking"]);
        let streaming = NOTE.to_owned() + r#","streaming":true,"status":"running""#;
        assert_eq!(rows(&[(0, PROMPT), (1, &streaming)]), ["prompt", "working", "text"]);
        let failed = RUN.replace(":0", ":1") + r#","status":"failed""#;
        assert_eq!(rows(&[(0, PROMPT), (1, &failed)]), ["prompt", "working", "thinking"], "a failure is thought about");
    }

    #[test]
    fn steers_that_wait_stay_last_and_split_the_fold_once_read() {
        let steer = r#""type":"user_message","inputIntent":"steer","text":"faster""#;
        let waiting = steer.to_owned() + r#","status":"pending""#;
        let running = timeline(RUNNING, &[(0, PROMPT), (1, RUN), (2, &waiting), (2, &waiting), (3, NOTE)]);
        assert_eq!(
            outline(&running.rows(&Open::default())),
            ["prompt", "working", "List files", "text", "thinking", "prompt+", "prompt"]
        );
        let done = timeline(DONE, &[(0, PROMPT), (1, RUN), (2, steer), (3, RUN), (5, ANSWER)]);
        let rows = done.rows(&Open::default());
        assert_eq!(
            outline(&rows),
            ["prompt", "fold Worked for 5m 0s", "prompt", "fold Continued for 3m 0s", "text", "text", "meta"]
        );
    }

    #[test]
    fn tools_after_the_answer_take_its_meta_line_below() {
        let failed = RUN.replace(":0", ":1") + r#","status":"failed""#;
        let timeline = timeline(DONE, &[(0, PROMPT), (1, ANSWER), (2, &failed), (3, RUN)]);
        assert_eq!(
            outline(&timeline.rows(&Open::default())),
            ["prompt", "fold Worked for 5m 0s", "text", "text", "Failed · List files", "meta below"]
        );
    }

    #[test]
    fn only_the_last_of_several_compactions_shows() {
        let compaction =
            |after: u32| format!(r#""type":"compaction","beforeTokenCount":301000,"afterTokenCount":{after}"#);
        let timeline =
            timeline(DONE, &[(0, PROMPT), (1, RUN), (2, &compaction(20000)), (3, &compaction(13100)), (5, ANSWER)]);
        let mut open = Open::default();
        let rows = timeline.rows(&open);
        assert_eq!(outline(&rows)[..3], ["prompt", "fold Worked for 5m 0s", "Context compacted"]);
        let Kind::Fold { toggle, .. } = &rows[1].kind else { panic!() };
        open.insert(toggle.clone());
        let rows = timeline.rows(&open);
        assert_eq!(outline(&rows)[2..4], ["List files", "Context compacted"]);
        let Kind::Compaction(compaction) = &rows[3].kind else { panic!() };
        assert_eq!(compaction.tokens, Some(("301K".into(), "13.1K".into())));
    }
}
