//! The parts of T3 Code's orchestration protocol (v2) that R3 Code reads.
//!
//! Servers newer or older than this client send fields and item types it does not know. Unknown
//! fields are ignored, and [`TurnItem::parse`] never fails on an unknown body.

use std::{borrow::Cow, sync::Arc};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Deserializer, Serialize, de::DeserializeOwned};
use serde_json::{Value, value::RawValue};

use crate::{client::percent_encode, time::Ts};

pub type Id = Arc<str>;

/// Makes up an id that nothing else has.
pub fn new_id() -> Id {
    uuid::Uuid::new_v4().to_string().into()
}

/// Reads `null` like an absent field.
pub fn nullable<'de, D: Deserializer<'de>, T: Default + Deserialize<'de>>(deserializer: D) -> Result<T, D::Error> {
    Option::<T>::deserialize(deserializer).map(Option::unwrap_or_default)
}

/// Reads a value this client does not understand like an absent field.
pub fn lenient<'de, D: Deserializer<'de>, T: DeserializeOwned>(deserializer: D) -> Result<Option<T>, D::Error> {
    let raw = Option::<&RawValue>::deserialize(deserializer)?;
    Ok(raw.and_then(|raw| serde_json::from_str(raw.get()).ok()))
}

macro_rules! wire_enum {
    ($(#[$meta:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
        pub enum $name { $($variant,)+ #[default] Unknown }
        impl $name {
            pub fn parse(text: &str) -> Self {
                match text { $($text => Self::$variant,)+ _ => Self::Unknown }
            }

            /// As the server writes it.
            pub fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text,)+ Self::Unknown => "unknown" }
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                Option::<std::borrow::Cow<'de, str>>::deserialize(deserializer).map(|text| text.map_or(Self::Unknown, |text| Self::parse(&text)))
            }
        }
    };
}
pub(crate) use wire_enum;

wire_enum!(
    /// A run's or a thread's activity.
    RunStatus {
        Idle = "idle", Preparing = "preparing", Queued = "queued", Starting = "starting",
        Running = "running", Waiting = "waiting", Completed = "completed", Failed = "failed",
        Cancelled = "cancelled", Interrupted = "interrupted", RolledBack = "rolled_back",
        Superseded = "superseded",
    }
);

impl RunStatus {
    pub fn is_unfinished(self) -> bool {
        matches!(self, Self::Preparing | Self::Queued | Self::Starting | Self::Running | Self::Waiting)
    }
}

wire_enum!(ItemStatus {
    Idle = "idle", Pending = "pending", Running = "running", Waiting = "waiting",
    Completed = "completed", Failed = "failed", Cancelled = "cancelled", Interrupted = "interrupted",
});

impl ItemStatus {
    pub fn is_active(self) -> bool {
        matches!(self, Self::Pending | Self::Running | Self::Waiting)
    }

    pub fn is_stopped(self) -> bool {
        matches!(self, Self::Cancelled | Self::Interrupted)
    }
}

wire_enum!(InputIntent {
    TurnStart = "turn_start", Steer = "steer", PromotedToSteer = "promoted_queued_to_steer", QueuedTurn = "queued_turn",
});

impl InputIntent {
    pub fn is_steer(self) -> bool {
        matches!(self, Self::Steer | Self::PromotedToSteer)
    }
}

// Shell ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    /// The environment it is in. The server leaves that out, because it only knows its own projects.
    #[serde(skip)]
    pub environment: Id,
    pub id: Id,
    pub title: Arc<str>,
    /// Whether the user chose the title. Otherwise it is the folder's name.
    #[serde(default, deserialize_with = "nullable")]
    pub has_custom_title: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub workspace_root: Arc<str>,
    #[serde(default)]
    pub favicon_path: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    pub project_icon: Option<ProjectIcon>,
    #[serde(default, deserialize_with = "lenient")]
    pub repository_identity: Option<RepositoryIdentity>,
    #[serde(default, deserialize_with = "nullable")]
    pub scripts: Vec<serde::de::IgnoredAny>,
    #[serde(default, deserialize_with = "lenient")]
    pub default_model_selection: Option<ModelSelection>,
    /// Where new threads work: "worktree" or "local".
    #[serde(default)]
    pub default_thread_env_mode: Option<Arc<str>>,
    #[serde(default)]
    pub pinned_at: Option<Ts>,
    #[serde(default)]
    pub archived_at: Option<Ts>,
    #[serde(default, deserialize_with = "lenient")]
    pub updated_at: Option<Ts>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryIdentity {
    #[serde(default)]
    pub provider: Option<Arc<str>>,
    #[serde(default)]
    pub owner: Option<Arc<str>>,
    #[serde(default)]
    pub name: Option<Arc<str>>,
    /// The same for all clones of a repository, on every computer.
    #[serde(default)]
    pub canonical_key: Option<Arc<str>>,
    #[serde(default)]
    pub display_name: Option<Arc<str>>,
    /// The repository's own folder, which can be above the project's.
    #[serde(default)]
    pub root_path: Option<Arc<str>>,
    /// The repository that a fork counts as.
    #[serde(default, deserialize_with = "lenient")]
    pub origin: Option<RepositoryOrigin>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RepositoryOrigin {
    pub canonical_key: Arc<str>,
    #[serde(default)]
    pub display_name: Option<Arc<str>>,
}

/// An icon the user chose for a project.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum ProjectIcon {
    Lucide {
        name: Arc<str>,
        #[serde(default)]
        color: Option<Arc<str>>,
    },
    Emoji {
        emoji: Arc<str>,
    },
    Monogram {
        text: Arc<str>,
        #[serde(default)]
        color: Option<Arc<str>>,
    },
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelSelection {
    pub instance_id: Arc<str>,
    pub model: Arc<str>,
    #[serde(default, deserialize_with = "nullable", skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<ModelOption>,
}

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
pub struct ModelOption {
    pub id: Arc<str>,
    #[serde(default)]
    pub value: Value,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Lineage {
    pub parent_thread_id: Option<Id>,
    pub relationship_to_parent: Option<Arc<str>>,
    pub side_chat: Option<bool>,
    pub workflow_step: Option<bool>,
}

impl Lineage {
    /// Subagents, side chats and workflow steps live inside their parent's view.
    pub fn is_listed(&self) -> bool {
        self.relationship_to_parent.as_deref() != Some("subagent")
            && self.side_chat != Some(true)
            && self.workflow_step != Some(true)
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingRequest {
    pub kind: Arc<str>,
    #[serde(default, deserialize_with = "lenient")]
    pub created_at: Option<Ts>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundTask {
    #[serde(default, deserialize_with = "nullable")]
    pub needs_user_action: bool,
    #[serde(default)]
    pub kind: Option<Arc<str>>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequest {
    /// The project that the server reads it through. Without one, that is the thread's own.
    #[serde(default)]
    pub project_id: Option<Id>,
    /// Such as "github.com".
    #[serde(default)]
    pub host: Option<Arc<str>>,
    #[serde(default)]
    pub repository: Option<Arc<str>>,
    pub number: u64,
    #[serde(default)]
    pub url: Option<Arc<str>>,
    /// How it came to the thread.
    #[serde(default)]
    pub source: Option<Arc<str>>,
    #[serde(default)]
    pub linked_at: Option<Ts>,
    #[serde(default, deserialize_with = "lenient")]
    pub snapshot: Option<PullRequestSnapshot>,
}

impl PullRequest {
    /// Whether the user removed it from the thread.
    pub fn is_dismissed(&self) -> bool {
        self.source.as_deref() == Some("stack-dismissed")
    }

    pub fn updated_at(&self) -> Option<Ts> {
        self.snapshot.as_ref().and_then(|snapshot| snapshot.updated_at).or(self.linked_at)
    }
}

/// An issue that a thread is linked to.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    /// Such as "#12" or "ENG-12".
    pub display_key: Arc<str>,
    /// Where it is, such as a repository.
    #[serde(default, deserialize_with = "nullable")]
    pub scope: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub url: Arc<str>,
}

/// How often the user opened a thread.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Opens {
    /// In milliseconds, like the other time.
    pub opened_at: f64,
    /// When the score was right, if that was at another time. It fades.
    #[serde(default)]
    pub scored_at: Option<f64>,
    pub score: f64,
}

wire_enum!(
    /// Who wrote a message.
    Author { User = "user", Assistant = "assistant" }
);

wire_enum!(PullRequestState { Open = "open", Closed = "closed", Merged = "merged" });

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestSnapshot {
    #[serde(default)]
    pub state: PullRequestState,
    #[serde(default, deserialize_with = "nullable")]
    pub title: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_draft: bool,
    #[serde(default)]
    pub base_branch: Option<Arc<str>>,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    #[serde(default)]
    pub checks_state: Option<Arc<str>>,
    #[serde(default)]
    pub updated_at: Option<Ts>,
}

/// A thread as the sidebar needs it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadShell {
    /// The environment it is in, which the server leaves out.
    #[serde(skip)]
    pub environment: Id,
    pub id: Id,
    #[serde(default)]
    pub project_id: Option<Id>,
    #[serde(default, deserialize_with = "nullable")]
    pub title: Arc<str>,
    #[serde(default)]
    pub provider_instance_id: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    pub model_selection: Option<ModelSelection>,
    #[serde(default)]
    pub runtime_mode: Option<Arc<str>>,
    #[serde(default)]
    pub branch: Option<Arc<str>>,
    #[serde(default)]
    pub worktree_path: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    pub linked_pull_request: Option<PullRequest>,
    #[serde(default, deserialize_with = "lenient")]
    pub pull_requests: Option<Vec<PullRequest>>,
    #[serde(default, deserialize_with = "lenient")]
    pub branch_pull_request: Option<PullRequest>,
    #[serde(default, deserialize_with = "lenient")]
    pub issues: Option<Vec<Issue>>,
    #[serde(default, deserialize_with = "lenient")]
    pub opens: Option<Opens>,
    #[serde(default, deserialize_with = "nullable")]
    pub lineage: Lineage,
    #[serde(default)]
    pub latest_run_id: Option<Id>,
    #[serde(default)]
    pub latest_run_requested_at: Option<Ts>,
    #[serde(default)]
    pub latest_run_started_at: Option<Ts>,
    #[serde(default)]
    pub latest_run_completed_at: Option<Ts>,
    #[serde(default)]
    pub active_run_id: Option<Id>,
    #[serde(default)]
    pub activity_run_started_at: Option<Ts>,
    #[serde(default)]
    pub activity_run_status: Option<RunStatus>,
    #[serde(default, deserialize_with = "nullable")]
    pub blocked_on_thread_wait: bool,
    #[serde(default)]
    pub status: RunStatus,
    #[serde(default)]
    pub last_error_class: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    pub pending_runtime_request: Option<PendingRequest>,
    #[serde(default, deserialize_with = "nullable")]
    pub pending_guest_message_count: u32,
    #[serde(default, deserialize_with = "nullable")]
    pub pending_background_tasks: Vec<BackgroundTask>,
    #[serde(default, deserialize_with = "nullable")]
    pub running_subagent_count: u32,
    #[serde(default)]
    pub latest_user_message_at: Option<Ts>,
    #[serde(default)]
    pub latest_user_authored_message_at: Option<Ts>,
    #[serde(default)]
    pub goal: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    pub group: Option<serde::de::IgnoredAny>,
    #[serde(default)]
    pub settled_override: Option<Arc<str>>,
    #[serde(default)]
    pub settled_at: Option<Ts>,
    #[serde(default)]
    pub unsettled_at: Option<Ts>,
    #[serde(default)]
    pub snoozed_until: Option<Ts>,
    #[serde(default)]
    pub snoozed_at: Option<Ts>,
    #[serde(default)]
    pub pinned_at: Option<Ts>,
    #[serde(default)]
    pub pin_order_key: Option<Arc<str>>,
    #[serde(default)]
    pub active_order_key: Option<Arc<str>>,
    #[serde(default)]
    pub active_order_at: Option<Ts>,
    #[serde(default)]
    pub last_visited_at: Option<Ts>,
    pub created_at: Ts,
    pub updated_at: Ts,
    #[serde(default)]
    pub archived_at: Option<Ts>,
    #[serde(default)]
    pub deleted_at: Option<Ts>,
}

/// `GET /.well-known/t3/environment`.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Environment {
    pub environment_id: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub label: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub platform: Platform,
    #[serde(default)]
    pub server_version: Option<Arc<str>>,
    #[serde(default)]
    pub orchestration_protocol_version: Option<u32>,
    #[serde(default, deserialize_with = "nullable")]
    pub capabilities: Capabilities,
}

/// What not every server can do.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Capabilities {
    /// Whether projects can be pinned.
    pub project_organization: bool,
    /// Whether threads can have side chats.
    pub side_chats: bool,
}

impl ThreadShell {
    /// Whether the user is done with it.
    pub fn is_settled(&self) -> bool {
        self.settled_override.as_deref() == Some("settled")
    }
}

impl Environment {
    /// Opens one of its threads from anywhere, in whichever T3 Code app there is.
    pub fn thread_link(&self, thread: &str) -> String {
        // A period could look like the end of a sentence.
        let [environment, thread] =
            [&*self.environment_id, thread].map(|id| percent_encode(id).replace('.', "%2E").replace('~', "%7E"));
        format!("https://app.t3.codes/threads/{environment}/{thread}")
    }
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Platform {
    pub machine: Option<Arc<str>>,
}

// Thread --------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: Id,
    #[serde(default)]
    pub status: RunStatus,
    #[serde(default)]
    pub requested_at: Option<Ts>,
    #[serde(default)]
    pub started_at: Option<Ts>,
    #[serde(default)]
    pub completed_at: Option<Ts>,
    #[serde(default)]
    pub work_started_at: Option<Ts>,
    #[serde(default)]
    pub user_message_id: Option<Id>,
    #[serde(default)]
    pub active_attempt_id: Option<Id>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attempt {
    pub id: Id,
    pub run_id: Id,
    #[serde(default)]
    pub root_node_id: Option<Id>,
    #[serde(default)]
    pub status: RunStatus,
    #[serde(default)]
    pub completed_at: Option<Ts>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub id: Id,
    #[serde(default)]
    pub parent_node_id: Option<Id>,
    #[serde(default)]
    pub root_node_id: Option<Id>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RuntimeRequest {
    pub id: Id,
    #[serde(default)]
    pub kind: Option<Arc<str>>,
    #[serde(default)]
    pub status: Option<Arc<str>>,
}

/// What became of a subagent, which its item only names.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubagentRecord {
    pub id: Id,
    #[serde(default)]
    pub run_id: Option<Id>,
    #[serde(default)]
    pub child_thread_id: Option<Id>,
    #[serde(default)]
    pub title: Option<Arc<str>>,
    #[serde(default)]
    pub model: Option<Arc<str>>,
    #[serde(default)]
    pub status: ItemStatus,
    #[serde(default, deserialize_with = "nullable")]
    pub parked: bool,
    #[serde(default)]
    pub progress: Option<Arc<str>>,
    #[serde(default)]
    pub result: Option<Arc<str>>,
    #[serde(default)]
    pub started_at: Option<Ts>,
    #[serde(default)]
    pub completed_at: Option<Ts>,
}

/// An item with the thread it is shown in. Forks show their source's items as `inherited`.
#[derive(Clone, Debug)]
pub struct VisibleItem {
    pub inherited: bool,
    pub source_thread_id: Id,
    pub item: Arc<TurnItem>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawVisibleItem<'a> {
    #[serde(default, borrow)]
    visibility: Option<Cow<'a, str>>,
    #[serde(default)]
    source_thread_id: Option<Id>,
    #[serde(borrow)]
    item: &'a RawValue,
}

impl VisibleItem {
    pub fn parse(raw: &str, thread_id: &Id) -> Option<Self> {
        let row: RawVisibleItem = serde_json::from_str(raw).ok()?;
        let item = Arc::new(TurnItem::parse(row.item.get())?);
        Some(Self {
            inherited: row.visibility.is_some_and(|visibility| visibility != "local"),
            source_thread_id: row.source_thread_id.unwrap_or_else(|| thread_id.clone()),
            item,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct TurnItem {
    pub id: Id,
    pub thread_id: Option<Id>,
    pub run_id: Option<Id>,
    pub node_id: Option<Id>,
    pub provider_turn_id: Option<Id>,
    pub parent_item_id: Option<Id>,
    pub ordinal: f64,
    pub status: ItemStatus,
    pub title: Option<Arc<str>>,
    pub started_at: Option<Ts>,
    pub completed_at: Option<Ts>,
    pub updated_at: Ts,
    /// The provider said no: the call was declined or never ran.
    pub declined: bool,
    pub never_ran: bool,
    pub body: ItemBody,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawItemBase<'a> {
    id: Id,
    #[serde(rename = "type", borrow)]
    kind: Cow<'a, str>,
    #[serde(default)]
    thread_id: Option<Id>,
    #[serde(default)]
    run_id: Option<Id>,
    #[serde(default)]
    node_id: Option<Id>,
    #[serde(default)]
    provider_turn_id: Option<Id>,
    #[serde(default)]
    parent_item_id: Option<Id>,
    #[serde(default, deserialize_with = "nullable")]
    ordinal: f64,
    #[serde(default)]
    status: ItemStatus,
    #[serde(default)]
    title: Option<Arc<str>>,
    #[serde(default)]
    started_at: Option<Ts>,
    #[serde(default)]
    completed_at: Option<Ts>,
    #[serde(default, deserialize_with = "nullable")]
    updated_at: Ts,
    #[serde(default, borrow)]
    tool_non_execution_kind: Option<Cow<'a, str>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ItemBody {
    UserMessage(UserMessage),
    AssistantMessage(AssistantMessage),
    Reasoning(Reasoning),
    ProposedPlan(ProposedPlan),
    TodoList(TodoList),
    Command(Command),
    FileChange(FileChange),
    FileSearch(FileSearch),
    WebSearch(WebSearch),
    DynamicTool(DynamicTool),
    Subagent(Subagent),
    Notification(Notification),
    Compaction(Compaction),
    Error(ItemError),
    SystemNotice(SystemNotice),
    Approval(ApprovalRequest),
    UserInput(UserInputRequest),
    Secret(SecretRequest),
    ThreadCreated(ThreadReference),
    Fork(ThreadReference),
    Handoff(Handoff),
    LinkRequest,
    FeedbackRequest,
    HandoffRequest,
    InterruptRequest,
    InterruptResult(InterruptResult),
    Checkpoint,
    /// A type this client does not know, by its wire name.
    Other(Arc<str>),
}

impl TurnItem {
    /// `None` only when the text is not an item at all.
    pub fn parse(raw: &str) -> Option<Self> {
        fn body<T: DeserializeOwned>(raw: &str, wrap: impl Fn(T) -> ItemBody, kind: &str) -> ItemBody {
            serde_json::from_str(raw).map_or_else(|_| ItemBody::Other(kind.into()), wrap)
        }
        let base: RawItemBase = serde_json::from_str(raw).ok()?;
        let kind = base.kind.as_ref();
        let body = match kind {
            "user_message" => body(raw, ItemBody::UserMessage, kind),
            "assistant_message" => body(raw, ItemBody::AssistantMessage, kind),
            "reasoning" => body(raw, ItemBody::Reasoning, kind),
            "proposed_plan" => body(raw, ItemBody::ProposedPlan, kind),
            "todo_list" => body(raw, ItemBody::TodoList, kind),
            "command_execution" => body(raw, ItemBody::Command, kind),
            "file_change" => body(raw, ItemBody::FileChange, kind),
            "file_search" => body(raw, ItemBody::FileSearch, kind),
            "web_search" => body(raw, ItemBody::WebSearch, kind),
            "dynamic_tool" => body(raw, ItemBody::DynamicTool, kind),
            "subagent" => body(raw, ItemBody::Subagent, kind),
            "notification" => body(raw, ItemBody::Notification, kind),
            "compaction" => body(raw, ItemBody::Compaction, kind),
            "error" => body(raw, ItemBody::Error, kind),
            "system_notice" => body(raw, ItemBody::SystemNotice, kind),
            "approval_request" => body(raw, ItemBody::Approval, kind),
            "user_input_request" => body(raw, ItemBody::UserInput, kind),
            "secret_request" => body(raw, ItemBody::Secret, kind),
            "thread_created" => body(raw, ItemBody::ThreadCreated, kind),
            "fork" => body(raw, ItemBody::Fork, kind),
            "handoff" => body(raw, ItemBody::Handoff, kind),
            "link_request" => ItemBody::LinkRequest,
            "feedback_request" => ItemBody::FeedbackRequest,
            "handoff_request" => ItemBody::HandoffRequest,
            "run_interrupt_request" => ItemBody::InterruptRequest,
            "run_interrupt_result" => body(raw, ItemBody::InterruptResult, kind),
            "checkpoint" => ItemBody::Checkpoint,
            other => ItemBody::Other(other.into()),
        };
        let non_execution = base.tool_non_execution_kind.as_deref();
        Some(Self {
            id: base.id,
            thread_id: base.thread_id,
            run_id: base.run_id,
            node_id: base.node_id,
            provider_turn_id: base.provider_turn_id,
            parent_item_id: base.parent_item_id,
            ordinal: base.ordinal,
            status: base.status,
            title: base.title.filter(|title| !title.trim().is_empty()),
            started_at: base.started_at,
            completed_at: base.completed_at,
            updated_at: base.updated_at,
            declined: non_execution == Some("declined"),
            never_ran: non_execution.is_some(),
            body,
        })
    }

    /// When the item's row is dated.
    pub fn created_at(&self) -> Ts {
        self.started_at.unwrap_or(self.updated_at)
    }

    /// The text a stream appends to, for the items that stream.
    pub fn streaming_text(&self) -> Option<&Arc<str>> {
        match &self.body {
            ItemBody::AssistantMessage(message) => Some(&message.text),
            ItemBody::Reasoning(reasoning) => Some(&reasoning.text),
            ItemBody::ProposedPlan(plan) => Some(&plan.markdown),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserMessage {
    pub message_id: Id,
    #[serde(default)]
    pub created_by: Option<Arc<str>>,
    #[serde(default)]
    pub creation_source: Option<Arc<str>>,
    #[serde(default)]
    pub input_intent: InputIntent,
    #[serde(default, deserialize_with = "nullable")]
    pub text: Arc<str>,
    #[serde(default, deserialize_with = "lenient")]
    pub context: Option<MessageContext>,
    #[serde(default, deserialize_with = "nullable")]
    pub attachments: Vec<Attachment>,
    #[serde(default, deserialize_with = "lenient")]
    pub model_switch: Option<ModelSwitch>,
    #[serde(default)]
    pub sender_thread_id: Option<Id>,
    #[serde(default)]
    pub scheduled_task_id: Option<Id>,
    #[serde(default, deserialize_with = "lenient")]
    pub linked_sender: Option<LinkedSender>,
    /// T3 Code compacted before sending this message.
    #[serde(default)]
    pub idle_compaction: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct LinkedSender {
    #[serde(default)]
    pub title: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum MessageContext {
    Versioned { records: Vec<ContextRecord> },
    Records(Vec<ContextRecord>),
}

impl MessageContext {
    pub fn records(&self) -> &[ContextRecord] {
        match self {
            Self::Versioned { records } | Self::Records(records) => records,
        }
    }
}

/// Something the prompt refers to by a chip, such as an attached file.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextRecord {
    #[serde(default, deserialize_with = "nullable")]
    pub context_id: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub kind: Arc<str>,
    #[serde(default)]
    pub attachment_id: Option<Id>,
    #[serde(default)]
    pub label: Option<Arc<str>>,
    #[serde(default)]
    pub path: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    #[serde(rename = "type", default, deserialize_with = "nullable")]
    pub kind: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub id: Id,
    #[serde(default, deserialize_with = "nullable")]
    pub name: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub mime_type: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub size_bytes: u64,
}

impl Attachment {
    pub fn is_image(&self) -> bool {
        &*self.kind == "image"
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ModelSwitch {
    #[serde(default, deserialize_with = "lenient")]
    pub from: Option<ModelSelection>,
    #[serde(default, deserialize_with = "lenient")]
    pub to: Option<ModelSelection>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AssistantMessage {
    pub message_id: Id,
    #[serde(default, deserialize_with = "nullable")]
    pub text: Arc<str>,
    #[serde(default)]
    pub phase: Option<Arc<str>>,
    #[serde(default)]
    pub delivery: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub attachments: Vec<Attachment>,
    /// How large the images are that the text shows, by their paths.
    #[serde(default, deserialize_with = "nullable")]
    pub media_sizes: FxHashMap<Arc<str>, Dimensions>,
    #[serde(default, deserialize_with = "nullable")]
    pub streaming: bool,
}

impl AssistantMessage {
    /// Sent mid-turn while the agent keeps working.
    pub fn is_async(&self) -> bool {
        self.delivery.as_deref() == Some("async")
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reasoning {
    #[serde(default, deserialize_with = "nullable")]
    pub text: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub text_omitted: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub streaming: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProposedPlan {
    pub plan_id: Id,
    #[serde(default, deserialize_with = "nullable")]
    pub markdown: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub streaming: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct TodoList {
    #[serde(default, deserialize_with = "nullable")]
    pub steps: Vec<TodoStep>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct TodoStep {
    #[serde(default, deserialize_with = "nullable")]
    pub text: Arc<str>,
    #[serde(default)]
    pub status: ItemStatus,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Command {
    #[serde(default, deserialize_with = "nullable")]
    pub input: Arc<str>,
    #[serde(default)]
    pub description: Option<Arc<str>>,
    #[serde(default)]
    pub output: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub output_omitted: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub output_indicates_failure: bool,
    #[serde(default)]
    pub exit_code: Option<i64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FileChange {
    #[serde(default, deserialize_with = "nullable")]
    pub file_name: Arc<str>,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    #[serde(default)]
    pub diff_str: Option<Arc<str>>,
    #[serde(default)]
    pub operation: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub changes: Vec<ChangedFile>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChangedFile {
    #[serde(default, deserialize_with = "nullable")]
    pub path: Arc<str>,
    #[serde(default)]
    pub old_path: Option<Arc<str>>,
    #[serde(default)]
    pub operation: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct FileSearch {
    #[serde(default)]
    pub pattern: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub results: Vec<Value>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WebSearch {
    #[serde(default, deserialize_with = "nullable")]
    pub patterns: Vec<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub results: Vec<WebResult>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct WebResult {
    #[serde(default)]
    pub title: Option<Arc<str>>,
    #[serde(default)]
    pub url: Option<Arc<str>>,
    #[serde(default)]
    pub snippet: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DynamicTool {
    #[serde(default)]
    pub tool_name: Option<Arc<str>>,
    #[serde(default)]
    pub input: Value,
    #[serde(default)]
    pub output: Value,
    #[serde(default)]
    pub viewed_image_path: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    pub viewed_image_dimensions: Option<Dimensions>,
    #[serde(default, deserialize_with = "nullable")]
    pub output_omitted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct Dimensions {
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subagent {
    #[serde(default)]
    pub subagent_id: Option<Id>,
    #[serde(default)]
    pub origin: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub prompt: Arc<str>,
    #[serde(default)]
    pub child_thread_id: Option<Id>,
    #[serde(default)]
    pub progress: Option<Arc<str>>,
    #[serde(default)]
    pub result: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Notification {
    #[serde(default, deserialize_with = "lenient")]
    pub source: Option<NotificationSource>,
    #[serde(default)]
    pub outcome: ItemStatus,
    #[serde(default, deserialize_with = "nullable")]
    pub summary: Arc<str>,
    #[serde(default)]
    pub detail: Option<Arc<str>>,
    #[serde(default, rename = "sourceRunId")]
    pub source_run_id: Option<Id>,
}

wire_enum!(NotificationKind {
    Subagent = "subagent", DelegatedTask = "delegated_task", Command = "command",
    BackgroundCommand = "background_command", Monitor = "monitor", BackgroundTask = "background_task", System = "system",
});

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotificationSource {
    #[serde(default)]
    pub kind: NotificationKind,
    #[serde(default, deserialize_with = "nullable")]
    pub task_ids: Vec<Id>,
    #[serde(default)]
    pub child_thread_id: Option<Id>,
    /// What an older kind of background task was.
    #[serde(default)]
    pub work: Option<Arc<str>>,
    #[serde(default, deserialize_with = "lenient")]
    pub command_count: Option<u32>,
}

impl Notification {
    pub fn kind(&self) -> NotificationKind {
        let Some(source) = &self.source else {
            return NotificationKind::Unknown;
        };
        match source.kind {
            NotificationKind::BackgroundCommand => NotificationKind::Command,
            NotificationKind::BackgroundTask if source.work.as_deref() == Some("subagent") => {
                NotificationKind::Subagent
            }
            kind => kind,
        }
    }

    /// A command the agent left running finished.
    pub fn is_command_completion(&self) -> bool {
        self.kind() == NotificationKind::Command && self.outcome == ItemStatus::Completed
    }

    /// Splits `Command "…" finished (exit 0)` after the command, however long that is.
    pub fn about_command(&self) -> Option<(&str, &str)> {
        const ENDS: [&str; 4] = ["finished", "failed", "was stopped", "updated"];
        let is_one = self.source.as_ref()?.command_count.is_none_or(|count| count == 1);
        if !is_one || !self.summary.starts_with("Command \"") || self.summary.contains("\" and command \"") {
            return None;
        }
        let at = self.summary.rfind("\" ")?;
        let (command, end) = self.summary.split_at(at);
        let rest = ENDS.iter().find_map(|word| end[2..].strip_prefix(word))?;
        let is_exit = |rest: &str| {
            rest.strip_prefix(" (exit ")
                .and_then(|rest| rest.strip_suffix(')'))
                .is_some_and(|code| code.parse::<i64>().is_ok())
        };
        (rest.is_empty() || is_exit(rest)).then_some((command, end))
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Compaction {
    #[serde(default)]
    pub summary: Option<Arc<str>>,
    #[serde(default)]
    pub before_token_count: Option<f64>,
    #[serde(default)]
    pub after_token_count: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ItemError {
    pub failure: Failure,
    #[serde(default, deserialize_with = "lenient")]
    pub retry: Option<Retry>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Failure {
    #[serde(default)]
    pub class: Option<Arc<str>>,
    #[serde(default)]
    pub code: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub message: Arc<str>,
    #[serde(default)]
    pub reset_at: Option<Ts>,
}

impl Failure {
    pub fn is_usage_limit(&self) -> bool {
        self.class.as_deref() == Some("usage_limit")
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Retry {
    #[serde(default)]
    pub attempt: u32,
    #[serde(default)]
    pub max_attempts: Option<u32>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SystemNotice {
    #[serde(default, deserialize_with = "nullable")]
    pub message: Arc<str>,
    #[serde(default)]
    pub level: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApprovalRequest {
    #[serde(default)]
    pub request_id: Option<Id>,
    #[serde(default)]
    pub request_kind: Option<Arc<str>>,
    #[serde(default)]
    pub prompt: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserInputRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub questions: Vec<Question>,
    #[serde(default, deserialize_with = "lenient")]
    pub question_answer: Option<QuestionAnswer>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Question {
    #[serde(default)]
    pub id: Option<Arc<str>>,
    #[serde(default)]
    pub header: Option<Arc<str>>,
    #[serde(default)]
    pub question: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub options: Vec<QuestionOption>,
    #[serde(default, deserialize_with = "nullable")]
    pub multi_select: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub required: bool,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct QuestionOption {
    #[serde(default, deserialize_with = "nullable")]
    pub label: Arc<str>,
    /// What stands for the label in the answer.
    #[serde(default, deserialize_with = "lenient")]
    pub value: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuestionAnswer {
    #[serde(default)]
    pub request_id: Option<Arc<str>>,
    /// The questions as they were put, by their ids.
    #[serde(default)]
    pub question_text_by_id: Value,
    #[serde(default)]
    pub answers: Value,
    #[serde(default)]
    pub attachments_by_question_id: Value,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretRequest {
    #[serde(default, deserialize_with = "nullable")]
    pub label: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub reason: Arc<str>,
    #[serde(default)]
    pub secret_status: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub fields: Vec<SecretField>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct SecretField {
    #[serde(default, deserialize_with = "nullable")]
    pub label: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ThreadReference {
    #[serde(default)]
    pub target_thread_id: Option<Id>,
    /// What a fork started from.
    #[serde(default, deserialize_with = "lenient")]
    pub source: Option<ForkSource>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ForkSource {
    #[serde(rename = "type")]
    pub kind: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct InterruptResult {
    /// Why the run stopped.
    #[serde(default, deserialize_with = "nullable")]
    pub message: Arc<str>,
}

/// Another model took over, and was told what happened so far.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Handoff {
    #[serde(default, deserialize_with = "nullable")]
    pub from_model_selections: Vec<ModelSelection>,
    #[serde(default, deserialize_with = "nullable")]
    pub from_provider_instance_ids: Vec<Arc<str>>,
    #[serde(default)]
    pub to_model: Option<Arc<str>>,
    #[serde(default)]
    pub to_provider_instance_id: Option<Arc<str>>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_open_a_thread_from_anywhere() {
        let environment: Environment = serde_json::from_str(r#"{"environmentId":"a-1"}"#).unwrap();
        assert_eq!(environment.thread_link("b_2"), "https://app.t3.codes/threads/a-1/b_2");
        assert_eq!(environment.thread_link("a/b.c~"), "https://app.t3.codes/threads/a-1/a%2Fb%2Ec%7E");
    }

    #[test]
    fn unknown_and_malformed_bodies_do_not_fail_the_item() {
        let base = r#""id":"i","runId":null,"ordinal":3,"status":"completed","updatedAt":"2026-12-31T11:07:54.123Z""#;
        let item = TurnItem::parse(&format!(r#"{{{base},"type":"hologram","extra":1}}"#)).unwrap();
        assert_eq!(item.body, ItemBody::Other("hologram".into()));
        let item = TurnItem::parse(&format!(r#"{{{base},"type":"error","failure":7}}"#)).unwrap();
        assert_eq!(item.body, ItemBody::Other("error".into()));
        assert!(TurnItem::parse("[]").is_none());
    }

    #[test]
    fn reads_declined_tools() {
        let item = TurnItem::parse(
            r#"{"id":"i","type":"command_execution","input":"ls","ordinal":1,"status":"cancelled","title":" ",
                "toolNonExecutionKind":"declined","updatedAt":"2026-12-31T11:07:54.123Z","exitCode":null}"#,
        )
        .unwrap();
        assert!(item.declined && item.never_ran && item.status.is_stopped());
        assert_eq!(item.title, None);
        let ItemBody::Command(command) = item.body else { panic!() };
        assert_eq!((&*command.input, command.exit_code), ("ls", None));
    }

    #[test]
    fn notifications_name_their_command() {
        let about = |summary: &str, count: u32| {
            let raw = serde_json::json!({ "outcome": "completed", "summary": summary, "source": { "kind": "command", "commandCount": count } });
            let notification: Notification = serde_json::from_str(&raw.to_string()).unwrap();
            notification.about_command().map(|(command, end)| format!("{command}|{end}"))
        };
        assert_eq!(
            about(r#"Command "cargo test" finished (exit 0)"#, 1).unwrap(),
            r#"Command "cargo test|" finished (exit 0)"#
        );
        assert_eq!(about(r#"Command "echo "a" b" was stopped"#, 1).unwrap(), r#"Command "echo "a" b|" was stopped"#);
        assert_eq!(about(r#"Command "cargo test" finished"#, 2), None);
        assert_eq!(about(r#"Command "a" and command "b" finished"#, 1), None);
        assert_eq!(about(r#"Command "a" finished at last"#, 1), None);
        assert_eq!(about("Agent finished", 1), None);
    }
}
