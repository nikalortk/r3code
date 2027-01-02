//! What a pull request's state means: which actions it allows, and what its checks add up to.

use super::{
    conversation::Outcome,
    model::{Action, Check, CheckStatus, Checks, Comment, CommentKind, Detail, MergeMethod, Mergeability, Verdict},
};
use crate::model::PullRequestState;

/// What all checks together say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overall {
    None,
    Pending,
    Failing,
    Passing,
}

impl Check {
    pub fn is_failed(&self) -> bool {
        matches!(self.status, CheckStatus::Failure | CheckStatus::Cancelled)
    }

    /// Whether a run of GitHub's waits until someone lets it start.
    pub fn is_workflow_approval(&self) -> bool {
        let run = self.url.as_deref().and_then(|url| url.split_once("/actions/runs/"));
        self.status == CheckStatus::ActionRequired
            && run.is_some_and(|(_, run)| run.starts_with(|c: char| c.is_ascii_digit()))
    }

    pub fn is_pending(&self) -> bool {
        matches!(self.status, CheckStatus::Pending | CheckStatus::ActionRequired)
    }
}

impl Overall {
    pub fn of(checks: &[Check]) -> Self {
        if checks.is_empty() {
            Self::None
        } else if checks.iter().any(Check::is_failed) {
            Self::Failing
        } else if checks.iter().any(Check::is_pending) {
            Self::Pending
        } else if checks.iter().any(|check| check.status == CheckStatus::Success) {
            Self::Passing
        } else {
            Self::None
        }
    }
}

/// "3 of 7 failing" or "All checks passed".
pub fn describe(checks: &[Check]) -> String {
    let count = |is: fn(&Check) -> bool| checks.iter().filter(|check| is(check)).count();
    let counted = |count: usize, one: &str| format!("{count} {one}{}", if count == 1 { "" } else { "s" });
    let total = checks.len();
    let failed = count(Check::is_failed);
    let workflows = count(Check::is_workflow_approval);
    let others = count(|check| check.status == CheckStatus::ActionRequired) - workflows;
    let running = count(|check| check.status == CheckStatus::Pending);
    let passed = count(|check| check.status == CheckStatus::Success);
    match () {
        () if total == 0 => "No checks reported".into(),
        () if failed > 0 => format!("{failed} of {total} failing"),
        () if workflows > 0 && others > 0 => {
            format!("{} and {} awaiting action", counted(workflows, "workflow"), counted(others, "check"))
        }
        () if workflows > 0 => format!("{} awaiting approval", counted(workflows, "workflow")),
        () if others > 0 => format!("{} awaiting action", counted(others, "check")),
        () if running > 0 => format!("{running} of {total} running"),
        () if passed == total => "All checks passed".into(),
        () => format!("{passed} of {total} passing"),
    }
}

/// The checks in the order their list shows them: what needs someone, what runs, and the rest.
pub fn grouped(checks: &[Check]) -> [(&'static str, Vec<&Check>); 3] {
    let all = |is: fn(CheckStatus) -> bool| checks.iter().filter(|check| is(check.status)).collect();
    use CheckStatus::{ActionRequired, Cancelled, Failure, Pending};
    [
        ("Needs attention", all(|status| matches!(status, Failure | Cancelled | ActionRequired))),
        ("Running", all(|status| status == Pending)),
        ("Completed", all(|status| !matches!(status, Failure | Cancelled | ActionRequired | Pending))),
    ]
}

/// The one thing the header offers to do next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Primary {
    Merged,
    Closed,
    /// Asks the agent to resolve the conflicts.
    Resolve,
    Ready,
    /// It merges by itself as soon as it can.
    Armed,
    EnableAutoMerge,
    Merge,
}

/// Whether the user already approved it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnReview {
    Approve,
    Approved,
}

impl Detail {
    /// Whether the host can do it, the user may, and it makes sense now.
    pub fn can(&self, action: Action) -> bool {
        if !self.capabilities.actions.contains(&action) || !self.viewer_permissions.actions.contains(&action) {
            return false;
        }
        let is_open = self.state == PullRequestState::Open;
        let is_mergeable = !self.is_draft && self.mergeability != Mergeability::Conflicting;
        match action {
            Action::Reopen => self.state == PullRequestState::Closed,
            Action::Revert => self.state == PullRequestState::Merged,
            Action::DeleteBranch => !is_open && self.capabilities.delete_branch,
            _ if !is_open => false,
            Action::UpdateBranch => self.is_behind() && !self.update_methods().is_empty(),
            Action::ApproveWorkflows => self.workflow_approvals_required.unwrap_or_default() > 0,
            Action::Ready => self.is_draft,
            Action::Draft => !self.is_draft,
            Action::Merge => is_mergeable && !self.merge_methods().is_empty(),
            Action::EnableAutoMerge => {
                is_mergeable && self.auto_merge_enabled == Some(false) && !self.merge_methods().is_empty()
            }
            Action::DisableAutoMerge => self.auto_merge_enabled == Some(true),
            Action::Close => true,
            Action::Unknown => false,
        }
    }

    pub fn merge_methods(&self) -> Vec<MergeMethod> {
        let methods = self.capabilities.merge_methods.iter().copied();
        methods.filter(|method| self.merge_capabilities.allow(*method)).collect()
    }

    /// The way to merge that is used unless the user picks another: the one they picked last.
    pub fn merge_method(&self, last: MergeMethod) -> Option<MergeMethod> {
        let allowed = self.merge_methods();
        allowed.iter().copied().find(|method| *method == last).or(allowed.first().copied())
    }

    pub fn update_methods(&self) -> Vec<super::model::UpdateMethod> {
        let allowed = &self.viewer_permissions.update_methods;
        self.capabilities.update_methods.iter().copied().filter(|method| allowed.contains(method)).collect()
    }

    /// Whether the base moved on since, and nothing else stands in the way.
    pub fn is_behind(&self) -> bool {
        self.state == PullRequestState::Open
            && self.base_comparison.as_deref() == Some("behind")
            && self.mergeability == Mergeability::Mergeable
    }

    pub fn is_conflicting(&self) -> bool {
        self.state == PullRequestState::Open && self.mergeability == Mergeability::Conflicting
    }

    pub fn primary(&self) -> Option<Primary> {
        match self.state {
            PullRequestState::Merged => return Some(Primary::Merged),
            PullRequestState::Closed => return Some(Primary::Closed),
            PullRequestState::Open | PullRequestState::Unknown => {}
        }
        if self.is_conflicting() {
            return Some(Primary::Resolve);
        }
        if self.is_draft {
            return self.can(Action::Ready).then_some(Primary::Ready);
        }
        if self.auto_merge_enabled == Some(true) {
            return Some(Primary::Armed);
        }
        let is_passing = matches!(Overall::of(&self.checks), Overall::Passing | Overall::None);
        if !is_passing && self.can(Action::EnableAutoMerge) {
            return Some(Primary::EnableAutoMerge);
        }
        self.can(Action::Merge).then_some(Primary::Merge)
    }

    /// Puts newer checks in place of those that came with the rest.
    pub fn with_checks(&self, newer: &Checks) -> Self {
        let is_merged = self.state == PullRequestState::Merged || newer.state == PullRequestState::Unknown;
        Self {
            state: if is_merged { self.state } else { newer.state },
            checks: newer.checks.clone(),
            workflow_approvals_required: newer.workflow_approvals_required.or(self.workflow_approvals_required),
            ..self.clone()
        }
    }

    fn is_viewer(&self, login: Option<&super::model::Actor>) -> bool {
        self.viewer.as_deref().is_some_and(|viewer| login.is_some_and(|login| login.is(viewer)))
    }

    pub fn can_comment(&self) -> bool {
        self.capabilities.comment && self.viewer_permissions.comment
    }

    pub fn can_reply(&self) -> bool {
        self.capabilities.review.reply && self.viewer_permissions.comment
    }

    pub fn can_resolve(&self) -> bool {
        self.capabilities.review.resolve && self.viewer_permissions.resolve
    }

    pub fn can_comment_on_lines(&self) -> bool {
        self.capabilities.review.inline_comment && self.viewer_permissions.comment
    }

    /// Whether there is a list of people to ask for a review.
    pub fn lists_reviewers(&self) -> bool {
        self.capabilities.reviewers.request && self.capabilities.reviewers.list_candidates
    }

    pub fn can_change_labels(&self) -> bool {
        self.capabilities.labels && self.viewer_permissions.labels.unwrap_or(true)
    }

    /// The verdicts a review can have.
    pub fn verdicts(&self) -> Vec<Verdict> {
        let allowed = &self.viewer_permissions.verdicts;
        self.capabilities.review.verdicts.iter().copied().filter(|verdict| allowed.contains(verdict)).collect()
    }

    /// Whether the title and the description can be changed.
    pub fn can_edit(&self) -> bool {
        self.capabilities.edit.change_request
            && self
                .viewer_permissions
                .edit_change_request
                .unwrap_or_else(|| self.is_viewer(self.author.as_ref()) || self.can(Action::Merge))
    }

    pub fn can_edit_comment(&self, comment: &Comment) -> bool {
        self.capabilities.edit.comment
            && comment.kind != CommentKind::Review
            && comment.can_edit.unwrap_or_else(|| self.is_viewer(comment.author.as_ref()))
    }

    /// Whether the header offers to approve it, or says that the user did.
    pub fn own_review(&self, outcomes: &[Outcome]) -> Option<OwnReview> {
        let is_open = self.state == PullRequestState::Open && !self.is_draft;
        let is_others = self.viewer.is_some() && !self.is_viewer(self.author.as_ref());
        if !is_open || !is_others || !self.verdicts().contains(&Verdict::Approve) {
            return None;
        }
        let own = outcomes.iter().find(|outcome| self.is_viewer(outcome.actor.as_ref()));
        let is_approved = own.is_some_and(|own| own.verdict == Some(Verdict::Approve) && !own.is_outdated);
        Some(if is_approved { OwnReview::Approved } else { OwnReview::Approve })
    }

    /// What to type to get the branch, where there is such a command.
    pub fn checkout_command(&self) -> Option<String> {
        match &*self.provider {
            "github" => Some(format!("gh pr checkout {}", self.number)),
            "gitlab" => Some(format!("glab mr checkout {}", self.number)),
            _ => None,
        }
    }

    /// The host as its users call it.
    pub fn host_name(&self) -> &'static str {
        match &*self.provider {
            "github" => "GitHub",
            "gitlab" => "GitLab",
            "forgejo" => "Forgejo",
            "bitbucket" => "Bitbucket",
            "azure-devops" => "Azure DevOps",
            _ => "the host",
        }
    }
}

const LONGEST_FAILURE: usize = 320;

/// What the server said went wrong, or else the hint. Some tools only say that they failed.
pub fn readable_failure(reason: &str, hint: &str) -> String {
    let detail = reason.trim();
    let detail = detail
        .split_once(" failed:")
        .filter(|(start, _)| start.starts_with("Pull request operation ") && !start.contains('\n'))
        .map_or(detail, |(_, rest)| rest.trim());
    let lower = detail.trim_end_matches('.').to_lowercase();
    let is_noise = lower.is_empty()
        || lower == "unknown error"
        || lower.ends_with("failed") && lower.split(' ').count() <= 4
        || lower.starts_with("exited with ");
    if is_noise {
        return hint.to_owned();
    }
    match detail.char_indices().nth(LONGEST_FAILURE) {
        Some((end, _)) => format!("{}…", detail[..end].trim_end()),
        None => detail.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::model::tests::detail;
    use super::*;

    fn checks(statuses: &[&str]) -> Vec<Check> {
        statuses
            .iter()
            .map(|status| serde_json::from_value(json!({ "name": "c", "status": status })).unwrap())
            .collect()
    }

    #[test]
    fn checks_add_up_to_what_is_most_pressing() {
        for (statuses, overall, text) in [
            (&[][..], Overall::None, "No checks reported"),
            (&["success", "success"], Overall::Passing, "All checks passed"),
            (&["success", "skipped", "neutral"], Overall::Passing, "1 of 3 passing"),
            (&["skipped"], Overall::None, "0 of 1 passing"),
            (&["success", "pending"], Overall::Pending, "1 of 2 running"),
            (&["action-required", "pending"], Overall::Pending, "1 check awaiting action"),
            (&["failure", "success", "cancelled"], Overall::Failing, "2 of 3 failing"),
            (&["failure", "pending", "action-required"], Overall::Failing, "1 of 3 failing"),
        ] {
            let checks = checks(statuses);
            assert_eq!((Overall::of(&checks), &*describe(&checks)), (overall, text));
        }
        let all = checks(&["skipped", "pending", "failure", "success"]);
        assert_eq!(grouped(&all).map(|(_, checks)| checks.len()), [1, 1, 2]);
    }

    #[test]
    fn the_header_offers_what_comes_next() {
        let primary = |changes: Value| detail(changes).primary();
        let pending = json!([{ "name": "test", "status": "pending" }]);
        assert_eq!(primary(json!({})), Some(Primary::Merge));
        assert_eq!(primary(json!({ "state": "merged" })), Some(Primary::Merged));
        assert_eq!(primary(json!({ "state": "closed" })), Some(Primary::Closed));
        assert_eq!(primary(json!({ "mergeability": "conflicting", "isDraft": true })), Some(Primary::Resolve));
        assert_eq!(primary(json!({ "isDraft": true })), Some(Primary::Ready));
        assert_eq!(primary(json!({ "isDraft": true, "viewerPermissions": {} })), None);
        assert_eq!(primary(json!({ "autoMergeEnabled": true })), Some(Primary::Armed));
        assert_eq!(primary(json!({ "checks": pending })), Some(Primary::Merge), "the host has no automatic merges");
        assert_eq!(primary(json!({ "checks": pending, "autoMergeEnabled": false })), Some(Primary::EnableAutoMerge));
        assert_eq!(primary(json!({ "autoMergeEnabled": false })), Some(Primary::Merge));
        assert_eq!(primary(json!({ "mergeCapabilities": {} })), None, "the repository allows no way to merge");
    }

    #[test]
    fn actions_depend_on_the_state() {
        let open = detail(json!({}));
        assert!(open.can(Action::Merge) && open.can(Action::Draft) && open.can(Action::Close));
        assert!(!open.can(Action::Ready) && !open.can(Action::Reopen) && !open.can(Action::Revert));
        let closed = detail(json!({ "state": "closed" }));
        assert!(closed.can(Action::Reopen) && !closed.can(Action::Close) && !closed.can(Action::Merge));
        assert_eq!(open.merge_methods(), [MergeMethod::Merge, MergeMethod::Squash]);
        assert_eq!(open.merge_method(MergeMethod::Squash), Some(MergeMethod::Squash));
        assert_eq!(open.merge_method(MergeMethod::Rebase), Some(MergeMethod::Merge), "not allowed here");
    }

    #[test]
    fn nobody_is_asked_to_approve_their_own_work() {
        assert_eq!(detail(json!({})).own_review(&[]), None);
        let others = detail(json!({ "viewer": "grace" }));
        assert_eq!(others.verdicts().len(), 3);
        assert_eq!(others.own_review(&[]), Some(OwnReview::Approve));
    }

    #[test]
    fn a_merged_one_stays_merged() {
        let newer =
            Checks { state: PullRequestState::Open, checks: checks(&["success"]), workflow_approvals_required: None };
        let merged = detail(json!({ "state": "merged" })).with_checks(&newer);
        assert_eq!((merged.state, merged.checks.len()), (PullRequestState::Merged, 1));
        assert_eq!(detail(json!({ "state": "closed" })).with_checks(&newer).state, PullRequestState::Open);
    }

    #[test]
    fn failures_say_what_went_wrong_or_what_to_do() {
        let read = |reason: &str| readable_failure(reason, "Try again.");
        assert_eq!(read("Pull request operation merge failed: The branch is protected"), "The branch is protected");
        assert_eq!(read("Pull request operation merge failed: GitHub CLI command failed."), "Try again.");
        assert_eq!(read("exited with code 1"), "Try again.");
        assert_eq!(read(" "), "Try again.");
        assert_eq!(read(&"é".repeat(400)).chars().count(), LONGEST_FAILURE + 1);
    }
}
