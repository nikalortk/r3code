//! The second tab: everything that happened, one after the other.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Svg, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    conversation::{self, Conversation, Event, Judged, is_outdated},
    model::{Actor, Comment, CommentKind, Commit, short},
};

use super::{
    PullRequestView, Row, Tab, header,
    parts::{self, INSET},
    people::different,
    talk::judged_look,
};
use crate::{
    assets::{Icon, icon},
    theme::{Fonts, fade, theme},
    ui,
};

/// Wider lines are hard to read.
const WIDEST: f32 = 768.;
/// Of the column with the marks.
const MARKS: f32 = 32.;
const INDENT: f32 = MARKS + 16.;
const MARK: f32 = 28.;
/// Between two events.
const GAP: f32 = 20.;
/// Where the line that connects the events stands, and how far it stays away from both ends.
const LINE: f32 = 15.;
const LINE_START: f32 = 24.;
/// Inside of a comment, which has no frame here.
const PADDING: f32 = 8.;
/// Between a comment and the replies below it, with the line there.
const REPLY: f32 = 8. + 1. + 12.;

#[derive(Clone, Debug, PartialEq)]
pub enum TimelineRow {
    Event { event: Event, is_open: bool },
    Note(SharedString),
    Failed(SharedString),
}

impl Row for TimelineRow {
    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Event { event, .. }, Self::Event { event: other, .. }) => event.id() == other.id(),
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

/// Whether it shows all of itself before the user says so.
fn opens(event: &Event) -> bool {
    match event {
        Event::Thread(conversation) => {
            !conversation.thread.is_resolved
                && Judged::of(conversation.root.review_state.as_deref()) != Judged::Dismissed
        }
        _ => false,
    }
}

impl PullRequestView {
    pub(super) fn timeline_rows(&self) -> Vec<TimelineRow> {
        let Some(detail) = &self.detail else { return Vec::new() };
        let Some(activity) = &self.activity else {
            return vec![match &self.activity_error {
                Some(reason) => TimelineRow::Failed(reason.clone()),
                None => TimelineRow::Note("Loading activity...".into()),
            }];
        };
        let events = conversation::timeline(detail, activity, !self.preferences.oldest_first);
        if events.is_empty() {
            return vec![TimelineRow::Note("No activity yet.".into())];
        }
        let rows = events.into_iter().map(|event| {
            let is_open = self.is_toggled(Tab::Timeline, &event.id()) != opens(&event);
            TimelineRow::Event { event, is_open }
        });
        rows.collect()
    }

    pub(super) fn timeline_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.timeline.rows.clone();
        let Some(row) = rows.get(index) else { return div().into_any_element() };
        let whole = (self.width - 2. * INSET).min(WIDEST);
        let width = whole - INDENT;
        let is_last = index + 1 == rows.len();
        let content = match row {
            TimelineRow::Note(text) => nothing(text.clone()),
            TimelineRow::Failed(reason) => self.no_activity(reason, cx),
            TimelineRow::Event { event, is_open } => {
                let line = div()
                    .absolute()
                    .left(px(LINE))
                    .w(px(1.))
                    .top(px(if index == 0 { LINE_START - GAP } else { 0. }))
                    .bottom(px(if is_last { GAP } else { 0. }))
                    .bg(fade(theme().border, 0.45));
                let (mark, top, content) = self.event(event, *is_open, width, window, cx);
                // The line goes on behind marks, which cover it.
                let mark = div()
                    .absolute()
                    .left_0()
                    .top(px(top - MARKS / 2.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(MARKS))
                    .bg(theme().background)
                    .child(mark);
                let content = div().w_full().min_w_0().pl(px(INDENT)).pb(px(GAP)).child(content);
                div().relative().child(line).child(mark).child(content)
            }
        };
        div()
            .px(px(INSET))
            .flex()
            .justify_center()
            .when(index == 0, |row| row.pt(px(GAP)))
            .when(is_last, |row| row.pb(px(56.)))
            .child(div().w(px(whole)).child(content))
            .into_any_element()
    }

    /// The mark of an event, where the middle of that is, and what the event says.
    fn event(
        &mut self,
        event: &Event,
        is_open: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, f32, AnyElement) {
        match event {
            Event::Opened { .. } | Event::Merged(_) | Event::Closed(_) => turn(event),
            Event::Commit(commit) => {
                let mark = self.face(commit.authors.first(), Icon::GitCommit, false, cx);
                (mark, 21., self.commit(commit, cx).into_any_element())
            }
            Event::Review(comment, judged) => {
                let mark = self.face(comment.author.as_ref(), Icon::CircleCheck, false, cx);
                (mark, 24., self.verdict(comment, *judged, width, window, cx).into_any_element())
            }
            Event::Thread(conversation) => {
                let mark = self.face(conversation.root.author.as_ref(), Icon::MessageSquare, !is_open, cx);
                (mark, 16., self.talk(conversation, is_open, width, window, cx).into_any_element())
            }
            Event::Comments(comments) => {
                let author = comments.iter().find_map(|comment| comment.author.as_ref());
                let mark = self.face(author, Icon::MessageSquare, !is_open, cx);
                (mark, 24., self.comments(event, comments, is_open, width, window, cx).into_any_element())
            }
        }
    }

    /// Who did it, as the mark of an event.
    fn face(&self, actor: Option<&Actor>, other: Icon, is_quiet: bool, cx: &mut Context<Self>) -> Div {
        match actor {
            Some(actor) => self.avatar(Some(actor), MARK, is_quiet, cx),
            None => mark(other),
        }
    }

    /// A commit. A click shows what it changed.
    fn commit(&self, commit: &Commit, cx: &mut Context<Self>) -> Stateful<Div> {
        let fonts = Fonts::get(cx).clone();
        let oid = commit.oid.clone();
        let group = SharedString::from(format!("commit-{oid}"));
        let size = commit.additions.zip(commit.deletions);
        let name = match &*commit.message_headline {
            "" => "Untitled commit".into(),
            headline => SharedString::new(headline),
        };
        let name = ui::cut_off(name)
            .font_weight(FontWeight::SEMIBOLD)
            .group_hover(group.clone(), |style| style.text_color(theme().primary));
        let below = div()
            .flex()
            .gap(px(8.))
            .mt(px(4.))
            .text_size(px(10.))
            .line_height(px(14.))
            .text_color(theme().muted)
            .child(div().font_family(fonts.code.clone()).child(SharedString::new(short(&commit.oid))))
            .child(parts::ago(commit.committed_date));
        div()
            .id(group.clone())
            .group(group)
            .flex()
            .items_center()
            .gap(px(10.))
            .py(px(6.))
            .cursor_pointer()
            .child(div().flex_1().min_w_0().child(name).child(below))
            .children(size.map(|(additions, deletions)| parts::lines(additions, deletions, 10., &fonts)))
            .on_click(cx.listener(move |this, _, _, cx| this.open_commit(Some(oid.clone()), cx)))
    }

    /// A review that approved it or asked for changes.
    fn verdict(
        &mut self,
        comment: &Arc<Comment>,
        judged: Judged,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (_, color, _) = judged_look(judged).unwrap_or(("", theme().muted, Icon::MessageSquare));
        let is_historical = judged == Judged::Approved && comment.approval_confirmed == Some(false);
        let is_outdated = self.activity.as_ref().is_some_and(|activity| is_outdated(comment, activity));
        let sentence = if is_historical { "previously approved" } else { judged.sentence().unwrap_or_default() };
        let outcome = div()
            .id(SharedString::from(format!("outcome-{}", comment.id)))
            .flex_none()
            .font_weight(FontWeight::MEDIUM)
            .text_color(if is_outdated { fade(theme().muted, 0.7) } else { color })
            .child(sentence);
        let outcome = match judged {
            Judged::Approved if is_outdated => ui::tipped(outcome, "Approved earlier changes"),
            Judged::ChangesRequested if is_outdated => {
                ui::tipped(outcome, "Requested changes before the latest commits")
            }
            _ => outcome,
        };
        let who = div().flex().min_w_0().items_center().gap(px(6.)).child(name(comment.author.as_ref())).child(outcome);
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .py(px(6.))
            .child(div().flex_1().min_w_0().child(who).child(self.when(comment, true, cx).mt(px(2.))))
            .children(self.chat_button(comment, None, true, cx))
            .children(self.reaction_bar(Some(&comment.id), cx))
            .children(self.open_button(comment));
        let text = self.whole_text(comment, width, window, cx);
        div().child(head).children(text.map(|text| div().mt(px(12.)).child(text)))
    }

    /// When it was written, and about which file.
    fn when(&self, comment: &Comment, has_path: bool, cx: &mut Context<Self>) -> Div {
        let path = comment.path.as_ref().filter(|_| has_path).map(|path| {
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(4.))
                .child(icon(Icon::FileCode, 12., theme().muted).flex_none())
                .child(ui::cut_off(ui::shared(path)))
        });
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .text_size(px(11.))
            .line_height(px(16.))
            .text_color(theme().muted)
            .child(self.time(comment, 11., cx))
            .children(path)
    }

    fn open_button(&self, comment: &Comment) -> Option<Stateful<Div>> {
        let url = comment.url.clone()?;
        let id = SharedString::from(format!("open-{}", comment.id));
        let button = ui::icon_button(id, Icon::ExternalLink, 24., 12., theme().muted)
            .mr(px(-4.))
            .cursor_pointer()
            .on_click(move |_, _, cx| cx.open_url(&url));
        Some(ui::tipped(button, "Open activity on host"))
    }

    /// A comment without a frame: who wrote it, what can be done with it, and what it says.
    fn said(
        &mut self,
        comment: &Comment,
        conversation: Option<&Arc<Conversation>>,
        is_reply: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let verb = if comment.kind == CommentKind::Review { "reviewed" } else { "commented" };
        let state = comment.review_state.as_deref().filter(|state| !state.is_empty()).map(|state| {
            div()
                .flex_none()
                .text_size(px(10.))
                .line_height(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme().muted)
                .child(friendly(state))
        });
        let who = div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .child(name(comment.author.as_ref()))
            .child(parts::muted(verb).flex_none())
            .children(state);
        let has_path = conversation.is_none() && !is_reply;
        let group = SharedString::from(format!("said-{}", comment.id));
        let pencil = self.comment_pencil(comment, cx);
        let pencil = pencil.map(|pencil| pencil.invisible().group_hover(group.clone(), |style| style.visible()));
        let chat = if is_reply { None } else { self.chat_button(comment, conversation, true, cx) };
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(who).child(self.when(comment, has_path, cx).mt(px(4.))))
            .children(pencil)
            .children(conversation.and_then(|talk| self.resolve_button(talk, cx)))
            .children(chat)
            .children(self.reaction_bar(Some(&comment.id), cx))
            .children(self.open_button(comment));
        let text = self.whole_text(comment, width - 2. * PADDING, window, cx);
        div()
            .group(group)
            .px(px(PADDING))
            .py(px(8.))
            .child(head)
            .children(text.map(|text| div().mt(px(12.)).pb(px(8.)).child(text)))
    }

    /// A conversation about a line.
    fn talk(
        &mut self,
        conversation: &Arc<Conversation>,
        is_open: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let thread = &conversation.thread;
        let id = thread.id.clone();
        let code = Fonts::get(cx).code.clone();
        let place = match (&thread.path, thread.line) {
            (None, _) => ui::cut_off("Overview"),
            (Some(path), Some(line)) => ui::cut_off(format!("{path}:{line}")).font_family(code),
            (Some(path), None) => ui::cut_off(ui::shared(path)).font_family(code),
        };
        let is_dismissed = Judged::of(conversation.root.review_state.as_deref()) == Judged::Dismissed;
        let note = |text: &'static str| div().flex_none().font_weight(FontWeight::MEDIUM).child(text);
        let resolved = thread.is_resolved.then(|| {
            let color = theme().success;
            let mark = icon(Icon::CircleCheck, 12., color);
            note("Resolved").flex().items_center().gap(px(4.)).text_color(color).flex_row_reverse().child(mark)
        });
        let summary = (!is_open).then(|| {
            let replies = match conversation.replies.len() + conversation.missing {
                0 => String::new(),
                1 => " · 1 reply".into(),
                count => format!(" · {count} replies"),
            };
            div()
                .flex_none()
                .child(SharedString::from(format!("· {}{replies}", parts::login(conversation.root.author.as_ref()))))
        });
        let head = div()
            .id(SharedString::from(format!("talk-{id}")))
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .p(px(8.))
            .text_size(px(11.))
            .line_height(px(16.))
            .text_color(theme().muted)
            .cursor_pointer()
            .hover(|style| style.text_color(theme().foreground))
            .children(thread.path.is_some().then(|| icon(Icon::FileCode, 12., theme().muted).flex_none()))
            .child(place)
            .children(resolved)
            .children(is_dismissed.then(|| note("Review dismissed")))
            .children(thread.is_outdated.then(|| note("Outdated")))
            .children(summary)
            .child(div().flex_1())
            .child(chevron(is_open))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Timeline, &id, cx)));
        let more = self.more_replies(conversation).map(|more| div().px(px(8.)).child(more));
        let content = div().child(head);
        if !is_open {
            return content.children(more);
        }
        let first = self.said(&conversation.root, Some(conversation), false, width, window, cx);
        let replies: Vec<Div> =
            conversation.replies.iter().map(|reply| self.said(reply, None, true, width - REPLY, window, cx)).collect();
        let replies = (!replies.is_empty()).then(|| {
            let list = div().flex().flex_col().gap(px(4.)).ml(px(8.)).pl(px(12.)).border_l_1();
            list.border_color(fade(theme().border, 0.6)).children(replies)
        });
        content.child(first).children(replies).children(more)
    }

    /// Comments that nothing else came between, which only take a line at first.
    fn comments(
        &mut self,
        event: &Event,
        comments: &[Arc<Comment>],
        is_open: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = event.id();
        let authors = different(comments.iter().map(|comment| comment.author.as_ref())).len();
        let below = format!("{} · {}", parts::counted(authors, "author"), parts::ago(event.at()));
        let title = div()
            .flex_1()
            .min_w_0()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(parts::counted(comments.len(), "comment")))
            .child(ui::cut_off(below).text_size(px(10.)).line_height(px(14.)).text_color(theme().muted));
        let head = div()
            .id(SharedString::from(format!("comments-{id}")))
            .flex()
            .items_center()
            .gap(px(12.))
            .py(px(8.))
            .cursor_pointer()
            .text_color(if is_open { theme().foreground } else { theme().muted })
            .when(!is_open, |head| head.opacity(0.55).hover(|style| style.opacity(1.)))
            .child(title)
            .child(chevron(is_open))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Timeline, &id, cx)));
        let content = div().child(head);
        if !is_open {
            return content;
        }
        let cards: Vec<Div> =
            comments.iter().map(|comment| self.said(comment, None, false, width, window, cx)).collect();
        content.child(div().flex().flex_col().gap(px(4.)).mt(px(4.)).children(cards))
    }
}

/// It was opened, merged or closed.
fn turn(event: &Event) -> (Div, f32, AnyElement) {
    let symbol = match event {
        Event::Merged(_) => Icon::GitMerge,
        Event::Closed(_) => Icon::PullRequestClosed,
        _ => Icon::PullRequest,
    };
    let by = if let Event::Opened { by: Some(by), .. } = event { Some(name(Some(by))) } else { None };
    let what = div().flex_none().font_weight(FontWeight::SEMIBOLD).child(header::event_name(event));
    let when = div()
        .mt(px(2.))
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(theme().muted)
        .child(parts::ago(event.at()));
    let content = div()
        .py(px(6.))
        .child(div().flex().items_center().gap(px(6.)).children(by).child(what))
        .child(when)
        .into_any_element();
    (mark(symbol), 23., content)
}

fn nothing(text: SharedString) -> Div {
    div()
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.))
        .py(px(64.))
        .text_color(theme().muted)
        .child(icon(Icon::PullRequest, 20., theme().muted))
        .child(text)
}

fn mark(symbol: Icon) -> Div {
    div().flex().items_center().justify_center().size(px(MARK)).child(icon(symbol, 14., theme().muted))
}

fn name(actor: Option<&Actor>) -> Div {
    ui::cut_off(parts::login(actor)).font_weight(FontWeight::SEMIBOLD).text_color(theme().foreground)
}

/// A host's word for what a review decided, such as "Changes requested".
fn friendly(state: &str) -> SharedString {
    let words = state.to_lowercase().replace(['_', '-'], " ");
    let mut letters = words.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    first.chain(letters).collect::<String>().into()
}

fn chevron(is_open: bool) -> Svg {
    icon(if is_open { Icon::ChevronUp } else { Icon::ChevronDown }, 14., theme().muted).flex_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn states_read_like_words() {
        assert_eq!(friendly("CHANGES_REQUESTED"), "Changes requested");
        assert_eq!(friendly("commented"), "Commented");
        assert_eq!(friendly(""), "");
    }
}
