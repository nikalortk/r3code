//! What the server says about a pull request.

use std::{fmt, sync::Arc};

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::{
    model::{PullRequestState, lenient, nullable, wire_enum},
    time::Ts,
};

/// Writes an enum as the server reads it.
macro_rules! written {
    ($($name:ident),+) => {$(
        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }
    )+};
}

wire_enum!(Action {
    Merge = "merge", Ready = "ready", Draft = "draft", Close = "close", Reopen = "reopen",
    EnableAutoMerge = "enable-auto-merge", DisableAutoMerge = "disable-auto-merge",
    UpdateBranch = "update-branch", Revert = "revert", DeleteBranch = "delete-branch",
    ApproveWorkflows = "approve-workflows",
});
wire_enum!(MergeMethod { Merge = "merge", Squash = "squash", Rebase = "rebase", FastForward = "fast-forward" });
wire_enum!(
    /// How a branch catches up with its base.
    UpdateMethod { Merge = "merge", Rebase = "rebase" }
);
wire_enum!(Mergeability { Mergeable = "mergeable", Conflicting = "conflicting" });
wire_enum!(Verdict { Comment = "comment", Approve = "approve", RequestChanges = "request-changes" });
wire_enum!(CheckStatus {
    Pending = "pending", ActionRequired = "action-required", Success = "success", Failure = "failure",
    Skipped = "skipped", Neutral = "neutral", Cancelled = "cancelled",
});
wire_enum!(CommentKind { Issue = "issue-comment", Line = "review-comment", Review = "review" });
wire_enum!(
    /// The side of a diff: what was there before is on the left.
    Side { Left = "left", Right = "right" }
);
wire_enum!(Reacted {
    ThumbsUp = "thumbs-up", ThumbsDown = "thumbs-down", Laugh = "laugh", Hooray = "hooray",
    Confused = "confused", Heart = "heart", Rocket = "rocket", Eyes = "eyes",
});
wire_enum!(
    /// Whether the user read a file, and whether it changed since.
    Viewed { No = "unviewed", Yes = "viewed", Outdated = "dismissed" }
);
wire_enum!(
    /// What all reviews together mean for the pull request.
    Decision { Approved = "approved", ChangesRequested = "changes-requested", Required = "review-required" }
);
wire_enum!(ReviewerKind { User = "user", Team = "team" });
written!(Action, ReviewerKind, MergeMethod, UpdateMethod, Verdict, CommentKind, Side, Reacted);

impl Reacted {
    /// In the order the hosts offer them.
    pub const ALL: [Self; 8] = [
        Self::ThumbsUp,
        Self::ThumbsDown,
        Self::Laugh,
        Self::Hooray,
        Self::Confused,
        Self::Heart,
        Self::Rocket,
        Self::Eyes,
    ];

    pub fn emoji(self) -> &'static str {
        match self {
            Self::ThumbsUp => "👍",
            Self::ThumbsDown => "👎",
            Self::Laugh => "😄",
            Self::Hooray => "🎉",
            Self::Confused => "😕",
            Self::Heart => "❤️",
            Self::Rocket => "🚀",
            Self::Eyes => "👀",
            Self::Unknown => "",
        }
    }
}

impl MergeMethod {
    /// What the button that does it says.
    pub fn label(self) -> &'static str {
        match self {
            Self::Merge | Self::Unknown => "Merge",
            Self::Squash => "Squash and merge",
            Self::Rebase => "Rebase and merge",
            Self::FastForward => "Fast-forward merge",
        }
    }
}

/// Reads a list without the entries that this version does not know.
fn known<'de, D: Deserializer<'de>, T: Default + PartialEq + Deserialize<'de>>(
    deserializer: D,
) -> Result<Vec<T>, D::Error> {
    let all = Option::<Vec<T>>::deserialize(deserializer)?.unwrap_or_default();
    Ok(all.into_iter().filter(|entry| *entry != T::default()).collect())
}

/// Someone on the host.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Actor {
    pub login: Arc<str>,
    #[serde(default)]
    pub name: Option<Arc<str>>,
    /// Where their picture is.
    #[serde(default)]
    pub avatar_url: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub is_bot: bool,
}

impl Actor {
    /// Hosts don't tell upper from lower case in logins.
    pub fn is(&self, login: &str) -> bool {
        self.login.eq_ignore_ascii_case(login)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Label {
    pub name: Arc<str>,
    /// Six hexadecimal digits.
    #[serde(default, deserialize_with = "nullable")]
    pub color: Arc<str>,
    #[serde(default)]
    pub description: Option<Arc<str>>,
}

/// Someone who can be asked for a review.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerCandidate {
    #[serde(flatten)]
    pub actor: Actor,
    pub id: Arc<str>,
    #[serde(default)]
    pub kind: ReviewerKind,
    #[serde(default, deserialize_with = "nullable")]
    pub is_requested: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LabelCandidate {
    #[serde(flatten)]
    pub label: Label,
    #[serde(default, deserialize_with = "nullable")]
    pub is_applied: bool,
}

/// What the user can choose from, which may not be all that the host has.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Candidates<T> {
    pub candidates: Vec<T>,
    #[serde(default, rename = "truncated", deserialize_with = "nullable")]
    pub is_truncated: bool,
}

/// Something that was made for a pull request, such as a report.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifact {
    pub number: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub name: Arc<str>,
    #[serde(default)]
    pub author: Option<Arc<str>>,
    #[serde(default)]
    pub commit_sha: Option<Arc<str>>,
    #[serde(default)]
    pub markdown: Option<Arc<str>>,
    /// Only there for those that are a web page.
    #[serde(default)]
    pub html_updated_at: Option<Arc<str>>,
}

/// A page of them, and the one web page that was asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Artifacts {
    pub items: Vec<Artifact>,
    #[serde(default, deserialize_with = "nullable")]
    pub has_next_page: bool,
    #[serde(default)]
    pub html: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Lines {
    pub additions: u64,
    pub deletions: u64,
}

/// The changed lines by what their files are.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
pub struct Breakdown {
    pub code: Lines,
    pub tests: Lines,
    pub mocks: Lines,
    pub generated: Lines,
    #[serde(default)]
    pub docs: Lines,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Check {
    pub name: Arc<str>,
    pub status: CheckStatus,
    #[serde(default)]
    pub description: Option<Arc<str>>,
    #[serde(default)]
    pub url: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checks {
    #[serde(default)]
    pub state: PullRequestState,
    pub checks: Vec<Check>,
    #[serde(default)]
    pub workflow_approvals_required: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reaction {
    pub content: Reacted,
    pub count: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub viewer_has_reacted: bool,
}

/// What the host can do at all.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    #[serde(default, deserialize_with = "nullable")]
    pub diff: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub comment: bool,
    #[serde(default, deserialize_with = "known")]
    pub actions: Vec<Action>,
    #[serde(default, deserialize_with = "known")]
    pub merge_methods: Vec<MergeMethod>,
    #[serde(default, deserialize_with = "nullable")]
    pub delete_branch: bool,
    #[serde(default, deserialize_with = "known")]
    pub update_methods: Vec<UpdateMethod>,
    #[serde(default, deserialize_with = "nullable")]
    pub reactions: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub review: ReviewCapabilities,
    #[serde(default, deserialize_with = "nullable")]
    pub edit: EditCapabilities,
    #[serde(default, deserialize_with = "nullable")]
    pub reviewers: ReviewerCapabilities,
    #[serde(default, deserialize_with = "nullable")]
    pub labels: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub artifacts: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewerCapabilities {
    #[serde(default, deserialize_with = "nullable")]
    pub request: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub list_candidates: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub search_candidates: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewCapabilities {
    #[serde(default, deserialize_with = "nullable")]
    pub inline_comment: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub reply: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub resolve: bool,
    #[serde(default, deserialize_with = "known")]
    pub verdicts: Vec<Verdict>,
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EditCapabilities {
    #[serde(default, deserialize_with = "nullable")]
    pub change_request: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub comment: bool,
}

/// What the user may do. The server grants what the host does not tell.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Permissions {
    #[serde(default, deserialize_with = "known")]
    pub actions: Vec<Action>,
    #[serde(default, deserialize_with = "nullable")]
    pub comment: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub resolve: bool,
    #[serde(default, deserialize_with = "known")]
    pub verdicts: Vec<Verdict>,
    #[serde(default, deserialize_with = "known")]
    pub update_methods: Vec<UpdateMethod>,
    #[serde(default)]
    pub edit_change_request: Option<bool>,
    #[serde(default, deserialize_with = "nullable")]
    pub request_reviewers: bool,
    #[serde(default)]
    pub labels: Option<bool>,
}

/// The ways to merge that the repository allows.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
pub struct MergeCapabilities {
    #[serde(default, deserialize_with = "nullable")]
    merge: bool,
    #[serde(default, deserialize_with = "nullable")]
    squash: bool,
    #[serde(default, deserialize_with = "nullable")]
    rebase: bool,
    #[serde(default, rename = "fast-forward", deserialize_with = "nullable")]
    fast_forward: bool,
}

impl MergeCapabilities {
    pub fn allow(&self, method: MergeMethod) -> bool {
        match method {
            MergeMethod::Merge => self.merge,
            MergeMethod::Squash => self.squash,
            MergeMethod::Rebase => self.rebase,
            MergeMethod::FastForward => self.fast_forward,
            MergeMethod::Unknown => false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Detail {
    /// The kind of host, such as "github".
    #[serde(default, deserialize_with = "nullable")]
    pub provider: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub capabilities: Capabilities,
    #[serde(default, deserialize_with = "nullable")]
    pub viewer_permissions: Permissions,
    pub repository: Arc<str>,
    pub number: u64,
    pub title: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub body: Arc<str>,
    pub url: Arc<str>,
    #[serde(default)]
    pub author: Option<Actor>,
    pub state: PullRequestState,
    #[serde(default, deserialize_with = "nullable")]
    pub is_draft: bool,
    #[serde(default)]
    pub mergeability: Mergeability,
    #[serde(default, deserialize_with = "nullable")]
    pub additions: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub deletions: u64,
    #[serde(default, deserialize_with = "nullable")]
    pub changed_files: u64,
    pub head_branch: Arc<str>,
    /// Another repository, when the work is in a fork.
    #[serde(default)]
    pub head_repository_name_with_owner: Option<Arc<str>>,
    #[serde(default)]
    pub head_sha: Option<Arc<str>>,
    pub base_branch: Arc<str>,
    pub created_at: Ts,
    pub updated_at: Ts,
    #[serde(default, deserialize_with = "lenient")]
    pub merged_at: Option<Ts>,
    #[serde(default, deserialize_with = "lenient")]
    pub closed_at: Option<Ts>,
    /// Who was asked for a review and did not give one yet.
    #[serde(default, deserialize_with = "nullable")]
    pub reviewers: Vec<Actor>,
    #[serde(default, deserialize_with = "nullable")]
    pub labels: Vec<Label>,
    #[serde(default, deserialize_with = "nullable")]
    pub checks: Vec<Check>,
    #[serde(default, deserialize_with = "nullable")]
    pub merge_capabilities: MergeCapabilities,
    /// The user's login on the host.
    #[serde(default)]
    pub viewer: Option<Arc<str>>,
    /// "up-to-date", "behind" or "unknown".
    #[serde(default)]
    pub base_comparison: Option<Arc<str>>,
    #[serde(default)]
    pub behind_by: Option<u64>,
    /// `None` when the host has no such thing.
    #[serde(default)]
    pub auto_merge_enabled: Option<bool>,
    #[serde(default)]
    pub workflow_approvals_required: Option<u64>,
    #[serde(default)]
    pub review_decision: Decision,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: Arc<str>,
    /// Comments in a [`ReviewThread`] don't say theirs.
    #[serde(default)]
    pub kind: CommentKind,
    #[serde(default)]
    pub author: Option<Actor>,
    #[serde(default, deserialize_with = "nullable")]
    pub body: Arc<str>,
    pub created_at: Ts,
    #[serde(default, deserialize_with = "lenient")]
    pub edited_at: Option<Ts>,
    #[serde(default)]
    pub url: Option<Arc<str>>,
    #[serde(default)]
    pub path: Option<Arc<str>>,
    /// What a review decided, in the host's words.
    #[serde(default)]
    pub review_state: Option<Arc<str>>,
    /// Whether an approval still counts, where the host tells.
    #[serde(default)]
    pub approval_confirmed: Option<bool>,
    #[serde(default, deserialize_with = "nullable")]
    pub reactions: Vec<Reaction>,
    #[serde(default)]
    pub can_edit: Option<bool>,
}

impl Comment {
    pub fn is_by_bot(&self) -> bool {
        self.author.as_ref().is_some_and(|author| author.is_bot)
    }
}

/// A conversation about a line, or about the pull request as a whole.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewThread {
    pub id: Arc<str>,
    #[serde(default)]
    pub path: Option<Arc<str>>,
    #[serde(default)]
    pub line: Option<u32>,
    #[serde(default)]
    pub side: Side,
    #[serde(default, deserialize_with = "nullable")]
    pub is_resolved: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub is_outdated: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub comments: Vec<Comment>,
    /// How many there are, when not all of them came along.
    #[serde(default)]
    pub comment_count: Option<usize>,
    #[serde(default)]
    pub next_comments_cursor: Option<Arc<str>>,
    #[serde(default)]
    pub can_resolve: Option<bool>,
}

/// A page of replies.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Replies {
    pub comments: Vec<Comment>,
    #[serde(default)]
    pub next_cursor: Option<Arc<str>>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Commit {
    pub oid: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub message_headline: Arc<str>,
    pub committed_date: Ts,
    #[serde(default)]
    pub additions: Option<u64>,
    #[serde(default)]
    pub deletions: Option<u64>,
    #[serde(default, deserialize_with = "nullable")]
    pub authors: Vec<Actor>,
}

/// The start of a commit's name, which is enough to recognise it.
pub fn short(oid: &str) -> &str {
    oid.get(..7).unwrap_or(oid)
}

#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Activity {
    /// Whose approval counts, where the host tells.
    #[serde(default)]
    pub current_approvers: Option<Vec<Actor>>,
    #[serde(default, deserialize_with = "nullable")]
    pub comments: Vec<Comment>,
    /// How many the host has, the replies in conversations included.
    #[serde(default)]
    pub comment_count: Option<u64>,
    /// Whether the host has more comments than these.
    #[serde(default, deserialize_with = "nullable")]
    pub comments_truncated: bool,
    #[serde(default, deserialize_with = "nullable")]
    pub review_threads: Vec<ReviewThread>,
    #[serde(default, deserialize_with = "nullable")]
    pub overview_threads: Vec<ReviewThread>,
    #[serde(default, deserialize_with = "nullable")]
    pub commits: Vec<Commit>,
    /// Those to the pull request itself.
    #[serde(default, deserialize_with = "nullable")]
    pub reactions: Vec<Reaction>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct ViewedFile {
    pub path: Arc<str>,
    pub state: Viewed,
}

#[derive(Debug, Deserialize)]
pub(crate) struct ViewedFiles {
    pub files: Vec<ViewedFile>,
}

impl fmt::Display for Reacted {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        formatter.write_str(self.emoji())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use serde_json::{Value, json};

    use super::*;

    /// A pull request that is open, can be merged, and belongs to "ada".
    pub fn detail(changes: Value) -> Detail {
        let actions = ["merge", "ready", "draft", "close", "reopen", "enable-auto-merge", "disable-auto-merge"];
        let mut detail = json!({
            "provider": "github",
            "capabilities": {
                "diff": true, "comment": true, "actions": actions, "mergeMethods": ["merge", "squash", "rebase"],
                "review": { "inlineComment": true, "reply": true, "resolve": true,
                    "verdicts": ["comment", "approve", "request-changes"] },
                "edit": { "changeRequest": true, "comment": true }, "reactions": true
            },
            "viewerPermissions": { "actions": actions, "comment": true, "resolve": true,
                "verdicts": ["comment", "approve", "request-changes"], "requestReviewers": true },
            "projectId": "p", "repository": "acme/app", "number": 7, "title": "Add a door",
            "body": "", "url": "https://github.com/acme/app/pull/7", "author": { "login": "ada" },
            "state": "open", "isDraft": false, "mergeability": "mergeable", "additions": 3, "deletions": 1,
            "changedFiles": 1, "headBranch": "door", "baseBranch": "main", "headSha": "0123456789",
            "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-02T00:00:00Z",
            "mergedAt": null, "closedAt": null, "reviewers": [], "labels": [], "checks": [],
            "mergeCapabilities": { "merge": true, "squash": true, "rebase": false }, "viewer": "ada"
        });
        for (key, value) in changes.as_object().unwrap() {
            detail[key] = value.clone();
        }
        serde_json::from_str(&detail.to_string()).unwrap()
    }

    pub fn comment(id: &str, login: &str, body: &str, day: u32) -> Value {
        json!({ "id": id, "kind": "issue-comment", "author": { "login": login, "isBot": login.ends_with("bot") },
            "body": body, "createdAt": format!("2026-01-{day:02}T00:00:00Z"), "url": null, "path": null,
            "reviewState": null })
    }

    pub fn activity(value: Value) -> Activity {
        serde_json::from_str(&value.to_string()).unwrap()
    }

    #[test]
    fn what_later_versions_add_is_left_out() {
        let detail = detail(json!({
            "capabilities": { "actions": ["merge", "teleport"], "mergeMethods": ["octopus", "squash"] },
            "state": "sleeping", "somethingNew": { "a": 1 }
        }));
        assert_eq!(detail.capabilities.actions, [Action::Merge]);
        assert_eq!(detail.capabilities.merge_methods, [MergeMethod::Squash]);
        assert_eq!(detail.state, PullRequestState::Unknown);
        assert!(!detail.capabilities.review.reply);
    }

    #[test]
    fn a_commit_is_recognised_by_its_start() {
        assert_eq!(short("0123456789"), "0123456");
        assert_eq!(short("012"), "012");
    }
}
