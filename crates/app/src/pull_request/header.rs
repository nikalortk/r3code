//! Above the tabs: what the pull request is called, where it stands, and what to do with it.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, ElementId, FontWeight, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, anchored,
    canvas, deferred, div, prelude::FluentBuilder, px, relative,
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
    parts::{self, INSET, Tone, state_badge},
    people::decision_look,
    tips,
};
use crate::{
    assets::{Icon, icon},
    theme::{Fonts, fade, theme},
    ui::{self, grouped},
};

/// In a narrower panel, the buttons only have icons.
const NARROW: f32 = 480.;
const CHECKS: f32 = 320.;
const COMMITS: f32 = 448.;
/// How many commits are listed at first, and how many more each time.
pub(super) const COMMIT_PAGE: usize = 10;
/// The one line that the title and the branches turn into once the page has scrolled.
const CONDENSED: f32 = 28.;
/// The page has to scroll this much further than what is hidden then.
const SLACK: f32 = 32.;
/// This close to the top, all of the header is back.
const TOP: f32 = 4.;

/// Where the repository is on its host.
pub(super) fn repository_url(detail: &Detail) -> Option<&str> {
    let end = detail.url.find(&*detail.repository)? + detail.repository.len();
    Some(&detail.url[..end])
}

impl PullRequestView {
    pub(super) fn header(&mut self, detail: &Arc<Detail>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let is_condensed = self.condensed.contains(&self.tab);
        let body = if is_condensed {
            self.condensed_body(detail, cx)
        } else {
            let height = self.fold.clone();
            let measure = canvas(move |bounds, _, _| height.set(f32::from(bounds.size.height)), |_, (), _, _| {});
            self.body(detail, window, cx).relative().child(measure.absolute().inset_0())
        };
        let crumbs = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .px(px(INSET))
            .child(self.crumbs(detail, is_condensed, cx).flex_1())
            .child(self.buttons(detail, cx));
        div()
            .flex()
            .flex_col()
            .flex_none()
            .pt(px(4.))
            .border_b_1()
            .border_color(fade(theme().border, 0.6))
            .child(crumbs)
            .child(body)
            .children(self.new_commits(detail, cx))
            .child(self.tabs(detail, cx))
    }

    /// Shrinks the header while the page is scrolled. What the user reads stays where it is.
    pub(super) fn fold_header(&mut self) {
        let list = match self.tab {
            Tab::Summary => &self.summary.list,
            Tab::Timeline => &self.timeline.list,
            Tab::Code => &self.code.rows.list,
            Tab::Artifacts => return,
        };
        let top = list.logical_scroll_top();
        let above = (0..top.item_ix).map(|index| list.bounds_for_item(index).map_or(40., |row| row.size.height.into()));
        let scrolled = above.sum::<f32>() + f32::from(top.offset_in_item);
        let fold = self.fold.get();
        if self.condensed.contains(&self.tab) {
            if scrolled < TOP {
                self.condensed.remove(&self.tab);
            }
        } else if fold > 0. && scrolled > fold + SLACK {
            list.scroll_by(px(CONDENSED - fold));
            self.condensed.insert(self.tab);
        }
    }

    /// The repository and the number. Once the title is out of sight, it is here instead.
    fn crumbs(&self, detail: &Arc<Detail>, is_condensed: bool, cx: &mut Context<Self>) -> Div {
        let (_, color) = parts::state_look(detail);
        let (url, other_url) = (detail.url.clone(), detail.url.clone());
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
            .on_mouse_down(MouseButton::Middle, move |_, _, cx| cx.open_url(&other_url))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, event: &MouseDownEvent, _, cx| this.open_link_menu(event.position, cx)),
            )
            .child(SharedString::from(format!("#{}", detail.number)))
            .child(icon(Icon::ExternalLink, 10., color));
        let number = ui::tipped(number, actions::open_label(detail));
        let row = div().flex().min_w_0().items_center().gap(px(6.)).font_weight(FontWeight::MEDIUM);
        if is_condensed {
            let title = div().id("crumb-title").min_w_0().truncate().child(ui::shared(&detail.title));
            return row.child(number).child(ui::tipped(title, ui::shared(&detail.title)));
        }
        let repository = repository_url(detail).map(ToOwned::to_owned);
        let name = div()
            .id("repository")
            .min_w_0()
            .truncate()
            .text_color(theme().muted)
            .child(ui::shared(&detail.repository))
            .when_some(repository, |name, url| {
                let link = name.cursor_pointer().hover(|style| style.text_color(theme().foreground).underline());
                ui::tipped(
                    link.on_click(move |_, _, cx| cx.open_url(&url)),
                    format!("Open {} repository", detail.repository),
                )
            });
        row.child(name).child(number)
    }

    fn buttons(&self, detail: &Arc<Detail>, cx: &mut Context<Self>) -> Div {
        let more = ui::icon_button("actions", Icon::Ellipsis, 24., 16., theme().muted);
        let more = parts::opener(more, cx.listener(|this, at, _, cx| this.open_actions(*at, cx)));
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
        // A review with something in it goes through the composer, where it can be read again.
        let has_draft = !self.review.comments.is_empty() || !self.written(&Field::Review, cx).trim().is_empty();
        let is_sending = self.is_changing(|kind| matches!(kind, Kind::Review { verdict: Verdict::Approve, .. }));
        let (symbol, word) = match self.is_armed(Armed::Approve) {
            _ if has_draft => (Icon::MessageSquare, "Finish review"),
            _ if is_sending => (Icon::Check, "Approving..."),
            true => (Icon::Check, "Confirm approve?"),
            false => (Icon::Check, "Approve"),
        };
        let merges = matches!(detail.primary(), Some(Primary::Merge | Primary::EnableAutoMerge));
        let tone = if merges { Tone::Outline } else { Tone::Primary };
        let button = parts::button("approve", Some(symbol), self.word(word), tone);
        let press = cx.listener(move |this, _, window, cx| {
            if has_draft {
                this.verdict = Verdict::Approve;
                this.is_reviewing = true;
                this.open_composer(window, cx);
            } else {
                this.press(Armed::Approve, window, cx);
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
            parts::live(button, running.is_none(), cx.listener(move |this, _, window, cx| this.press(what, window, cx)))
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
            .child(self.person("author", detail.author.as_ref(), cx))
            .child(parts::dot())
            .child(div().flex_none().child(SharedString::from(format!("updated {}", parts::ago(detail.updated_at)))));
        let checkout = detail.checkout_command().map(|command| {
            let tip = format!("Copy checkout command: {command}");
            self.copied_code("checkout", command.into(), tip, &fonts, cx).ml_auto().text_color(theme().muted)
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
        let pencil = detail.can_edit().then(|| {
            self.pencil("edit-title", "Edit title", Field::Title, detail.title.clone(), cx)
                .invisible()
                .group_hover("title", |style| style.visible())
        });
        let title = div()
            .id("title")
            .flex_1()
            .min_w_0()
            .line_clamp(2)
            .text_ellipsis()
            .text_size(px(16.))
            .line_height(px(22.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(ui::shared(&detail.title));
        let title = ui::tipped(title, ui::shared(&detail.title));
        div().group("title").flex().min_h(px(24.)).items_center().gap(px(4.)).child(title).children(pencil)
    }

    /// The branch that the changes go to. It warns when that has newer commits.
    fn base(&self, detail: &Detail, symbol_size: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let base = div().id("base").flex().min_w_0().items_center().gap(px(4.));
        if !detail.is_behind() {
            return ui::tipped(
                base.child(ui::cut_off(ui::shared(&detail.base_branch))),
                ui::shared(&detail.base_branch),
            );
        }
        let view = cx.entity();
        base.text_color(theme().warning)
            .child(ui::cut_off(ui::shared(&detail.base_branch)))
            .child(icon(Icon::TriangleAlert, symbol_size, theme().warning).flex_none())
            .hoverable_tooltip(move |_, cx| tips::behind(view.clone(), cx))
            .tooltip_show_delay(tips::DELAY)
    }

    /// Where the changes go, where they come from, and how many there are.
    fn branches(&self, detail: &Detail, fonts: &Fonts, cx: &mut Context<Self>) -> Div {
        let updating = (self.running() == Some(Action::UpdateBranch)).then(|| parts::muted("Updating branch..."));
        let tip = format!("Copy pull request branch: {}", detail.head_branch);
        let names = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .font_family(fonts.code.clone())
            .text_color(fade(theme().muted, 0.7))
            .child(self.base(detail, 14., cx).flex_none().max_w(relative(0.4)))
            .child(icon(Icon::ArrowLeft, 14., fade(theme().muted, 0.6)).flex_none())
            .child(self.copied_code("head", ui::shared(&detail.head_branch), tip, fonts, cx));
        let files = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .child(icon(Icon::FileDiff, 14., theme().muted))
            .child(parts::counted(detail.changed_files as usize, "file"));
        div()
            .flex()
            .min_h(px(20.))
            .items_center()
            .gap(px(8.))
            .text_color(theme().muted)
            .child(names)
            .children(updating)
            .child(files)
            .child(self.size(detail, 12., fonts, cx))
    }

    /// How many lines changed. It tells more about them while the pointer rests on it.
    fn size(&self, detail: &Detail, size: f32, fonts: &Fonts, cx: &mut Context<Self>) -> Stateful<Div> {
        let view = cx.entity();
        div()
            .id("size")
            .flex_none()
            .child(parts::lines(detail.additions, detail.deletions, size, fonts))
            .tooltip(move |_, cx| tips::breakdown(view.clone(), cx))
            .tooltip_show_delay(tips::DELAY)
    }

    /// Code that a click copies.
    fn copied_code(
        &self,
        id: &'static str,
        text: SharedString,
        tip: String,
        fonts: &Fonts,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let has_copied = self.has_copied(&text);
        let note = div().absolute().inset_0().flex().items_center().justify_center().child("Copied");
        let code = div()
            .id(id)
            .relative()
            .min_w_0()
            .px(px(4.))
            .py(px(2.))
            .rounded(px(theme().round(4.)))
            .font_family(fonts.code.clone())
            .cursor_pointer()
            .hover(|style| style.bg(fade(theme().accent, 0.45)).text_color(theme().foreground))
            .child(ui::cut_off(text.clone()).when(has_copied, |text| text.invisible()))
            .when(has_copied, |code| code.child(note))
            .on_click(cx.listener(move |this, _, _, cx| this.copy(&text, cx)));
        ui::code_tipped(code, tip)
    }

    /// The same in one line, once the page has scrolled.
    fn condensed_body(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let fonts = Fonts::get(cx).clone();
        let who = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .child(self.avatar(detail.author.as_ref(), parts::AVATAR, false, cx))
            .child(parts::ago(detail.updated_at));
        let branches = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .font_family(fonts.code.clone())
            .text_size(px(11.))
            .text_color(fade(theme().muted, 0.65))
            .child(self.base(detail, 12., cx).flex_none().max_w(relative(0.4)))
            .child(icon(Icon::ArrowLeft, 12., fade(theme().muted, 0.6)).flex_none())
            .child(ui::cut_off(ui::shared(&detail.head_branch)));
        let files = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .text_size(px(11.))
            .child(icon(Icon::FileDiff, 12., theme().muted))
            .child(grouped(detail.changed_files));
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(CONDENSED))
            .px(px(INSET))
            .pt(px(4.))
            .pb(px(8.))
            .text_color(theme().muted)
            .child(who)
            .child(div().flex_none().w(px(1.)).h(px(12.)).bg(fade(theme().border, 0.7)))
            .child(branches)
            .child(files)
            .child(self.size(detail, 11., &fonts, cx))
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
        let mut tabs =
            vec![(Tab::Summary, "Summary".into()), (Tab::Timeline, "Timeline".into()), (Tab::Code, "Code".into())];
        if detail.capabilities.artifacts {
            tabs.push((Tab::Artifacts, "Artifacts".into()));
        }
        let tabs = parts::segmented("pull-request-tab", &tabs, self.tab, move |tab, _, cx| {
            view.update(cx, |view, cx| view.show_tab(tab, cx));
        });
        let beside = match self.tab {
            Tab::Summary if detail.can(Action::ApproveWorkflows) => Some(self.workflows_button(cx)),
            Tab::Summary => Some(self.checks_button(detail, cx)),
            Tab::Timeline => Some(self.timeline_counts(cx)),
            Tab::Code | Tab::Artifacts => None,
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
        let word = match self.is_armed(Armed::Workflows) {
            _ if is_running => "Approving...",
            true => "Confirm approve?",
            false => "Approve workflows to run",
        };
        let button = parts::button("approve-workflows", Some(Icon::Play), word, Tone::Warning);
        let press = cx.listener(|this, _: &ClickEvent, window, cx| this.press(Armed::Workflows, window, cx));
        parts::live(button, self.running().is_none(), press).into_any_element()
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
        let loaded = || self.items.iter().map(|item| item.comments().count()).sum();
        let comments = activity.map(|activity| activity.comment_count.map_or_else(loaded, |count| count as usize));
        let decision = self.detail.as_ref().and_then(|detail| decision_look(detail.review_decision));
        let approvals = self.outcomes.iter().filter(|outcome| outcome.verdict == Some(Verdict::Approve)).count();
        let is_oldest_first = self.preferences.oldest_first;
        let order = parts::button(
            "timeline-order",
            Some(Icon::ArrowDownUp),
            if is_oldest_first { "Oldest first" } else { "Newest first" },
            Tone::Ghost,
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
            .map(|row| {
                let noted = div().flex().items_center().gap(px(4.));
                match decision {
                    Some((symbol, color, word)) => row.child(noted.child(icon(symbol, 12., color)).child(word)),
                    None if approvals > 0 => {
                        let color = theme().success;
                        let mark = icon(Icon::CircleCheck, 12., color);
                        row.child(noted.text_color(color).child(mark).child(grouped(approvals as u64)))
                    }
                    None => row,
                }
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
            format!("Couldn't load pull request #{}", self.reference.number).into(),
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
            Popup::Commits => div().absolute().top(px(self.popup_top() + 36.)).left(px(INSET)).child(self.commits(cx)),
            Popup::Picker(_) => {
                let (at, list) = self.picker(cx)?;
                div().child(deferred(anchored().position(at).snap_to_window_with_margin(px(8.)).child(list)))
            }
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
        let [(_, attention), (_, running), (_, completed)] = status::grouped(&detail.checks);
        let can_fold = !(attention.is_empty() && running.is_empty() || completed.is_empty());
        let first = attention.into_iter().chain(running);
        let rest = completed.into_iter().filter(|_| self.shows_all_checks || !can_fold);
        let rows = first.chain(rest).enumerate().map(|(index, check)| {
            let (_, _, state) = parts::check_look(check);
            let tip = check.description.as_ref().filter(|text| !text.is_empty()).unwrap_or(&check.name);
            let name = div().id(("check-name", index)).flex_1().min_w_0().truncate().child(ui::shared(&check.name));
            let details = check.url.clone().map(|url| {
                div()
                    .id(("check-details", index))
                    .flex_none()
                    .text_color(theme().primary)
                    .cursor_pointer()
                    .hover(|style| style.underline())
                    .on_click(move |_, _, cx| cx.open_url(&url))
                    .child("Details")
            });
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(parts::check_icon(check))
                .child(ui::tipped(name, ui::shared(tip)))
                .child(parts::muted(state).flex_none())
                .children(details)
        });
        let title = match Overall::of(&detail.checks) {
            Overall::Passing => "All checks have passed",
            Overall::Failing => "Some checks were not successful",
            Overall::Pending => "Some checks haven't completed yet",
            Overall::None => "Checks",
        };
        let more = can_fold.then(|| {
            let word = if self.shows_all_checks { "Show less" } else { "Show all" };
            let button = parts::button("all-checks", None, word, Tone::Ghost);
            let show = cx.listener(|this, _: &ClickEvent, _, cx| {
                this.shows_all_checks = !this.shows_all_checks;
                cx.notify();
            });
            div().flex().mt(px(4.)).child(parts::live(button, true, show))
        });
        parts::popover(CHECKS.min(self.width - 2. * INSET))
            .p(px(16.))
            .child(
                div().mb(px(8.)).text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(title),
            )
            .child(parts::muted(status::describe(&detail.checks)).mb(px(8.)))
            .child(
                div()
                    .id("checks-list")
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .max_h(px(256.))
                    .overflow_y_scroll()
                    .children(rows),
            )
            .children(more)
    }

    /// A check. A click opens what the host knows about it.
    pub(super) fn check(&self, id: impl Into<ElementId>, check: &Check, cx: &mut Context<Self>) -> Stateful<Div> {
        let (_, _, state) = parts::check_look(check);
        let fix = check.is_failed().then(|| {
            let id = SharedString::from(format!("fix-{}", check.name));
            let check = check.clone();
            let button = parts::small_button(id, Some(Icon::Hammer), "Fix", Tone::Ghost, 12.);
            let fix = cx.listener(move |this, _: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.fix(&Finding::Check(&check), cx);
            });
            parts::live(button, true, fix)
        });
        div()
            .id(id)
            .flex()
            .items_center()
            .gap(px(8.))
            .p(px(8.))
            .line_height(px(20.))
            .rounded(px(theme().round(6.)))
            .hover(|style| style.bg(fade(theme().accent, 0.6)))
            .child(parts::check_icon(check))
            .child(div().flex_1().min_w_0().child(ui::shared(&check.name)))
            .child(parts::muted(state).flex_none())
            .children(fix)
            .when_some(check.url.clone(), |row, url| row.cursor_pointer().on_click(move |_, _, cx| cx.open_url(&url)))
    }

    /// The commits whose changes can be looked at alone.
    fn commits(&self, cx: &mut Context<Self>) -> Div {
        let fonts = Fonts::get(cx).clone();
        let chosen = self.code.commit().cloned();
        let line = |id: usize| {
            div()
                .id(("commit", id))
                .flex()
                .items_center()
                .gap(px(8.))
                .h(px(28.))
                .px(px(8.))
                .rounded(px(theme().round(6.)))
                .text_size(px(14.))
                .line_height(px(20.))
                .cursor_pointer()
                .hover(|style| style.bg(theme().accent))
        };
        let row = |id: usize, commit: Option<Arc<str>>, name: SharedString, cx: &mut Context<Self>| {
            let short = commit.as_ref().map(|oid| {
                parts::muted(r3code_core::pull_request::model::short(oid).to_owned())
                    .flex_none()
                    .font_family(fonts.code.clone())
                    .text_size(px(12.))
            });
            line(id)
                .when(commit == chosen, |row| row.bg(fade(theme().foreground, 0.08)))
                .child(ui::cut_off(name).flex_1())
                .children(short)
                .on_click(cx.listener(move |this, _, _, cx| this.open_commit(commit.clone(), cx)))
        };
        let mut rows = vec![row(0, None, "All commits".into(), cx)];
        let commits = self.activity.iter().flat_map(|activity| activity.commits.iter().rev());
        let left = commits.clone().count().saturating_sub(self.code.listed_commits);
        for (index, commit) in commits.take(self.code.listed_commits).enumerate() {
            rows.push(row(index + 1, Some(commit.oid.clone()), ui::shared(&commit.message_headline), cx));
        }
        if left > 0 {
            let more = line(usize::MAX)
                .text_color(theme().muted)
                .child(SharedString::from(format!("Show more ({left} left)")));
            rows.push(more.on_click(cx.listener(|this, _, _, cx| {
                this.code.listed_commits += COMMIT_PAGE;
                cx.notify();
            })));
        }
        let list = div().id("commits").max_h(px(320.)).overflow_y_scroll().children(rows);
        parts::popover(COMMITS.min(self.width - 2. * INSET)).p(px(4.)).child(list)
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
