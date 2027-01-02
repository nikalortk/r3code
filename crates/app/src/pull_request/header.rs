//! Above the tabs: what the pull request is called, where it stands, and what to do with it.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, anchored, deferred, div,
    prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    change::Kind,
    conversation::Event,
    handoff::{self, Finding},
    model::{Action, Check, Detail, Reacted, Verdict},
    status::{self, Overall, OwnReview, Primary},
};

use super::{
    Armed, Popup, PullRequestView, Tab, Wish, actions,
    fields::Field,
    parts::{self, INSET, Tone},
};
use crate::{
    assets::{Icon, icon},
    theme::{Fonts, fade, theme},
    ui::{self, grouped},
};

/// In a narrower panel, the buttons only have icons.
const NARROW: f32 = 480.;
const CHECKS: f32 = 320.;

/// Where the repository is on its host.
fn repository_url(detail: &Detail) -> Option<&str> {
    let end = detail.url.find(&*detail.repository)? + detail.repository.len();
    Some(&detail.url[..end])
}

impl PullRequestView {
    pub(super) fn header(&mut self, detail: &Arc<Detail>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let is_condensed = self.is_scrolled();
        let body = if is_condensed { self.condensed(detail, cx) } else { self.body(detail, window, cx) };
        div()
            .flex()
            .flex_col()
            .flex_none()
            .border_b_1()
            .border_color(fade(theme().border, 0.6))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .h(px(28.))
                    .pl(px(INSET))
                    .pr(px(INSET))
                    .child(self.crumbs(detail, is_condensed).flex_1())
                    .child(self.buttons(detail, cx)),
            )
            .child(body)
            .children(self.new_commits(detail, cx))
            .child(self.tabs(detail, cx))
    }

    /// The repository and the number. Once the title is out of sight, it is here instead.
    fn crumbs(&self, detail: &Arc<Detail>, is_condensed: bool) -> Div {
        let (_, color) = parts::state_look(detail);
        let url = detail.url.clone();
        let number = div()
            .id("number")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(color)
            .cursor_pointer()
            .hover(|style| style.underline())
            .on_click(move |_, _, cx| cx.open_url(&url))
            .child(SharedString::from(format!("#{}", detail.number)))
            .child(icon(Icon::ExternalLink, 10., color));
        let row = div().flex().min_w_0().items_center().gap(px(4.)).text_color(theme().muted);
        if is_condensed {
            let title =
                ui::cut_off(ui::shared(&detail.title)).font_weight(FontWeight::MEDIUM).text_color(theme().foreground);
            return row.child(number).child(title);
        }
        let repository = repository_url(detail).map(ToOwned::to_owned);
        let name = div().id("repository").min_w_0().truncate().child(ui::shared(&detail.repository)).when_some(
            repository,
            |name, url| {
                name.cursor_pointer().hover(|style| style.underline()).on_click(move |_, _, cx| cx.open_url(&url))
            },
        );
        row.child(name).child(number)
    }

    fn buttons(&self, detail: &Arc<Detail>, cx: &mut Context<Self>) -> Div {
        let more = ui::icon_button("actions", Icon::Ellipsis, 24., 14., theme().muted)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .cursor_pointer()
            .on_click(cx.listener(|this, event: &ClickEvent, _, cx| this.open_actions(event.position(), cx)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .children(self.approve_button(detail, cx))
            .children(self.primary_button(detail, cx))
            .child(more)
    }

    /// What a button says, if there is room for that.
    fn word(&self, word: impl Into<SharedString>) -> SharedString {
        if self.width < NARROW { SharedString::default() } else { word.into() }
    }

    fn approve_button(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        let review = self.own_review()?;
        if review == OwnReview::Approved {
            let word = self.word("You approved");
            return Some(state_badge(Icon::CircleCheck, theme().success, word).into_any_element());
        }
        let is_sending = self.is_changing(|kind| matches!(kind, Kind::Review { verdict: Verdict::Approve, .. }));
        let (symbol, word) = match self.is_armed(Armed::Approve) {
            _ if is_sending => (Icon::Check, "Approving..."),
            true => (Icon::Check, "Confirm approve?"),
            false => (Icon::UserCheck, "Approve"),
        };
        let merges = matches!(detail.primary(), Some(Primary::Merge | Primary::EnableAutoMerge));
        let tone = if merges { Tone::Outline } else { Tone::Primary };
        let button = parts::button("approve", Some(symbol), self.word(word), tone);
        // A review with something in it goes through the composer, where it can be read again.
        let has_draft = !self.review.comments.is_empty() || !self.written(&Field::Review, cx).trim().is_empty();
        let press = cx.listener(move |this, _, window, cx| {
            if has_draft {
                this.verdict = Verdict::Approve;
                this.is_reviewing = true;
                this.open_composer(window, cx);
            } else {
                this.press(Armed::Approve, cx);
            }
        });
        Some(parts::live(button, !is_sending, press).into_any_element())
    }

    /// The one thing that makes sense to do next.
    fn primary_button(&self, detail: &Arc<Detail>, cx: &mut Context<Self>) -> Option<AnyElement> {
        let running = self.running();
        let armed = |what, action, usual: &'static str, sure: &'static str| {
            let word = match running {
                Some(running) if running == action => actions::doing(action),
                _ if self.is_armed(what) => sure,
                _ => usual,
            };
            let symbol = if self.is_armed(what) { Icon::Check } else { Icon::GitMerge };
            let button = parts::button("primary", Some(symbol), self.word(word), Tone::Primary);
            parts::live(button, running.is_none(), cx.listener(move |this, _, _, cx| this.press(what, cx)))
        };
        let primary = detail.primary()?;
        let element = match primary {
            Primary::Merged | Primary::Closed => {
                let (symbol, color) = parts::state_look(detail);
                let word = if primary == Primary::Merged { "Merged" } else { "Closed" };
                state_badge(symbol, color, word.into()).into_any_element()
            }
            Primary::Armed => state_badge(Icon::GitMerge, theme().link, self.word("Auto-merge on")).into_any_element(),
            Primary::Resolve => {
                let word = self.word("Resolve conflicts");
                let button = parts::button("primary", Some(Icon::TriangleAlert), word, Tone::Danger);
                let detail = detail.clone();
                parts::live(
                    button,
                    true,
                    cx.listener(move |_, _, _, cx| cx.emit(Wish::Prompt(handoff::resolve_conflicts(&detail)))),
                )
                .into_any_element()
            }
            Primary::Ready => {
                let word = if running == Some(Action::Ready) { "Updating..." } else { "Ready for review" };
                let button = parts::button("primary", Some(Icon::PullRequest), self.word(word), Tone::Primary);
                parts::live(button, running.is_none(), cx.listener(|this, _, _, cx| this.run(Action::Ready, cx)))
                    .into_any_element()
            }
            Primary::EnableAutoMerge => {
                armed(Armed::AutoMerge, Action::EnableAutoMerge, "Auto-merge", "Confirm auto-merge?").into_any_element()
            }
            Primary::Merge => {
                let usual = self.merge_method()?.label();
                armed(Armed::Merge, Action::Merge, usual, "Confirm merge?").into_any_element()
            }
        };
        Some(element)
    }

    fn body(&mut self, detail: &Arc<Detail>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let fonts = Fonts::get(cx).clone();
        let author = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .text_color(theme().muted)
            .child(parts::person(detail.author.as_ref()))
            .child(parts::dot())
            .child(div().flex_none().child(SharedString::from(format!("updated {}", parts::ago(detail.updated_at)))));
        let checkout = detail.checkout_command().map(|command| {
            self.copied_code("checkout", command.into(), &fonts, cx).ml_auto().text_color(theme().muted)
        });
        div()
            .mt(px(4.))
            .px(px(INSET))
            .pb(px(INSET))
            .child(self.title(detail, window, cx))
            .child(div().flex().mt(px(8.)).min_h(px(20.)).items_center().gap(px(8.)).child(author).children(checkout))
            .child(self.branches(detail, &fonts, cx).mt(px(16.)))
    }

    fn title(&mut self, detail: &Arc<Detail>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = self.width - 2. * INSET;
        if let Some(field) = self.field_with_buttons(&Field::Title, "Title", "Save", width, window, cx) {
            return div().child(field);
        }
        let edit = detail.can_edit().then(|| {
            ui::icon_button("edit-title", Icon::Pencil, 24., 12., theme().muted)
                .cursor_pointer()
                .invisible()
                .group_hover("title", |style| style.visible())
                .on_click(cx.listener(|this, _, window, cx| this.edit_title(window, cx)))
        });
        let title = div()
            .flex_1()
            .min_w_0()
            .line_clamp(2)
            .text_ellipsis()
            .text_size(px(16.))
            .line_height(px(22.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(ui::shared(&detail.title));
        div().group("title").flex().min_h(px(24.)).items_center().gap(px(4.)).child(title).children(edit)
    }

    /// Where the changes go, where they come from, and how many there are.
    fn branches(&self, detail: &Detail, fonts: &Fonts, cx: &mut Context<Self>) -> Div {
        let behind = detail.is_behind().then(|| {
            let can_update = detail.can(Action::UpdateBranch) && self.running().is_none();
            let button = ui::icon_button("update-branch", Icon::TriangleAlert, 20., 14., theme().warning);
            parts::live(button, can_update, cx.listener(|this, _, _, cx| this.run(Action::UpdateBranch, cx)))
        });
        let updating = (self.running() == Some(Action::UpdateBranch)).then(|| parts::muted("Updating branch..."));
        let names = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .text_color(theme().muted)
            .children(behind)
            .child(self.copied_code("base", ui::shared(&detail.base_branch), fonts, cx))
            .child(icon(Icon::ArrowLeft, 14., fade(theme().muted, 0.6)).flex_none())
            .child(self.copied_code("head", ui::shared(&detail.head_branch), fonts, cx));
        div()
            .flex()
            .min_h(px(20.))
            .items_center()
            .gap(px(8.))
            .child(names)
            .children(updating)
            .child(size(detail, 12., fonts))
    }

    /// Code that a click copies.
    fn copied_code(
        &self,
        id: &'static str,
        text: SharedString,
        fonts: &Fonts,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let has_copied = self.has_copied(&text);
        let note = div().absolute().inset_0().flex().items_center().justify_center().child("Copied");
        div()
            .id(id)
            .relative()
            .min_w_0()
            .px(px(4.))
            .py(px(2.))
            .rounded(px(theme().round(4.)))
            .font_family(fonts.code.clone())
            .cursor_pointer()
            .hover(|style| style.bg(fade(theme().accent, 0.6)).text_color(theme().foreground))
            .child(ui::cut_off(text.clone()).when(has_copied, |text| text.invisible()))
            .when(has_copied, |code| code.child(note))
            .on_click(cx.listener(move |this, _, _, cx| this.copy(&text, cx)))
    }

    /// The same in one line, once the page has scrolled.
    fn condensed(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let fonts = Fonts::get(cx);
        let branch = |name: &Arc<str>| ui::cut_off(ui::shared(name)).font_family(fonts.code.clone());
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(INSET))
            .pt(px(4.))
            .pb(px(8.))
            .text_color(theme().muted)
            .child(parts::avatar(detail.author.as_ref(), parts::AVATAR))
            .child(div().flex_none().child(parts::ago(detail.updated_at)))
            .child(div().flex_none().w(px(1.)).h(px(12.)).bg(fade(theme().border, 0.7)))
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(11.))
                    .text_color(fade(theme().muted, 0.8))
                    .child(branch(&detail.base_branch).flex_none().max_w(px(160.)))
                    .child(icon(Icon::ArrowLeft, 12., fade(theme().muted, 0.6)).flex_none())
                    .child(branch(&detail.head_branch)),
            )
            .child(size(detail, 11., fonts))
    }

    /// Says that what the user looks at is not the newest any more.
    fn new_commits(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<Div> {
        let seen = self.seen_head.as_deref().filter(|_| self.has_new_commits(detail))?;
        let short = r3code_core::pull_request::model::short(seen);
        let text = format!("New commits were pushed. A merge or review still applies to {short}.");
        let load = parts::live(
            parts::button("load-new-commits", None, "Load new commits", Tone::Outline),
            true,
            cx.listener(|this, _, _, cx| this.see_new_commits(cx)),
        );
        let alert = parts::alert(false, None, text.into(), vec![load.into_any_element()]);
        Some(div().px(px(INSET)).pb(px(8.)).child(alert))
    }

    fn tabs(&self, detail: &Arc<Detail>, cx: &mut Context<Self>) -> Div {
        let view = cx.entity();
        let tabs = [(Tab::Summary, "Summary".into()), (Tab::Timeline, "Timeline".into()), (Tab::Code, "Code".into())];
        let tabs = parts::segmented("pull-request-tab", &tabs, self.tab, move |tab, _, cx| {
            view.update(cx, |view, cx| view.show_tab(tab, cx));
        });
        let beside = match self.tab {
            Tab::Summary if detail.can(Action::ApproveWorkflows) => Some(self.workflows_button(cx)),
            Tab::Summary => Some(self.checks_button(detail, cx)),
            Tab::Timeline => Some(self.timeline_counts(cx)),
            Tab::Code => None,
        };
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .px(px(INSET))
            .py(px(8.))
            .border_t_1()
            .border_color(fade(theme().border, 0.6))
            .child(tabs)
            .children(beside)
    }

    fn workflows_button(&self, cx: &mut Context<Self>) -> AnyElement {
        let is_running = self.running() == Some(Action::ApproveWorkflows);
        let word = if is_running { "Approving..." } else { "Approve workflows to run" };
        let button = parts::button("approve-workflows", Some(Icon::CirclePlay), word, Tone::Outline);
        parts::live(
            button,
            self.running().is_none(),
            cx.listener(|this, _, _, cx| this.run(Action::ApproveWorkflows, cx)),
        )
        .into_any_element()
    }

    /// What the checks add up to. A click lists them.
    fn checks_button(&self, detail: &Detail, cx: &mut Context<Self>) -> AnyElement {
        let overall = Overall::of(&detail.checks);
        let (symbol, color) = parts::overall_look(overall);
        let button = div()
            .id("checks")
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .px(px(6.))
            .rounded(px(theme().round(6.)))
            .text_color(theme().muted)
            .child(icon(symbol, 14., color).flex_none())
            .child(ui::cut_off(status::describe(&detail.checks)));
        if overall == Overall::None {
            return button.into_any_element();
        }
        button
            .cursor_pointer()
            .hover(|style| style.bg(theme().accent).text_color(theme().foreground))
            .on_click(cx.listener(|this, _, window, cx| this.show_popup(Popup::Checks, window, cx)))
            .into_any_element()
    }

    /// How much there is on the timeline, and in which order.
    fn timeline_counts(&self, cx: &mut Context<Self>) -> AnyElement {
        let activity = self.activity.as_ref();
        let count = |symbol: Icon, count: Option<usize>| {
            let text = match count {
                Some(count) => grouped(count as u64),
                None if self.activity_error.is_some() => "-".into(),
                None => "…".into(),
            };
            div().flex().items_center().gap(px(4.)).child(icon(symbol, 12., theme().muted)).child(text)
        };
        let comments = activity.map(|_| self.items.iter().map(|item| item.comments().count()).sum());
        let approvals = self.outcomes.iter().filter(|outcome| outcome.verdict == Some(Verdict::Approve)).count();
        let is_oldest_first = self.preferences.oldest_first;
        let order = parts::button(
            "timeline-order",
            Some(Icon::ArrowDownUp),
            if is_oldest_first { "Oldest first" } else { "Newest first" },
            Tone::Quiet,
        );
        let order = parts::live(
            order,
            true,
            cx.listener(move |this, _, _, cx| {
                this.prefer(|preferences| preferences.oldest_first = !is_oldest_first, cx);
            }),
        );
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .text_size(px(11.))
            .text_color(theme().muted)
            .child(count(Icon::MessageSquare, comments))
            .child(count(Icon::GitCommit, activity.map(|activity| activity.commits.len())))
            .when(approvals > 0, |row| {
                let color = theme().success;
                row.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(4.))
                        .text_color(color)
                        .child(icon(Icon::UserCheck, 12., color))
                        .child(grouped(approvals as u64)),
                )
            })
            .child(order)
            .into_any_element()
    }

    /// What went wrong last, until the user has read it.
    pub(super) fn problem(&self, cx: &mut Context<Self>) -> Option<Div> {
        let problem = self.problem.as_ref()?;
        let dismiss = ui::icon_button("dismiss-problem", Icon::X, 24., 14., theme().muted).cursor_pointer().on_click(
            cx.listener(|this, _, _, cx| {
                this.problem = None;
                cx.notify();
            }),
        );
        let alert =
            parts::alert(true, Some(problem.title.clone()), problem.reason.clone(), vec![dismiss.into_any_element()]);
        Some(div().flex_none().px(px(INSET)).pt(px(8.)).child(alert))
    }

    /// Stands in for a pull request that could not be read.
    pub(super) fn unavailable(&self, reason: &SharedString, cx: &mut Context<Self>) -> Div {
        let retry = parts::live(
            parts::button("retry", None, "Try again", Tone::Outline),
            true,
            cx.listener(|this, _, _, cx| {
                this.detail_error = None;
                this.load_detail();
                cx.notify();
            }),
        );
        let open = self.url.clone().map(|url| {
            let button = parts::button("open-on-host", Some(Icon::ExternalLink), "Open in browser", Tone::Quiet);
            parts::live(button, true, move |_, _, cx| cx.open_url(&url))
        });
        notice(
            format!("Couldn't load #{}", self.reference.number).into(),
            reason.clone(),
            [Some(retry.into_any_element()), open.map(IntoElement::into_any_element)].into_iter().flatten().collect(),
        )
    }

    /// What lies over the page, and what closes it when the user clicks next to it.
    pub(super) fn popup(
        &mut self,
        detail: &Arc<Detail>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let popup = self.popup.clone()?;
        let content = match popup {
            Popup::Checks => div().absolute().top(px(self.popup_top())).right(px(INSET)).child(self.checks(detail, cx)),
            Popup::Composer => {
                let bottom = super::composer::BUTTON + 12. + 8.;
                let composer = self.composer(detail, window, cx);
                div().absolute().bottom(px(bottom)).right(px(INSET)).child(composer)
            }
            Popup::Commits => div().absolute().top(px(self.popup_top() + 40.)).left(px(INSET)).child(self.commits(cx)),
            Popup::Reactions { subject, at } => {
                let choices = self.reaction_choices(subject, cx);
                div().child(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(choices)))
            }
        };
        let close = cx.listener(|this, _: &gpui::MouseDownEvent, window, cx| this.close_popup(window, cx));
        let behind = div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, close).child(content);
        Some(behind.into_any_element())
    }

    /// Where the header ends. What hangs from it begins there.
    fn popup_top(&self) -> f32 {
        self.header_height.get()
    }

    fn checks(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let groups = status::grouped(&detail.checks).into_iter().filter(|(_, checks)| !checks.is_empty());
        let groups = groups.map(|(name, checks)| {
            let title = div().px(px(8.)).pt(px(8.)).pb(px(2.)).text_size(px(11.)).text_color(theme().muted).child(name);
            let rows = checks.into_iter().enumerate();
            div().child(title).children(
                rows.map(|(index, check)| self.check(SharedString::from(format!("{name}-{index}")), check, cx)),
            )
        });
        let title = div()
            .px(px(8.))
            .pt(px(4.))
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .child(status::describe(&detail.checks));
        parts::popover(CHECKS.min(self.width - 2. * INSET))
            .p(px(6.))
            .child(title)
            .child(div().id("all-checks").max_h(px(280.)).overflow_y_scroll().children(groups))
    }

    /// A check. A click opens what the host knows about it.
    pub(super) fn check(&self, id: impl Into<gpui::ElementId>, check: &Check, cx: &mut Context<Self>) -> Stateful<Div> {
        let (symbol, color, state) = parts::check_look(check.status);
        let group = SharedString::from(format!("check-{}", check.name));
        let fix = check.is_failed().then(|| {
            let check = check.clone();
            let button = parts::button("fix", Some(Icon::Hammer), "Fix in this thread", Tone::Quiet);
            parts::live(
                button,
                true,
                cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.fix(&Finding::Check(&check), cx);
                    this.close_popup(window, cx);
                }),
            )
        });
        div()
            .id(id)
            .group(group)
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(28.))
            .px(px(8.))
            .rounded(px(theme().round(6.)))
            .hover(|style| style.bg(fade(theme().accent, 0.6)))
            .child(icon(symbol, 14., color).flex_none())
            .child(ui::cut_off(ui::shared(&check.name)).flex_1())
            .child(div().flex_none().text_color(theme().muted).child(state))
            .children(fix)
            .when_some(check.url.clone(), |row, url| row.cursor_pointer().on_click(move |_, _, cx| cx.open_url(&url)))
    }

    /// The commits whose changes can be looked at alone.
    fn commits(&self, cx: &mut Context<Self>) -> Div {
        let fonts = Fonts::get(cx).clone();
        let chosen = self.code.commit().cloned();
        let row = |id: usize, commit: Option<Arc<str>>, name: SharedString, cx: &mut Context<Self>| {
            let is_on = commit == chosen;
            let short = commit.as_ref().map(|oid| {
                div()
                    .flex_none()
                    .font_family(fonts.code.clone())
                    .text_color(theme().muted)
                    .child(r3code_core::pull_request::model::short(oid).to_owned())
            });
            let check = is_on.then(|| icon(Icon::Check, 14., theme().foreground));
            div()
                .id(("commit", id))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(theme().round(6.)))
                .cursor_pointer()
                .hover(|style| style.bg(theme().accent))
                .child(div().flex_none().size(px(14.)).children(check))
                .child(ui::cut_off(name).flex_1())
                .children(short)
                .on_click(cx.listener(move |this, _, _, cx| this.open_commit(commit.clone(), cx)))
        };
        let mut rows = vec![row(0, None, "All commits".into(), cx)];
        let commits = self.activity.iter().flat_map(|activity| activity.commits.iter().rev());
        for (index, commit) in commits.enumerate() {
            rows.push(row(index + 1, Some(commit.oid.clone()), ui::shared(&commit.message_headline), cx));
        }
        let list = div().id("commits").max_h(px(320.)).overflow_y_scroll().children(rows);
        parts::popover(CHECKS.max(360.).min(self.width - 2. * INSET)).p(px(6.)).child(list)
    }

    fn reaction_choices(&self, subject: Option<Arc<str>>, cx: &mut Context<Self>) -> Div {
        let known = self.reactions_of(subject.as_ref());
        let choices = Reacted::ALL.iter().enumerate().map(|(index, &reaction)| {
            let is_on = known.iter().any(|known| known.content == reaction && known.viewer_has_reacted);
            let subject = subject.clone();
            div()
                .id(("reaction", index))
                .flex()
                .items_center()
                .justify_center()
                .size(px(28.))
                .rounded(px(theme().round(6.)))
                .text_size(px(16.))
                .line_height(px(24.))
                .cursor_pointer()
                .when(is_on, |choice| choice.bg(fade(theme().primary, 0.1)))
                .hover(|style| style.bg(theme().accent))
                .child(reaction.emoji())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.close_popup(window, cx);
                    this.change(Kind::React { subject: subject.clone(), reaction, is_added: !is_on }, cx);
                }))
        });
        parts::popover(8. * 28. + 7. * 2. + 2. * 5.).p(px(4.)).child(div().flex().gap(px(2.)).children(choices))
    }
}

/// How many files changed, and how many lines.
fn size(detail: &Detail, size: f32, fonts: &Fonts) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .text_size(px(size))
        .text_color(theme().muted)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(5.))
                .child(icon(Icon::FileDiff, size + 2., theme().muted))
                .child(parts::counted(detail.changed_files as usize, "file")),
        )
        .child(parts::lines(detail.additions, detail.deletions, size, fonts))
}

/// Looks like a button, but only says something.
fn state_badge(symbol: Icon, color: gpui::Hsla, word: SharedString) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .px(px(7.))
        .rounded(px(theme().round(8.)))
        .border_1()
        .border_color(theme().border)
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(icon(symbol, 14., color).flex_none())
        .when(!word.is_empty(), |badge| badge.child(word))
}

/// Says in the middle of the page why there is nothing to see.
pub(super) fn notice(title: SharedString, reason: SharedString, buttons: Vec<AnyElement>) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .p(px(24.))
        .text_center()
        .child(div().text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(title))
        .child(div().max_w(px(360.)).text_color(theme().muted).child(reason))
        .child(div().flex().gap(px(8.)).mt(px(8.)).children(buttons))
}

/// The name of something that happened, for the timeline.
pub(super) fn event_name(event: &Event) -> &'static str {
    match event {
        Event::Opened { .. } => "Pull request opened",
        Event::Merged(_) => "Pull request merged",
        Event::Closed(_) => "Pull request closed",
        Event::Commit(_) | Event::Review(..) | Event::Thread(_) | Event::Comments(_) => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repositories_have_their_own_page() {
        let json = r#"{"repository":"o/r","number":7,"title":"t","url":"https://github.com/o/r/pull/7","state":"open",
            "headBranch":"a","baseBranch":"main","createdAt":"2026-01-01T00:00:00Z","updatedAt":"2026-01-01T00:00:00Z"}"#;
        let detail: Detail = serde_json::from_str(json).expect("a pull request");
        assert_eq!(repository_url(&detail), Some("https://github.com/o/r"));
    }
}
