//! The second tab: everything that happened, one after the other.

use std::sync::Arc;

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    conversation::{self, Conversation, Event, Judged},
    model::{Comment, Commit, short},
};

use super::{
    PullRequestView, Row, Tab, header,
    parts::{self, INSET},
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
const INDENT: f32 = MARKS + 12.;
const MARK: f32 = 28.;
/// Between two events.
const GAP: f32 = 20.;

#[derive(Clone, Debug, PartialEq)]
pub enum TimelineRow {
    Event { event: Event, is_open: bool, is_last: bool },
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

/// "mona, hubot and 2 others".
fn authors(comments: &[Arc<Comment>]) -> String {
    let mut names: Vec<SharedString> = Vec::new();
    for comment in comments {
        let name = parts::login(comment.author.as_ref());
        if !names.contains(&name) {
            names.push(name);
        }
    }
    match &names[..] {
        [] => String::new(),
        [one] => one.to_string(),
        [one, other] => format!("{one} and {other}"),
        [one, other, rest @ ..] => {
            format!("{one}, {other} and {}", parts::counted(rest.len(), "other"))
        }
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
        let last = events.len() - 1;
        let rows = events.into_iter().enumerate().map(|(index, event)| {
            let is_open = self.is_toggled(Tab::Timeline, &event.id()) != opens(&event);
            TimelineRow::Event { event, is_open, is_last: index == last }
        });
        rows.collect()
    }

    pub(super) fn timeline_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.timeline.rows.clone();
        let Some(row) = rows.get(index) else { return div().into_any_element() };
        let whole = (self.width - 2. * INSET).min(WIDEST);
        let width = whole - INDENT;
        let content = match row {
            TimelineRow::Note(text) => parts::muted(text.clone()),
            TimelineRow::Failed(reason) => self.no_activity(reason, cx),
            TimelineRow::Event { event, is_open, is_last } => {
                let (mark, content) = self.event(event, *is_open, width, window, cx);
                let line = div()
                    .absolute()
                    .left(px(MARKS / 2. - 1.))
                    .top_0()
                    .w(px(1.))
                    .map(|line| if *is_last { line.h(px(MARK / 2.)) } else { line.bottom_0() })
                    .when(index == 0, |line| line.top(px(MARK / 2.)))
                    .bg(fade(theme().border, 0.7));
                // The line goes on behind marks, which cover it.
                let mark = div()
                    .absolute()
                    .left_0()
                    .top_0()
                    .w(px(MARKS))
                    .flex()
                    .justify_center()
                    .child(div().rounded(px(theme().circle(MARK))).bg(theme().background).child(mark));
                let content = div().pl(px(INDENT)).pb(px(GAP)).min_h(px(MARK + GAP)).child(content);
                div().relative().child(line).child(mark).child(content)
            }
        };
        let is_last = index + 1 == rows.len();
        div()
            .px(px(INSET))
            .when(index == 0, |row| row.pt(px(INSET)))
            .when(is_last, |row| row.pb(px(40.)))
            .child(div().w(px(whole)).child(content))
            .into_any_element()
    }

    /// The mark of an event, and what it says.
    fn event(
        &mut self,
        event: &Event,
        is_open: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Div) {
        match event {
            Event::Opened { .. } | Event::Merged(_) | Event::Closed(_) => self.turn(event),
            Event::Commit(commit) => (parts::avatar(commit.authors.first(), MARK), self.commit(commit, cx)),
            Event::Review(comment, judged) => self.verdict(comment, *judged, width, window, cx),
            Event::Thread(conversation) => {
                let content = self.talk(conversation, is_open, width, window, cx);
                (mark(Icon::FileCode, theme().muted), content)
            }
            Event::Comments(comments) => {
                let content = self.comments(event, comments, is_open, width, window, cx);
                (mark(Icon::MessageSquare, theme().muted), content)
            }
        }
    }

    /// It was opened, merged or closed.
    fn turn(&self, event: &Event) -> (Div, Div) {
        let (symbol, color) = match event {
            Event::Merged(_) => (Icon::GitMerge, theme().pull_request_merged),
            Event::Closed(_) => (Icon::PullRequestClosed, theme().pull_request_closed),
            _ => (Icon::PullRequest, theme().pull_request_open),
        };
        let by = if let Event::Opened { by: Some(by), .. } = event { Some(parts::login(Some(by))) } else { None };
        let content = heading()
            .child(strong(header::event_name(event)))
            .children(by.map(|by| parts::muted(format!("by {by}")).flex_none()))
            .child(time(event.at()));
        (mark(symbol, color), content)
    }

    /// A commit. A click shows what it changed.
    fn commit(&self, commit: &Commit, cx: &mut Context<Self>) -> Div {
        let fonts = Fonts::get(cx).clone();
        let oid = commit.oid.clone();
        let size = commit.additions.zip(commit.deletions);
        let below = div()
            .flex()
            .gap(px(4.))
            .text_size(px(10.))
            .line_height(px(14.))
            .text_color(theme().muted)
            .child(div().font_family(fonts.code.clone()).child(SharedString::new(short(&commit.oid))))
            .child("·")
            .child(parts::ago(commit.committed_date));
        let row = div()
            .id(SharedString::from(format!("commit-{}", commit.oid)))
            .flex()
            .items_center()
            .gap(px(8.))
            .mx(px(-8.))
            .px(px(8.))
            .rounded(px(theme().round(6.)))
            .cursor_pointer()
            .hover(|style| style.bg(fade(theme().accent, 0.6)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(ui::cut_off(ui::shared(&commit.message_headline)).font_weight(FontWeight::SEMIBOLD))
                    .child(below),
            )
            .children(size.map(|(additions, deletions)| parts::lines(additions, deletions, 11., &fonts)))
            .on_click(cx.listener(move |this, _, _, cx| this.open_commit(Some(oid.clone()), cx)));
        div().child(row)
    }

    /// A review that approved it or asked for changes.
    fn verdict(
        &mut self,
        comment: &Arc<Comment>,
        judged: Judged,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> (Div, Div) {
        let (_, color, symbol) = judged_look(judged).unwrap_or(("", theme().muted, Icon::MessageSquare));
        // Someone may have changed their mind since.
        let is_current = self
            .outcomes
            .iter()
            .any(|outcome| outcome.actor == comment.author && !outcome.is_outdated && outcome.verdict.is_some());
        let color = if is_current { color } else { theme().muted };
        let sentence = judged.sentence().unwrap_or_default();
        let head = heading()
            .child(strong(parts::login(comment.author.as_ref())))
            .child(div().flex_none().text_color(color).child(sentence))
            .child(time(comment.created_at));
        let text = self.comment_text(comment, width, window, cx);
        let tools = text.is_some().then(|| self.comment_tools(comment, None, cx));
        let content = div()
            .child(head)
            .children(text.map(|text| div().mt(px(6.)).child(text)))
            .children(tools.map(|tools| div().flex().mt(px(6.)).ml(px(-6.)).child(tools)));
        (mark(symbol, color), content)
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
        let is_dismissed = Judged::of(conversation.root.review_state.as_deref()) == Judged::Dismissed;
        let note = match (thread.is_resolved, is_dismissed) {
            (true, _) => Some("Resolved"),
            (_, true) => Some("Review dismissed"),
            _ => None,
        };
        let summary = (!is_open).then(|| {
            let replies = conversation.replies.len() + conversation.missing;
            let replies = match replies {
                0 => String::new(),
                1 => " · 1 reply".into(),
                count => format!(" · {count} replies"),
            };
            parts::muted(format!("· {}{replies}", parts::login(conversation.root.author.as_ref()))).flex_none()
        });
        let place = self.place_of(conversation, cx).unwrap_or_else(|| parts::muted("Overview"));
        let head = heading()
            .id(SharedString::from(format!("talk-{id}")))
            .cursor_pointer()
            .child(place)
            .children(note.map(|note| parts::muted(note).flex_none()))
            .children(summary)
            .child(time(conversation.root.created_at))
            .child(chevron(is_open))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Timeline, &id, cx)));
        let content = div().child(head);
        if !is_open {
            return content.opacity(0.7);
        }
        const PADDING: f32 = 12.;
        let inner = width - 2. * (PADDING + 1.);
        let text = self.comment_text(&conversation.root, inner, window, cx);
        let replies = self.replies(conversation, inner, window, cx);
        let reply = self.reply_tools(conversation, inner, window, cx);
        let first = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(self.byline(&conversation.root))
            .child(self.comment_tools(&conversation.root, Some(conversation), cx))
            .children(self.resolve_button(conversation, cx));
        let card = card()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(PADDING))
            .child(div().flex().flex_col().gap(px(6.)).child(first).children(text))
            .children(replies)
            .children(reply);
        content.child(div().mt(px(6.)).child(card))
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
        let head = heading()
            .id(SharedString::from(format!("comments-{id}")))
            .cursor_pointer()
            .child(strong(parts::counted(comments.len(), "comment")).flex_none())
            .child(ui::cut_off(format!("by {}", authors(comments))).text_color(theme().muted))
            .child(time(event.at()))
            .child(chevron(is_open))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Timeline, &id, cx)));
        let content = div().child(head);
        if !is_open {
            return content.opacity(0.7);
        }
        const PADDING: f32 = 12.;
        let cards = comments.iter().map(|comment| {
            let text = self.comment_text(comment, width - 2. * (PADDING + 1.), window, cx);
            let first = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(self.byline(comment))
                .child(self.comment_tools(comment, None, cx));
            card().flex().flex_col().gap(px(6.)).p(px(PADDING)).child(first).children(text)
        });
        content.child(div().flex().flex_col().gap(px(8.)).mt(px(6.)).children(cards.collect::<Vec<_>>()))
    }
}

fn card() -> Div {
    div().rounded(px(theme().round(8.))).border_1().border_color(fade(theme().border, 0.6))
}

/// A round mark with an icon in it.
fn mark(symbol: Icon, color: gpui::Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(MARK))
        .rounded(px(theme().circle(MARK)))
        .border_1()
        .border_color(fade(theme().border, 0.7))
        .bg(theme().background)
        .child(icon(symbol, 14., color))
}

fn heading() -> Div {
    div().flex().items_center().min_w_0().min_h(px(MARK)).gap(px(6.))
}

fn strong(text: impl Into<SharedString>) -> Div {
    ui::cut_off(text).font_weight(FontWeight::MEDIUM)
}

fn time(at: r3code_core::time::Ts) -> Div {
    parts::muted(parts::ago(at)).flex_none().text_size(px(11.))
}

fn chevron(is_open: bool) -> impl IntoElement {
    icon(if is_open { Icon::ChevronDown } else { Icon::ChevronRight }, 14., theme().muted).flex_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn by(logins: &[&str]) -> String {
        let comments: Vec<Arc<Comment>> = logins
            .iter()
            .map(|login| {
                let json = format!(
                    r#"{{"id":"1","author":{{"login":"{login}"}},"body":"","createdAt":"2026-01-01T00:00:00Z"}}"#
                );
                Arc::new(serde_json::from_str(&json).expect("a comment"))
            })
            .collect();
        authors(&comments)
    }

    #[test]
    fn groups_of_comments_name_who_wrote_them() {
        assert_eq!(by(&["mona"]), "mona");
        assert_eq!(by(&["mona", "ana", "mona"]), "mona and ana");
        assert_eq!(by(&["mona", "ana", "leo"]), "mona, ana and 1 other");
    }
}
