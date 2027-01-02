//! What the user can do with a pull request as a whole, and how the page asks whether they mean it.

use gpui::{ClipboardItem, Context, Pixels, Point, SharedString, Window};
use r3code_core::{
    model::PullRequestState,
    pull_request::{
        change::Kind,
        handoff::{self, Finding},
        model::{Action, Detail, MergeMethod, Verdict},
        status::{OwnReview, Primary},
    },
};

use super::{Armed, COPIED, Popup, PullRequestView, SURE, Tab, Wish, fields::Field};
use crate::menu::{Choice, Item, Pick};

/// What the menu calls the page on the host.
pub(super) fn open_label(detail: &Detail) -> &'static str {
    match detail.host_name() {
        "GitHub" => "Open on GitHub",
        "GitLab" => "Open on GitLab",
        "Forgejo" => "Open on Forgejo",
        "Bitbucket" => "Open on Bitbucket",
        "Azure DevOps" => "Open on Azure DevOps",
        _ => "Open on the host",
    }
}

/// What the button says while the host does it.
pub(super) fn doing(action: Action) -> &'static str {
    match action {
        Action::Merge => "Merging...",
        Action::Ready | Action::Draft => "Updating...",
        Action::Close => "Closing...",
        Action::Reopen => "Reopening...",
        Action::EnableAutoMerge => "Enabling...",
        Action::DisableAutoMerge => "Disabling...",
        Action::UpdateBranch => "Updating branch...",
        Action::Revert => "Reverting...",
        Action::DeleteBranch => "Deleting branch...",
        Action::ApproveWorkflows => "Approving...",
        Action::Unknown => "",
    }
}

/// What the "…" button offers, in groups.
fn groups(detail: &Detail, method: Option<MergeMethod>, has_findings: bool, is_busy: bool) -> Vec<Vec<Item>> {
    let item = |pick: Pick| Item::new(Choice::PullRequest(pick), true);
    let run = |action: Action| detail.can(action).then(|| Item::new(Choice::PullRequest(Pick::Run(action)), !is_busy));
    let primary = detail.primary();
    // What the button next to the menu does is not in it again.
    let merge = run(Action::Merge).filter(|_| primary != Some(Primary::Merge));
    let auto = run(Action::EnableAutoMerge).filter(|_| primary != Some(Primary::EnableAutoMerge));
    let ready = run(Action::Ready).filter(|_| primary != Some(Primary::Ready));
    let is_mergeable = detail.can(Action::Merge) || detail.can(Action::EnableAutoMerge);
    let methods = detail.merge_methods();
    let has_methods = is_mergeable && methods.len() > 1;
    let methods =
        methods.into_iter().filter(|_| has_methods).map(|other| item(Pick::Method(other, Some(other) == method)));
    vec![
        vec![item(Pick::Refresh)],
        vec![item(Pick::Ask), item(Pick::Explain), Item::new(Choice::PullRequest(Pick::FixFindings), has_findings)],
        [ready, run(Action::Draft), run(Action::UpdateBranch), merge, auto, run(Action::DisableAutoMerge)]
            .into_iter()
            .flatten()
            .collect(),
        methods.collect(),
        vec![item(Pick::OpenOnHost(open_label(detail))), item(Pick::CopyLink), item(Pick::CopyNumber)],
        [run(Action::Close), run(Action::Reopen), run(Action::Revert), run(Action::DeleteBranch)]
            .into_iter()
            .flatten()
            .collect(),
    ]
}

impl PullRequestView {
    pub(super) fn merge_method(&self) -> Option<MergeMethod> {
        self.detail.as_ref()?.merge_method(self.preferences.merge_method)
    }

    pub(super) fn open_actions(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let has_findings = handoff::has_findings(detail, self.activity.as_deref());
        let groups = groups(detail, self.merge_method(), has_findings, self.running().is_some());
        cx.emit(Wish::Menu { at, groups });
    }

    /// Which comments show.
    pub(super) fn open_filter(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let filter = self.preferences.filter;
        let items = [Pick::Bots(filter.bots), Pick::Resolved(filter.resolved)];
        let groups = vec![items.map(|pick| Item::new(Choice::PullRequest(pick), true)).into()];
        cx.emit(Wish::Menu { at, groups });
    }

    pub(super) fn open_verdicts(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(detail) = &self.detail else { return };
        let item = |verdict| Item::new(Choice::PullRequest(Pick::Verdict(verdict, verdict == self.verdict)), true);
        let groups = vec![detail.verdicts().into_iter().map(item).collect()];
        cx.emit(Wish::Menu { at, groups });
    }

    /// Does what the user chose in a menu.
    pub fn pick(&mut self, pick: Pick, window: &mut Window, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { return };
        match pick {
            Pick::Refresh => {
                self.problem = None;
                self.refresh();
                self.load_diff_again(cx);
            }
            Pick::Ask => cx.emit(Wish::Prompt(handoff::ask(&detail))),
            Pick::Explain => cx.emit(Wish::Prompt(handoff::explain(&detail))),
            Pick::FixFindings => {
                let activity = self.activity.clone().unwrap_or_default();
                cx.emit(Wish::Prompt(handoff::fix_all(&detail, &activity)));
            }
            Pick::Run(action) => self.ask_to_run(action, cx),
            Pick::Method(method, _) => self.prefer(|preferences| preferences.merge_method = method, cx),
            Pick::OpenOnHost(_) => cx.open_url(&detail.url),
            Pick::CopyLink => self.copy(&detail.url, cx),
            Pick::CopyNumber => self.copy(&detail.number.to_string(), cx),
            Pick::Bots(is_on) => self.prefer(|preferences| preferences.filter.bots = !is_on, cx),
            Pick::Resolved(is_on) => self.prefer(|preferences| preferences.filter.resolved = !is_on, cx),
            Pick::Verdict(verdict, _) => {
                self.verdict = verdict;
                self.focus_composer(window, cx);
            }
        }
        cx.notify();
    }

    /// Runs what can be taken back, and asks first about the rest.
    fn ask_to_run(&mut self, action: Action, cx: &mut Context<Self>) {
        let Some(detail) = self.detail.clone() else { return };
        let Some(then) = self.run_of(action) else { return };
        let number = detail.number;
        let (question, note): (String, String) = match action {
            Action::Merge => (
                format!("Merge #{number}?"),
                format!("This merges {} into {}.", detail.head_branch, detail.base_branch),
            ),
            Action::EnableAutoMerge => (
                format!("Enable auto-merge for #{number}?"),
                format!("{} merges it as soon as its requirements are met.", detail.host_name()),
            ),
            Action::Close => {
                (format!("Close #{number}?"), "Its changes are not merged. It can be reopened later.".into())
            }
            Action::Revert => (
                format!("Revert #{number}?"),
                format!("This opens a pull request that undoes its changes in {}.", detail.base_branch),
            ),
            Action::DeleteBranch => (
                format!("Delete branch {}?", detail.head_branch),
                format!(
                    "This deletes {} from {}. Local branches and worktrees are not changed.",
                    detail.head_branch,
                    detail.head_repository_name_with_owner.as_ref().unwrap_or(&detail.repository)
                ),
            ),
            _ => return self.change(then, cx),
        };
        cx.emit(Wish::Confirm { question: question.into(), note: note.into(), then });
    }

    /// What asks the host for an action.
    fn run_of(&self, action: Action) -> Option<Kind> {
        let detail = self.detail.as_ref()?;
        let merges = matches!(action, Action::Merge | Action::EnableAutoMerge);
        let updates = action == Action::UpdateBranch;
        Some(Kind::Run {
            action,
            merge_method: if merges { Some(self.merge_method()?) } else { None },
            update_method: if updates { Some(*detail.update_methods().first()?) } else { None },
            head: self.seen_head.clone().filter(|_| merges || updates),
        })
    }

    pub(super) fn run(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.running().is_none()
            && let Some(kind) = self.run_of(action)
        {
            self.change(kind, cx);
        }
    }

    pub(super) fn is_armed(&self, what: Armed) -> bool {
        self.armed.as_ref().is_some_and(|(armed, _)| *armed == what)
    }

    /// The first click on a button only asks. The second one, if it comes soon, does it.
    pub(super) fn press(&mut self, what: Armed, cx: &mut Context<Self>) {
        if !self.is_armed(what) {
            let wait = cx.spawn(async move |this, cx| {
                cx.background_executor().timer(SURE).await;
                _ = this.update(cx, |this, cx| {
                    this.armed = None;
                    cx.notify();
                });
            });
            self.armed = Some((what, wait));
            cx.notify();
            return;
        }
        self.armed = None;
        match what {
            Armed::Merge => self.run(Action::Merge, cx),
            Armed::AutoMerge => self.run(Action::EnableAutoMerge, cx),
            Armed::Approve => {
                let (verdict, head) = (Verdict::Approve, self.seen_head.clone());
                self.change(Kind::Review { verdict, body: "".into(), comments: Vec::new(), head }, cx);
            }
        }
    }

    /// Whether the user can approve it with one button, or already did. What they are writing for
    /// a review would be lost that way.
    pub(super) fn own_review(&self) -> Option<OwnReview> {
        self.activity.as_ref()?;
        self.detail.as_ref()?.own_review(&self.outcomes)
    }

    pub(super) fn copy(&mut self, text: &str, cx: &mut Context<Self>) {
        let text = SharedString::new(text);
        cx.write_to_clipboard(ClipboardItem::new_string(text.to_string()));
        let wait = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((text, wait));
        cx.notify();
    }

    pub(super) fn has_copied(&self, text: &str) -> bool {
        self.copied.as_ref().is_some_and(|(copied, _)| copied == text)
    }

    /// Asks the thread's agent to fix something.
    pub(super) fn fix(&self, finding: &Finding, cx: &mut Context<Self>) {
        if let Some(detail) = &self.detail {
            cx.emit(Wish::Prompt(handoff::fix(detail, finding)));
        }
    }

    /// Goes to what the newest commits changed.
    pub(super) fn see_new_commits(&mut self, cx: &mut Context<Self>) {
        if let Some(detail) = &self.detail {
            self.seen_head.clone_from(&detail.head_sha);
        }
        self.refresh();
        self.load_diff_again(cx);
        cx.notify();
    }

    pub(super) fn show_popup(&mut self, popup: Popup, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup.as_ref() == Some(&popup) {
            return self.close_popup(window, cx);
        }
        self.popup = Some(popup);
        cx.notify();
    }

    pub(super) fn edit_title(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(detail) = self.detail.clone() {
            self.open_field(Field::Title, &detail.title, window, cx);
        }
    }

    /// Shows what a commit changed.
    pub(super) fn open_commit(&mut self, commit: Option<std::sync::Arc<str>>, cx: &mut Context<Self>) {
        self.popup = None;
        self.code.choose(commit);
        self.load_diff(cx);
        self.show_tab(Tab::Code, cx);
        self.rebuild_code(cx);
    }

    /// The commits that were pushed since the user looked.
    pub(super) fn has_new_commits(&self, detail: &Detail) -> bool {
        detail.state == PullRequestState::Open && self.seen_head.is_some() && self.seen_head != detail.head_sha
    }
}
