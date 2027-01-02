//! The first tab: who and what it is about, the checks, and what people said.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    conversation::{self, Conversation, Item, Judged, visible_body},
    model::{Check, Comment, Detail},
};

use super::{
    Popup, PullRequestView, Row, Tab,
    fields::Field,
    parts::{self, INSET, Tone},
    picker::Choosing,
    talk::with_pencil,
};
use crate::{
    assets::{Icon, icon},
    theme::{fade, theme},
    ui::{self, grouped},
};

/// More of them only show when asked for.
const SHOWN: usize = 10;
/// Of what a row with the reviewers or the labels is called.
const NAME: f32 = 96.;
/// Inside of a comment's frame.
const PADDING: f32 = 12.;
/// Between a conversation's first comment and the replies below it, with the line there.
const INDENT: f32 = 16. + 2. + 12.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    Description,
    Checks,
    Comments,
}

impl Section {
    fn id(self) -> Arc<str> {
        match self {
            Self::Description => "description",
            Self::Checks => "checks",
            Self::Comments => "comments",
        }
        .into()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum SummaryRow {
    /// Who reviews it, and its labels.
    People,
    Title {
        section: Section,
        is_open: bool,
    },
    Description,
    Check {
        index: usize,
        check: Check,
    },
    /// Says why there is nothing.
    Note(SharedString),
    Failed(SharedString),
    /// The host has more comments than these.
    Truncated(usize),
    Said {
        item: Item,
        is_open: bool,
    },
    More {
        older: usize,
        /// How many there are that do not show.
        hidden: usize,
    },
    Fewer,
}

impl Row for SummaryRow {
    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Title { section, .. }, Self::Title { section: other, .. }) => section == other,
            (Self::Check { index, .. }, Self::Check { index: other, .. }) => index == other,
            (Self::Said { item, .. }, Self::Said { item: other, .. }) => item.id() == other.id(),
            _ => std::mem::discriminant(self) == std::mem::discriminant(other),
        }
    }
}

/// Whether it only takes a line until the user wants to read it.
fn is_settled(item: &Item) -> bool {
    let is_dismissed = |comment: &Comment| Judged::of(comment.review_state.as_deref()) == Judged::Dismissed;
    match item {
        Item::Comment(comment) => is_dismissed(comment),
        Item::Thread(conversation) => conversation.thread.is_resolved || is_dismissed(&conversation.root),
    }
}

fn count_of<'a>(items: impl IntoIterator<Item = &'a Item>) -> usize {
    items.into_iter().map(|item| item.comments().count()).sum()
}

impl PullRequestView {
    /// Whether a section is open. Checks are closed at first, because the header sums them up.
    fn is_section_open(&self, section: Section) -> bool {
        self.is_toggled(Tab::Summary, &section.id()) == (section == Section::Checks)
    }

    pub(super) fn summary_rows(&self) -> Vec<SummaryRow> {
        let Some(detail) = &self.detail else { return Vec::new() };
        let title = |section| SummaryRow::Title { section, is_open: self.is_section_open(section) };
        let mut rows = vec![SummaryRow::People, title(Section::Description)];
        if self.is_section_open(Section::Description) {
            rows.push(SummaryRow::Description);
        }
        rows.push(title(Section::Checks));
        if self.is_section_open(Section::Checks) {
            if detail.checks.is_empty() {
                rows.push(SummaryRow::Note("No checks reported.".into()));
            }
            let checks = detail.checks.iter().cloned().enumerate();
            rows.extend(checks.map(|(index, check)| SummaryRow::Check { index, check }));
        }
        rows.push(title(Section::Comments));
        if self.is_section_open(Section::Comments) {
            self.add_comments(&mut rows);
        }
        rows
    }

    fn add_comments(&self, rows: &mut Vec<SummaryRow>) {
        let Some(activity) = &self.activity else {
            rows.push(match &self.activity_error {
                Some(reason) => SummaryRow::Failed(reason.clone()),
                None => SummaryRow::Note("Loading comments...".into()),
            });
            return;
        };
        if activity.comments_truncated {
            rows.push(SummaryRow::Truncated(count_of(&self.items)));
        }
        let shown = conversation::filtered(&self.items, self.preferences.filter);
        if shown.is_empty() {
            rows.push(SummaryRow::Note(match count_of(&self.items) {
                0 => "No comments yet.".into(),
                1 => "The only comment is hidden by the filter.".into(),
                count => format!("All {} comments are hidden by the filter.", grouped(count as u64)).into(),
            }));
            return;
        }
        // The newest ones always show, whichever comes first.
        let most = SHOWN + self.more_items;
        let older = shown.len().saturating_sub(most);
        let mut said: Vec<SummaryRow> = shown[older..]
            .iter()
            .map(|item| {
                let is_open = self.is_toggled(Tab::Summary, item.id()) == is_settled(item);
                SummaryRow::Said { item: item.clone(), is_open }
            })
            .collect();
        let more = (older > 0).then_some(SummaryRow::More { older, hidden: older });
        let fewer = (older == 0 && shown.len() > SHOWN && self.more_items > 0).then_some(SummaryRow::Fewer);
        if self.preferences.oldest_first {
            rows.extend(more.into_iter().chain(fewer));
            rows.append(&mut said);
        } else {
            said.reverse();
            rows.append(&mut said);
            rows.extend(more.into_iter().chain(fewer));
        }
    }

    pub(super) fn summary_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.summary.rows.clone();
        let (Some(row), Some(detail)) = (rows.get(index), self.detail.clone()) else { return div().into_any_element() };
        let width = self.width - 2. * INSET;
        let content = match row {
            SummaryRow::People => self.people(&detail, cx).pt(px(10.)).pb(px(4.)),
            SummaryRow::Title { section, is_open } => self.section(*section, *is_open, cx),
            SummaryRow::Description => self.description(&detail, width, window, cx).pb(px(INSET)),
            SummaryRow::Check { index: check_index, check } => {
                let is_last = !matches!(rows.get(index + 1), Some(SummaryRow::Check { .. }));
                let row = self.check(("check", *check_index), check, cx);
                div().when(is_last, |line| line.pb(px(INSET))).child(div().mx(px(-8.)).child(row))
            }
            SummaryRow::Note(text) => parts::muted(text.clone()).pb(px(INSET)),
            SummaryRow::Failed(reason) => self.no_activity(reason, cx).pb(px(INSET)),
            SummaryRow::Truncated(count) => {
                let loaded = if *count == 1 { "1 comment is".into() } else { format!("{count} comments are") };
                let text = format!(
                    "This conversation is only partially loaded. {loaded} loaded; open it on the host to read the rest."
                );
                div().pb(px(12.)).child(parts::alert(false, None, text.into(), Vec::new()))
            }
            SummaryRow::Said { item, is_open } => {
                let content = match item {
                    _ if is_settled(item) => self.settled(item, *is_open, width, window, cx),
                    Item::Comment(comment) => self.card(comment, None, false, width, window, cx),
                    Item::Thread(conversation) => self.conversation(conversation, width, window, cx),
                };
                div().pb(px(12.)).child(content)
            }
            SummaryRow::More { older, hidden } => {
                let count = (*older).min(SHOWN);
                let word = format!("Show {} ({hidden} hidden)", parts::counted(count, "older conversation"));
                let more = |this: &mut Self| this.more_items += SHOWN;
                self.wide_button("more-comments", word, Tone::Outline, more, cx)
            }
            SummaryRow::Fewer => {
                let word = format!("Show only {SHOWN} recent conversations");
                self.wide_button("fewer-comments", word, Tone::Ghost, |this| this.more_items = 0, cx)
            }
        };
        let is_last = index + 1 == rows.len();
        // The round button must not lie over what is last.
        div().px(px(INSET)).when(is_last, |row| row.pb(px(64.))).child(content).into_any_element()
    }

    fn wide_button(
        &self,
        id: &'static str,
        word: String,
        tone: Tone,
        act: fn(&mut Self),
        cx: &mut Context<Self>,
    ) -> Div {
        let button = parts::button(id, None, word, tone).w_full();
        let press = cx.listener(move |this, _: &ClickEvent, _, cx| {
            act(this);
            this.rebuild(cx);
        });
        div().pb(px(12.)).child(parts::live(button, true, press))
    }

    pub(super) fn no_activity(&self, reason: &SharedString, cx: &mut Context<Self>) -> Div {
        let retry = parts::live(
            parts::button("retry-activity", None, "Try again", Tone::Outline),
            true,
            cx.listener(|this, _, _, cx| {
                this.activity_error = None;
                this.load_activity();
                this.rebuild(cx);
            }),
        );
        let title = Some("Couldn't load the conversation".into());
        div().child(parts::alert(true, title, reason.clone(), vec![retry.into_any_element()]))
    }

    /// Who reviews it, and its labels.
    fn people(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let row = |symbol, name: &'static str, content: Div| {
            let name = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .w(px(NAME))
                .h(px(24.))
                .text_color(theme().muted)
                .child(icon(symbol, 14., theme().muted))
                .child(name);
            let content = content.flex().flex_1().min_w_0().flex_wrap().items_center().min_h(px(24.));
            div().flex().items_start().min_h(px(24.)).gap(px(8.)).child(name).child(content)
        };
        let reviewers = conversation::reviewers(detail, &self.outcomes);
        let decision = self.decision(detail);
        let who = if reviewers.is_empty() && decision.is_none() {
            let is_waiting = self.activity.is_none() && self.activity_error.is_none();
            div().child(parts::muted(if is_waiting { "…" } else { "None" }))
        } else {
            let pictures = (!reviewers.is_empty()).then(|| self.reviewer_pictures(&reviewers, cx));
            div().children(pictures).children(decision)
        };
        let can_ask = detail.viewer_permissions.request_reviewers;
        let ask = detail.lists_reviewers().then(|| self.picker_button(Choosing::Reviewers, can_ask, cx));
        let reviewers = row(Icon::Users, "Reviewers", who.gap(px(6.)).children(ask));
        let labels = (!detail.labels.is_empty() || detail.capabilities.labels).then(|| {
            let chips = detail.labels.iter().enumerate().map(|(index, label)| parts::label(("label", index), label));
            let none = detail.labels.is_empty().then(|| parts::muted("None"));
            let can_change = detail.can_change_labels();
            let change = detail.capabilities.labels.then(|| self.picker_button(Choosing::Labels, can_change, cx));
            row(Icon::Tag, "Labels", div().gap(px(4.)).children(chips).children(none).children(change))
        });
        div().flex().flex_col().gap(px(8.)).child(reviewers).children(labels)
    }

    /// The name of a section, which opens and closes it, and what can be done with all of it.
    fn section(&self, section: Section, is_open: bool, cx: &mut Context<Self>) -> Div {
        let count = self
            .activity
            .as_ref()
            .map(|activity| activity.comment_count.unwrap_or_else(|| count_of(&self.items) as u64));
        let name = match (section, count) {
            (Section::Description, _) => "Description".into(),
            (Section::Checks, _) => "Checks".into(),
            (Section::Comments, None) if self.activity_error.is_some() => "Comments".into(),
            (Section::Comments, None) => "Comments (…)".into(),
            (Section::Comments, Some(count)) => SharedString::from(format!("Comments ({})", grouped(count))),
        };
        let id = section.id();
        let chevron = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let title = div()
            .id(SharedString::from(id.clone()))
            .flex()
            .flex_1()
            .items_center()
            .gap(px(4.))
            .py(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme().muted)
            .cursor_pointer()
            .hover(|style| style.text_color(theme().foreground))
            .child(name)
            .child(icon(chevron, 14., fade(theme().muted, 0.6)))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Summary, &id, cx)));
        let tools = (section == Section::Comments && !self.items.is_empty()).then(|| self.comment_order(cx));
        div().flex().items_center().child(title).children(tools)
    }

    fn comment_order(&self, cx: &mut Context<Self>) -> Div {
        let shown = conversation::filtered(&self.items, self.preferences.filter);
        let word = match count_of(&self.items) - count_of(&shown) {
            0 => "Filter".into(),
            hidden => SharedString::from(format!("{} hidden", grouped(hidden as u64))),
        };
        let filter = parts::opener(
            parts::small_button("filter-comments", Some(Icon::ListFilter), word, Tone::Quiet, 12.),
            cx.listener(|this, at, _, cx| this.open_filter(*at, cx)),
        );
        let is_oldest_first = self.preferences.oldest_first;
        let word = if is_oldest_first { "Oldest first" } else { "Newest first" };
        let order = parts::live(
            parts::small_button("comment-order", Some(Icon::ArrowDownUp), word, Tone::Quiet, 12.),
            true,
            cx.listener(move |this, _, _, cx| {
                this.prefer(|preferences| preferences.oldest_first = !is_oldest_first, cx);
            }),
        );
        div().flex().gap(px(4.)).child(filter).child(order)
    }

    fn description(&mut self, detail: &Arc<Detail>, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let field = Field::Description;
        if let Some(field) = self.field_with_buttons(&field, "Describe the changes", "Save", width, window, cx) {
            return div().child(field);
        }
        const PENCIL: f32 = 24. + 4.;
        let text = match self.text(&detail.body, width - PENCIL, window, cx) {
            Some(canvas) => div().child(self.readable(&detail.body, canvas, cx)),
            None => parts::muted("No description provided.").text_size(px(14.)).line_height(px(22.)).italic(),
        };
        let text = text.flex_1().min_w_0();
        if !detail.can_edit() {
            return div().child(text);
        }
        let pencil = self.pencil("edit-description", "Edit description", Field::Description, detail.body.clone(), cx);
        with_pencil("description-text", text, pencil)
    }

    /// What lies around a comment or a conversation.
    fn frame(&self) -> Div {
        div().rounded(px(theme().round(8.))).border_1().border_color(fade(theme().border, 0.6)).overflow_hidden()
    }

    /// A comment: who wrote it and what can be done with it, and below that what it says.
    fn card(
        &mut self,
        comment: &Comment,
        conversation: Option<&Arc<Conversation>>,
        is_reply: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = self.comment_text(comment, true, width - 2. * (PADDING + 1.), window, cx);
        let place = match conversation {
            Some(conversation) => self.place_of(conversation, cx),
            None => comment.path.as_ref().filter(|_| !is_reply).map(|path| parts::muted(ui::shared(path)).truncate()),
        };
        let fix = if is_reply { None } else { self.fix_button(comment, conversation, cx) };
        let chat = if is_reply { None } else { self.chat_button(comment, conversation, false, cx) };
        let tools = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(4.))
            .children(fix)
            .children(conversation.and_then(|conversation| self.resolve_button(conversation, cx)))
            .children(chat)
            .children(self.reaction_bar(Some(&comment.id), cx));
        let head = div()
            .px(px(PADDING))
            .py(px(10.))
            .bg(theme().well)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.))
                    .child(self.byline(comment, cx).flex_1())
                    .child(tools),
            )
            .children(place.map(|place| div().mt(px(8.)).child(place)));
        let body = text.map(|text| div().p(px(PADDING)).child(text));
        self.frame().child(head).children(body)
    }

    /// Who wrote it, when, and what they decided.
    fn byline(&self, comment: &Comment, cx: &mut Context<Self>) -> Div {
        div()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .child(self.person(format!("author-{}", comment.id), comment.author.as_ref(), cx))
            .child(self.time(comment, 12., cx))
            .children(self.judged_badge(comment))
    }

    fn conversation(
        &mut self,
        conversation: &Arc<Conversation>,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let card = self.card(&conversation.root, Some(conversation), false, width, window, cx);
        div().child(card).children(self.replies(conversation, width, window, cx).map(|replies| replies.mt(px(8.))))
    }

    /// The replies below a comment, each in its own frame.
    fn replies(
        &mut self,
        conversation: &Conversation,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let replies = conversation.replies.iter();
        let mut cards: Vec<Div> =
            replies.map(|reply| self.card(reply, None, true, width - INDENT, window, cx)).collect();
        cards.extend(self.more_replies(conversation));
        let list = div().flex().flex_col().gap(px(8.)).ml(px(16.)).pl(px(12.)).border_l_2();
        (!cards.is_empty()).then(|| list.border_color(fade(theme().border, 0.6)).children(cards))
    }

    /// One that is settled only takes a line, and the beginning of what it was about.
    fn settled(&mut self, item: &Item, is_open: bool, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let Some(first) = item.comments().next() else { return div() };
        let conversation = if let Item::Thread(conversation) = item { Some(conversation) } else { None };
        let replies = conversation.map_or(0, |talk| talk.replies.len() + talk.missing);
        let replies = (replies > 0).then(|| {
            let word = if replies == 1 { "1 reply".into() } else { format!("{replies} replies") };
            parts::muted(word).flex_none()
        });
        let by = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .child(self.person(format!("author-{}", first.id), first.author.as_ref(), cx))
            .child(self.time(first, 12., cx))
            .children(replies);
        let is_resolved = conversation.is_some_and(|talk| talk.thread.is_resolved);
        let id = item.id().clone();
        let status = div()
            .id(SharedString::from(format!("fold-{id}")))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(theme().round(6.)))
            .text_color(theme().muted)
            .cursor_pointer()
            .hover(|style| style.bg(theme().accent).text_color(theme().foreground))
            .child(if is_resolved { "Resolved" } else { "Review dismissed" })
            .child(icon(if is_open { Icon::ChevronUp } else { Icon::ChevronDown }, 14., theme().muted))
            .on_click({
                let id = id.clone();
                cx.listener(move |this, _, _, cx| this.toggle(Tab::Summary, &id, cx))
            });
        let tools = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_end()
            .gap(px(4.))
            .children(conversation.and_then(|talk| self.resolve_button(talk, cx)))
            .child(status)
            .children(self.chat_button(first, conversation, false, cx))
            .children(self.reaction_bar(Some(&first.id), cx));
        let place = conversation.and_then(|talk| self.place_of(talk, cx)).map(|place| div().mt(px(8.)).child(place));
        let head = div().flex().flex_wrap().items_center().gap(px(8.)).child(by).child(tools);
        let card = self.frame().p(px(PADDING)).child(head).children(place);
        if is_open {
            let inner = width - 2. * (PADDING + 1.);
            let text = self.comment_text(first, true, inner, window, cx).map(|text| div().mt(px(12.)).child(text));
            let replies = conversation.and_then(|talk| self.replies(talk, inner, window, cx));
            return card.children(text).children(replies.map(|replies| replies.mt(px(12.))));
        }
        let start = visible_body(&first.body).and_then(|body| body.lines().find(|line| !line.trim().is_empty()));
        let start = start.map(|start| {
            div()
                .id(SharedString::from(format!("start-{id}")))
                .mt(px(8.))
                .text_color(theme().muted)
                .cursor_pointer()
                .hover(|style| style.text_color(theme().foreground))
                .child(ui::cut_off(start.trim().to_owned()))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Summary, &id, cx)))
        });
        card.children(start)
    }

    pub(super) fn open_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = Some(Popup::Composer);
        self.focus_composer(window, cx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_the_same_while_they_are_about_the_same() {
        let title = |section, is_open| SummaryRow::Title { section, is_open };
        assert!(title(Section::Checks, true).is_same(&title(Section::Checks, false)));
        assert!(!title(Section::Checks, true).is_same(&title(Section::Comments, true)));
        assert!(SummaryRow::Note("a".into()).is_same(&SummaryRow::Note("b".into())));
        assert!(!SummaryRow::Fewer.is_same(&SummaryRow::People));
    }

    #[test]
    fn dismissed_reviews_are_settled() {
        let item = |state: &str| {
            let json = format!(r#"{{"id":"1","body":"","createdAt":"2026-01-01T00:00:00Z","reviewState":"{state}"}}"#);
            Item::Comment(Arc::new(serde_json::from_str(&json).expect("a comment")))
        };
        assert!(is_settled(&item("DISMISSED")) && !is_settled(&item("APPROVED")));
    }
}
