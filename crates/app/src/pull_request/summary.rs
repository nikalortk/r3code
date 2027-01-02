//! The first tab: who and what it is about, the checks, and what people said.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    conversation::{self, Conversation, Item, Outcome},
    model::{Check, Comment, Detail, Verdict},
};

use super::{
    Popup, PullRequestView, Row, Tab,
    fields::Field,
    parts::{self, INSET, Tone},
};
use crate::{
    assets::{Icon, icon},
    canvas::CanvasElement,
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
        count: Option<usize>,
    },
    Description,
    Check {
        index: usize,
        check: Check,
    },
    /// Says why there is nothing.
    Note(SharedString),
    Failed(SharedString),
    /// There are more comments than the host sent.
    Truncated,
    Said {
        item: Item,
        is_open: bool,
    },
    More {
        older: usize,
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

/// What someone's review came to.
fn outcome_look(outcome: &Outcome) -> (Icon, gpui::Hsla) {
    match outcome.verdict {
        Some(Verdict::Approve) if outcome.is_outdated => (Icon::CircleCheck, theme().muted),
        Some(Verdict::Approve) => (Icon::CircleCheck, theme().success),
        Some(Verdict::RequestChanges) => (Icon::CircleX, theme().warning),
        Some(_) => (Icon::MessageSquare, theme().muted),
        None => (Icon::CircleDot, theme().warning),
    }
}

impl PullRequestView {
    /// Whether a section is open. Checks are closed at first, because the header sums them up.
    fn is_section_open(&self, section: Section) -> bool {
        self.is_toggled(Tab::Summary, &section.id()) == (section == Section::Checks)
    }

    pub(super) fn summary_rows(&self) -> Vec<SummaryRow> {
        let Some(detail) = &self.detail else { return Vec::new() };
        let title = |section, count| SummaryRow::Title { section, is_open: self.is_section_open(section), count };
        let mut rows = vec![SummaryRow::People, title(Section::Description, None)];
        if self.is_section_open(Section::Description) {
            rows.push(SummaryRow::Description);
        }
        rows.push(title(Section::Checks, None));
        if self.is_section_open(Section::Checks) {
            if detail.checks.is_empty() {
                rows.push(SummaryRow::Note("No checks reported.".into()));
            }
            let checks = detail.checks.iter().cloned().enumerate();
            rows.extend(checks.map(|(index, check)| SummaryRow::Check { index, check }));
        }
        rows.push(title(Section::Comments, self.activity.as_ref().map(|_| self.items.len())));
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
            rows.push(SummaryRow::Truncated);
        }
        let shown = conversation::filtered(&self.items, self.preferences.filter);
        if shown.is_empty() {
            rows.push(SummaryRow::Note(match self.items.len() {
                0 => "No comments yet.".into(),
                count => format!("All {} are hidden by the filter.", parts::counted(count, "comment")).into(),
            }));
            return;
        }
        let hidden = self.items.len() - shown.len();
        // The newest ones always show, whichever comes first.
        let most = SHOWN + self.more_items;
        let older = shown.len().saturating_sub(most);
        let mut said: Vec<SummaryRow> = shown[older..]
            .iter()
            .map(|item| {
                let is_settled = matches!(item, Item::Thread(conversation) if conversation.thread.is_resolved);
                let is_open = self.is_toggled(Tab::Summary, item.id()) == is_settled;
                SummaryRow::Said { item: item.clone(), is_open }
            })
            .collect();
        let more = (older > 0).then_some(SummaryRow::More { older, hidden });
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
            SummaryRow::People => self.people(&detail).pt(px(10.)).pb(px(4.)).into_any_element(),
            SummaryRow::Title { section, is_open, count } => {
                self.section(*section, *is_open, *count, cx).into_any_element()
            }
            SummaryRow::Description => self.description(&detail, width, window, cx).pb(px(INSET)).into_any_element(),
            SummaryRow::Check { index, check } => {
                let is_last = matches!(rows.get(index_after(index, &rows)), Some(SummaryRow::Check { .. }));
                let row = self.check(("check", *index), check, cx);
                div().mx(px(-8.)).when(!is_last, |line| line.pb(px(8.))).child(row).into_any_element()
            }
            SummaryRow::Note(text) => parts::muted(text.clone()).pb(px(INSET)).into_any_element(),
            SummaryRow::Failed(reason) => self.no_activity(reason, cx).pb(px(INSET)).into_any_element(),
            SummaryRow::Truncated => {
                let text = format!("Only some of the comments are here. The rest is on {}.", detail.host_name());
                div().pb(px(8.)).child(parts::alert(false, None, text.into(), Vec::new())).into_any_element()
            }
            SummaryRow::Said { item, is_open } => {
                let content = match item {
                    Item::Comment(comment) => self.remark(comment, width, window, cx),
                    Item::Thread(conversation) if *is_open => self.conversation(conversation, width, window, cx),
                    Item::Thread(conversation) => self.closed_conversation(conversation, cx),
                };
                content.pb(px(12.)).into_any_element()
            }
            SummaryRow::More { older, hidden } => {
                let hidden = if *hidden > 0 { format!(" ({hidden} hidden)") } else { String::new() };
                let word = format!("Show {}{hidden}", parts::counted((*older).min(SHOWN), "older conversation"));
                self.wide_button("more-comments", word, |this| this.more_items += SHOWN, cx)
            }
            SummaryRow::Fewer => self.wide_button(
                "fewer-comments",
                format!("Show only {SHOWN} recent conversations"),
                |this| {
                    this.more_items = 0;
                },
                cx,
            ),
        };
        let is_last = index + 1 == rows.len();
        // The round button must not lie over what is last.
        div().px(px(INSET)).when(is_last, |row| row.pb(px(48.))).child(content).into_any_element()
    }

    fn wide_button(&self, id: &'static str, word: String, act: fn(&mut Self), cx: &mut Context<Self>) -> AnyElement {
        let button = parts::button(id, None, word, Tone::Outline).w_full();
        let press = cx.listener(move |this, _: &ClickEvent, _, cx| {
            act(this);
            this.rebuild(cx);
        });
        div().pb(px(12.)).child(parts::live(button, true, press)).into_any_element()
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

    fn people(&self, detail: &Detail) -> Div {
        let row = |symbol, name: &'static str, content: Div| {
            let name = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .w(px(NAME))
                .text_color(theme().muted)
                .child(icon(symbol, 14., theme().muted))
                .child(name);
            div().flex().items_center().min_h(px(24.)).gap(px(8.)).child(name).child(content.flex_1().min_w_0())
        };
        let reviewers = conversation::reviewers(detail, &self.outcomes);
        let who = if reviewers.is_empty() {
            parts::muted("None")
        } else {
            let people = reviewers.iter().map(|outcome| {
                let (symbol, color) = outcome_look(outcome);
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .gap(px(5.))
                    .child(parts::person(outcome.actor.as_ref()))
                    .child(icon(symbol, 12., color).flex_none())
            });
            div().flex().flex_wrap().gap_x(px(12.)).gap_y(px(4.)).children(people)
        };
        let labels = if detail.labels.is_empty() {
            parts::muted("None")
        } else {
            div().flex().flex_wrap().gap(px(4.)).children(detail.labels.iter().map(parts::label))
        };
        div().flex().flex_col().gap(px(8.)).child(row(Icon::Users, "Reviewers", who)).child(row(
            Icon::Tag,
            "Labels",
            labels,
        ))
    }

    /// The name of a section, which opens and closes it, and what can be done with all of it.
    fn section(&self, section: Section, is_open: bool, count: Option<usize>, cx: &mut Context<Self>) -> Div {
        let name = match (section, count) {
            (Section::Description, _) => "Description".into(),
            (Section::Checks, _) => "Checks".into(),
            (Section::Comments, None) => "Comments".into(),
            (Section::Comments, Some(count)) => SharedString::from(format!("Comments ({})", grouped(count as u64))),
        };
        let id = section.id();
        let chevron = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let title = div()
            .id(SharedString::from(id.clone()))
            .flex()
            .flex_1()
            .items_center()
            .gap(px(6.))
            .py(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme().muted)
            .cursor_pointer()
            .hover(|style| style.text_color(theme().foreground))
            .child(icon(chevron, 14., theme().muted))
            .child(name)
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Summary, &id, cx)));
        let tools = match section {
            Section::Description => self.edit_description(cx),
            Section::Comments if count.is_some_and(|count| count > 0) => Some(self.comment_order(cx)),
            Section::Checks | Section::Comments => None,
        };
        div().flex().items_center().child(title).children(tools)
    }

    fn edit_description(&self, cx: &mut Context<Self>) -> Option<Div> {
        let detail = self.detail.clone().filter(|detail| detail.can_edit() && !self.has_field(&Field::Description))?;
        let edit = ui::icon_button("edit-description", Icon::Pencil, 24., 12., theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| {
                this.toggled.remove(&(Tab::Summary, Section::Description.id()));
                this.open_field(Field::Description, &detail.body, window, cx);
            }));
        Some(div().child(edit))
    }

    fn comment_order(&self, cx: &mut Context<Self>) -> Div {
        let filter = parts::live(
            parts::button("filter-comments", Some(Icon::ListFilter), "Filter", Tone::Quiet),
            true,
            cx.listener(|this, event: &ClickEvent, _, cx| this.open_filter(event.position(), cx)),
        );
        let is_oldest_first = self.preferences.oldest_first;
        let word = if is_oldest_first { "Oldest first" } else { "Newest first" };
        let order = parts::live(
            parts::button("comment-order", Some(Icon::ArrowDownUp), word, Tone::Quiet),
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
        let text = match self.text(&detail.body, width, window, cx) {
            Some(canvas) => div().child(CanvasElement::new(canvas)),
            None => parts::muted("No description provided.").italic(),
        };
        let reactions = self.reaction_bar(None, cx).map(|bar| bar.mt(px(12.)));
        div().child(text).children(reactions)
    }

    /// What lies around a comment or a conversation.
    fn frame(&self) -> Div {
        div().rounded(px(theme().round(8.))).border_1().border_color(fade(theme().border, 0.6)).overflow_hidden()
    }

    fn remark(&mut self, comment: &Arc<Comment>, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let text = self.comment_text(comment, width - 2. * (PADDING + 1.), window, cx);
        let head = self.card_head(comment, None, cx);
        let body = text.map(|text| div().p(px(PADDING)).child(text));
        div().child(self.frame().child(head).children(body))
    }

    /// Who wrote it, what they decided, and what the user can do.
    fn card_head(&self, comment: &Comment, thread: Option<&Arc<Conversation>>, cx: &mut Context<Self>) -> Div {
        let path = comment.path.as_ref().filter(|_| thread.is_none());
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(PADDING))
            .py(px(8.))
            .bg(theme().well)
            .child(self.byline(comment).children(self.judged_badge(comment)))
            .child(self.comment_tools(comment, thread, cx))
            .children(path.map(|path| div().w_full().min_w_0().child(parts::muted(ui::shared(path)).truncate())))
    }

    fn conversation(
        &mut self,
        conversation: &Arc<Conversation>,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let root = &conversation.root;
        let text = self.comment_text(root, width - 2. * (PADDING + 1.), window, cx);
        let close = conversation.thread.is_resolved.then(|| self.fold_button(conversation, true, cx));
        let place = self.place_of(conversation, cx).unwrap_or_else(|| parts::muted("Overview"));
        let place = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(PADDING))
            .pb(px(6.))
            .bg(theme().well)
            .child(place.flex_1())
            .children(conversation.thread.is_resolved.then(resolved))
            .children(self.resolve_button(conversation, cx))
            .children(close);
        let card = self
            .frame()
            .child(self.card_head(root, Some(conversation), cx))
            .child(place)
            .children(text.map(|text| div().p(px(PADDING)).child(text)));
        let replies = self.replies(conversation, width - INDENT, window, cx);
        let tools = self.reply_tools(conversation, width - INDENT, window, cx);
        let has_more = !replies.is_empty() || tools.is_some();
        let below = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .ml(px(16.))
            .mt(px(8.))
            .pl(px(12.))
            .border_l_2()
            .border_color(fade(theme().border, 0.6))
            .children(replies)
            .children(tools);
        div().child(card).when(has_more, |talk| talk.child(below))
    }

    fn fold_button(&self, conversation: &Arc<Conversation>, is_open: bool, cx: &mut Context<Self>) -> AnyElement {
        let id = conversation.thread.id.clone();
        let (symbol, word) = if is_open { (Icon::ChevronUp, "Hide") } else { (Icon::ChevronDown, "Show") };
        let button = parts::button(SharedString::from(format!("fold-{id}")), Some(symbol), word, Tone::Quiet);
        parts::live(button, true, cx.listener(move |this, _, _, cx| this.toggle(Tab::Summary, &id, cx)))
            .into_any_element()
    }

    /// One that is settled only takes a line, and the beginning of what it was about.
    fn closed_conversation(&self, conversation: &Arc<Conversation>, cx: &mut Context<Self>) -> Div {
        let root = &conversation.root;
        let start = conversation::visible_body(&root.body).and_then(|body| body.lines().find(|line| !line.is_empty()));
        let head = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(self.byline(root).child(resolved()))
            .child(self.fold_button(conversation, false, cx));
        let card = self
            .frame()
            .p(px(PADDING))
            .child(head)
            .children(start.map(|start| ui::cut_off(start.to_owned()).mt(px(6.)).text_color(theme().muted)));
        div().child(card)
    }

    pub(super) fn open_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.popup = Some(Popup::Composer);
        self.focus_composer(window, cx);
    }
}

fn resolved() -> Div {
    let color = theme().success;
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(icon(Icon::CircleCheck, 12., color))
        .child("Resolved")
}

/// Where the row after a check is, if that is one, too.
fn index_after(check: &usize, rows: &[SummaryRow]) -> usize {
    let first = rows.iter().position(|row| matches!(row, SummaryRow::Check { .. })).unwrap_or(rows.len());
    first + check + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rows_are_the_same_while_they_are_about_the_same() {
        let title = |section, is_open| SummaryRow::Title { section, is_open, count: None };
        assert!(title(Section::Checks, true).is_same(&title(Section::Checks, false)));
        assert!(!title(Section::Checks, true).is_same(&title(Section::Comments, true)));
        assert!(SummaryRow::Note("a".into()).is_same(&SummaryRow::Note("b".into())));
        assert!(!SummaryRow::Fewer.is_same(&SummaryRow::People));
    }
}
