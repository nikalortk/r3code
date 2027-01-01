//! A timeline's entries: one for each item that shows.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::Value;

use super::{t3, work::Work};
use crate::{
    markdown::{Document, Flavor},
    model::{
        Attachment, Attempt, Id, InputIntent, ItemBody, ItemStatus, ModelSwitch, RunStatus, TurnItem, UserMessage,
    },
    models::{effort_name, model_name},
    prompt_link::{is_linkable, plain_text},
    thread::ThreadState,
    time::Ts,
};

#[derive(Clone, Debug)]
pub struct Entry {
    pub id: Id,
    pub item: Arc<TurnItem>,
    pub run_id: Option<Id>,
    pub created_at: Ts,
    /// The try at the run's prompt that the entry belongs to, once there were several.
    pub attempt: Option<Arc<Attempt>>,
    /// Shown here, but part of the thread this one was forked from.
    pub inherited: bool,
    /// A thought that was never marked as finished, though the agent went on.
    pub moved_on: bool,
    pub body: Body,
}

/// What an entry shows. Parsed once and shared by every row and version of the timeline.
#[derive(Clone, Debug)]
pub enum Body {
    Prompt(Arc<Prompt>),
    Reply(Arc<Reply>),
    Plan(Arc<Document>),
    /// Text the agent sent while it kept working.
    Sent(Arc<Document>),
    /// A web page the agent made.
    Page(Arc<Page>),
    Subagent,
    Event,
    Work(Arc<Work>),
}

#[derive(Debug)]
pub struct Prompt {
    pub document: Document,
    /// What copying the prompt gives.
    pub text: Arc<str>,
    /// Whether [`prompt_link`](crate::prompt_link::prompt_link) gives a link that T3 Code opens.
    pub has_link: bool,
    pub images: Vec<Attachment>,
    pub files: Vec<Attachment>,
    pub author: Author,
    /// What a prompt that nobody typed says in one line.
    pub first_line: Arc<str>,
    /// "High → Low" when the model changed with this prompt.
    pub model_switch: Option<Arc<str>>,
    pub is_steer: bool,
    /// Sent, but the agent has not read it yet.
    pub is_pending: bool,
    /// The `/compact` command, with T3 Code's reason if it sent the command itself.
    pub compaction: Option<Option<IdleCompaction>>,
}

impl Prompt {
    /// Whether it is one line that opens to the whole text, because no user wrote it.
    pub fn is_folded(&self) -> bool {
        matches!(self.author, Author::Automation | Author::Agent(_))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Author {
    Owner,
    Automation,
    /// Another agent, by the title of its thread.
    Agent(Arc<str>),
    T3Code,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IdleCompaction {
    BeforeCacheExpires,
    OnReturn,
}

#[derive(Debug)]
pub struct Reply {
    pub document: Document,
    pub text: Arc<str>,
    pub has_attachments: bool,
    pub streaming: bool,
    pub is_async: bool,
    pub is_final: bool,
}

impl Prompt {
    /// Typed by the user, not sent by an agent or a schedule.
    pub fn is_own(&self) -> bool {
        self.author == Author::Owner
    }
}

impl Reply {
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty() && !self.has_attachments
    }
}

#[derive(Debug)]
pub struct Page {
    pub title: Arc<str>,
    pub attachment_id: Option<Id>,
}

impl Entry {
    pub fn work(&self) -> Option<&Arc<Work>> {
        match &self.body {
            Body::Work(work) => Some(work),
            _ => None,
        }
    }

    pub fn prompt(&self) -> Option<&Arc<Prompt>> {
        match &self.body {
            Body::Prompt(prompt) => Some(prompt),
            _ => None,
        }
    }

    pub fn reply(&self) -> Option<&Arc<Reply>> {
        match &self.body {
            Body::Reply(reply) => Some(reply),
            _ => None,
        }
    }

    pub fn is_running(&self) -> bool {
        !self.moved_on && self.work().is_some_and(|work| work.is_running())
    }

    /// Whether a group lists the step, see [`Work::is_listed`].
    pub fn is_listed(&self, active: bool) -> bool {
        self.work().is_some_and(|work| work.is_listed(active))
    }

    pub fn is_notification(&self) -> bool {
        matches!(self.item.body, ItemBody::Notification(_))
    }

    pub fn is_compaction(&self) -> bool {
        matches!(self.item.body, ItemBody::Compaction(_))
    }

    pub fn is_steer(&self) -> bool {
        self.prompt().is_some_and(|prompt| prompt.is_steer)
    }

    /// Prompts and notices make the agent answer. What follows them is that answer.
    pub fn starts_response(&self) -> bool {
        self.is_notification() || self.prompt().is_some_and(|prompt| !prompt.is_steer)
    }

    /// Cards that stay useful after their turn, so that nothing folds them away.
    pub fn is_persistent_card(&self) -> bool {
        matches!(
            self.item.body,
            ItemBody::Fork(_)
                | ItemBody::ThreadCreated(_)
                | ItemBody::Secret(_)
                | ItemBody::FeedbackRequest
                | ItemBody::HandoffRequest
                | ItemBody::LinkRequest
        )
    }

    pub fn is_live_subagent(&self) -> bool {
        matches!(self.body, Body::Subagent) && self.item.status.is_active()
    }

    /// The error that ended a run, not one of a step inside it.
    pub fn is_run_failure(&self) -> bool {
        matches!(self.item.body, ItemBody::Error(_))
            && self.item.status == ItemStatus::Failed
            && self.item.parent_item_id.is_none()
    }

    pub fn is_answered_question(&self) -> bool {
        matches!(&self.item.body, ItemBody::UserInput(input) if input.question_answer.is_some())
    }

    pub fn is_superseded(&self) -> bool {
        self.attempt.as_ref().is_some_and(|attempt| attempt.status == RunStatus::Superseded)
    }

    pub fn attempt_id(&self) -> Option<&Id> {
        self.attempt.as_ref().map(|attempt| &attempt.id)
    }

    /// When the entry's work ended, as far as a turn's duration goes.
    pub fn ended_at(&self) -> Ts {
        match (&self.body, self.item.completed_at) {
            (Body::Prompt(_) | Body::Reply(_), _) => self.item.updated_at,
            (Body::Work(_), Some(completed_at)) if self.item.status.is_stopped() => self.created_at.max(completed_at),
            _ => self.created_at,
        }
    }
}

/// Entry bodies by item. Every version of a thread shares most of its items with the one before.
#[derive(Debug, Default)]
pub struct Cache {
    workspace_root: Option<Arc<str>>,
    bodies: FxHashMap<Id, (Arc<TurnItem>, Option<Body>)>,
}

impl Cache {
    /// The folder that paths were last shown relative to.
    pub fn folder(&self) -> Option<&Arc<str>> {
        self.workspace_root.as_ref()
    }

    pub fn entries(&mut self, thread: &ThreadState, workspace_root: Option<&Arc<str>>) -> Vec<Entry> {
        if self.workspace_root.as_ref() != workspace_root {
            *self = Self { workspace_root: workspace_root.cloned(), bodies: FxHashMap::default() };
        }
        let attempts = Attempts::new(thread);
        // The answer to a question arrives as a prompt too. The question's card shows it.
        let answers: FxHashSet<(Option<&Id>, String)> = thread
            .visible
            .iter()
            .filter_map(|row| match &row.item.body {
                ItemBody::UserInput(input) => {
                    let request_id = input.question_answer.as_ref()?.request_id.as_ref()?;
                    Some((row.item.run_id.as_ref(), format!("async-answer:{request_id}")))
                }
                _ => None,
            })
            .collect();
        thread
            .visible
            .iter()
            .filter_map(|row| {
                let item = &row.item;
                if let ItemBody::UserMessage(message) = &item.body
                    && !answers.is_empty()
                    && answers.contains(&(item.run_id.as_ref(), message.message_id.to_string()))
                {
                    return None;
                }
                let id = match &item.body {
                    ItemBody::UserMessage(message) => &message.message_id,
                    ItemBody::AssistantMessage(message) => &message.message_id,
                    _ => &item.id,
                };
                Some(Entry {
                    id: id.clone(),
                    run_id: item.run_id.clone(),
                    created_at: item.created_at(),
                    attempt: attempts.of(item, thread),
                    inherited: row.inherited,
                    moved_on: false,
                    body: self.body(item)?,
                    item: item.clone(),
                })
            })
            .collect()
    }

    fn body(&mut self, item: &Arc<TurnItem>) -> Option<Body> {
        let known = self.bodies.get(&item.id);
        if let Some((known, body)) = known
            && Arc::ptr_eq(known, item)
        {
            return body.clone();
        }
        let body = body(item, known.and_then(|(_, body)| body.as_ref()), self.workspace_root.as_deref());
        self.bodies.insert(item.id.clone(), (item.clone(), body.clone()));
        body
    }
}

/// Finds the attempt an item belongs to by the node it hangs below.
struct Attempts<'a>(FxHashMap<&'a str, &'a Attempt>);

impl<'a> Attempts<'a> {
    fn new(thread: &'a ThreadState) -> Self {
        // Without a second try there is nothing to tell apart.
        if !thread.attempts.iter().any(|attempt| attempt.status == RunStatus::Superseded) {
            return Self(FxHashMap::default());
        }
        Self(thread.attempts.iter().filter_map(|attempt| Some((attempt.root_node_id.as_deref()?, attempt))).collect())
    }

    fn of(&self, item: &TurnItem, thread: &ThreadState) -> Option<Arc<Attempt>> {
        if self.0.is_empty() {
            return None;
        }
        let run_id = item.run_id.as_ref()?;
        let find = |node: &str| {
            self.0
                .get(node)
                .filter(|attempt| attempt.run_id == *run_id)
                .map(|attempt| Arc::new(Attempt::clone(attempt)))
        };
        let mut node_id = item.node_id.as_ref()?;
        if let Some(attempt) = find(node_id) {
            return Some(attempt);
        }
        if let Some(attempt) =
            thread.nodes.get(node_id).and_then(|node| node.root_node_id.as_ref()).and_then(|root| find(root))
        {
            return Some(attempt);
        }
        for _ in 0..64 {
            node_id = thread.nodes.get(node_id)?.parent_node_id.as_ref()?;
            if let Some(attempt) = find(node_id) {
                return Some(attempt);
            }
        }
        None
    }
}

fn body(item: &Arc<TurnItem>, previous: Option<&Body>, workspace_root: Option<&str>) -> Option<Body> {
    let is_cancelled = item.status == ItemStatus::Cancelled;
    Some(match &item.body {
        ItemBody::Checkpoint => return None,
        ItemBody::Command(command) if &*command.input == "Preparing workspace" => return None,
        ItemBody::Error(error)
            if is_cancelled && error.failure.code.as_deref() == Some("workspace_preparation_failed") =>
        {
            return None;
        }
        ItemBody::InterruptRequest | ItemBody::InterruptResult(_) if is_cancelled => return None,
        ItemBody::UserMessage(message) => {
            if message.input_intent == InputIntent::QueuedTurn && item.status == ItemStatus::Pending {
                return None;
            }
            Body::Prompt(Arc::new(prompt(message, item.status)))
        }
        ItemBody::AssistantMessage(message) => {
            // The provider took the reply back when a retry replaced it.
            if is_cancelled && message.text.is_empty() && message.attachments.is_empty() {
                return None;
            }
            let previous = match previous {
                Some(Body::Reply(reply)) => Some(&reply.document),
                _ => None,
            };
            let document = Document::parse(&message.text, Flavor::Reply, previous);
            document.set_image_sizes(&message.media_sizes);
            Body::Reply(Arc::new(Reply {
                document,
                text: message.text.clone(),
                has_attachments: !message.attachments.is_empty(),
                streaming: message.streaming,
                is_async: message.is_async(),
                is_final: message.phase.as_deref() == Some("final_answer"),
            }))
        }
        ItemBody::ProposedPlan(plan) => {
            let previous = match previous {
                Some(Body::Plan(document)) => Some(&**document),
                _ => None,
            };
            Body::Plan(Arc::new(Document::parse(&plan.markdown, Flavor::Reply, previous)))
        }
        ItemBody::Subagent(_) => Body::Subagent,
        ItemBody::Fork(_)
        | ItemBody::Handoff(_)
        | ItemBody::InterruptRequest
        | ItemBody::InterruptResult(_)
        | ItemBody::Secret(_)
        | ItemBody::FeedbackRequest
        | ItemBody::HandoffRequest
        | ItemBody::LinkRequest => Body::Event,
        ItemBody::DynamicTool(tool) => {
            let work = Work::new(item.clone(), workspace_root);
            let is_done = item.status == ItemStatus::Completed && !work.failed;
            match work.t3_tool.map(|tool| tool.name) {
                Some("html_render") if is_done => {
                    let data = t3::result_data(&tool.output);
                    let render = data.as_ref().map(|data| data.get("htmlRender").unwrap_or(data));
                    let text = |value: Option<&Value>, key: &str| value?.get(key)?.as_str().map(Arc::from);
                    Body::Page(Arc::new(Page {
                        title: text(render, "title")
                            .or_else(|| text(Some(&tool.input), "title"))
                            .unwrap_or("Page".into()),
                        attachment_id: text(render, "attachmentId"),
                    }))
                }
                Some("send_to_user") if is_done => {
                    let message = tool.input.get("message").and_then(Value::as_str).unwrap_or_default();
                    Body::Sent(Arc::new(Document::parse(&message.into(), Flavor::Reply, None)))
                }
                _ => Body::Work(Arc::new(work)),
            }
        }
        _ => Body::Work(Arc::new(Work::new(item.clone(), workspace_root))),
    })
}

/// What T3 Code sends when a prompt has attachments and no words.
const WORDLESS: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";

fn prompt(message: &UserMessage, status: ItemStatus) -> Prompt {
    let is_agent = message.created_by.as_deref() == Some("agent");
    let is_server = message.creation_source.as_deref() == Some("server");
    let author = if message.scheduled_task_id.is_some() {
        Author::Automation
    } else if is_agent && is_server {
        Author::T3Code
    } else if is_agent {
        let title = message.linked_sender.as_ref().and_then(|sender| sender.title.clone());
        Author::Agent(title.filter(|title| !title.trim().is_empty()).unwrap_or_else(|| "Agent".into()))
    } else {
        Author::Owner
    };
    let text = if message.text.ends_with(WORDLESS) { Arc::from("") } else { message.text.clone() };
    let is_compaction = text.trim().eq_ignore_ascii_case("/compact") && message.attachments.is_empty();
    let compaction = is_compaction.then(|| match message.idle_compaction.as_deref() {
        Some("onReturn") => Some(IdleCompaction::OnReturn),
        Some(_) => Some(IdleCompaction::BeforeCacheExpires),
        None => (author == Author::T3Code).then_some(IdleCompaction::BeforeCacheExpires),
    });
    let first_line = text.lines().map(str::trim).find(|line| !line.is_empty()).unwrap_or_default().into();
    let (images, files) = message.attachments.iter().cloned().partition(Attachment::is_image);
    let plain_text = plain_text(&text);
    Prompt {
        document: Document::parse(&text, Flavor::Prompt, None),
        has_link: is_linkable(&plain_text),
        text: plain_text,
        images,
        files,
        author,
        first_line,
        model_switch: message.model_switch.as_ref().and_then(model_switch).map(Into::into),
        is_steer: message.input_intent.is_steer(),
        is_pending: status == ItemStatus::Pending,
        compaction,
    }
}

/// "Opus 5.6 High → Fable 5.2 Low", without what stayed the same.
fn model_switch(switch: &ModelSwitch) -> Option<String> {
    let (from, to) = (switch.from.as_ref()?, switch.to.as_ref()?);
    let effort = |selection: &crate::model::ModelSelection| {
        let option = selection
            .options
            .iter()
            .find(|option| matches!(&*option.id, "effort" | "reasoningEffort" | "reasoning"))?;
        option.value.as_str().map(effort_name)
    };
    let (from_effort, to_effort) = (effort(from), effort(to));
    let changes_model = from.model != to.model;
    let changes_effort = from_effort != to_effort;
    if !changes_model && !changes_effort {
        return None;
    }
    let describe = |model: &str, effort: Option<String>| {
        let name = changes_model.then(|| model_name(model));
        let words: Vec<String> = name.into_iter().chain(effort.filter(|_| changes_effort)).collect();
        words.join(" ")
    };
    Some(format!("{} → {}", describe(&from.model, from_effort), describe(&to.model, to_effort)))
}
