//! Where the user comments on all of it, or reviews it.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    change::Kind,
    model::{Action, Detail, Verdict},
};

use super::{
    Armed, Popup, PullRequestView,
    fields::Field,
    parts::{self, INSET, Tone},
};
use crate::{
    assets::{Icon, icon},
    theme::theme,
    ui,
};

/// Of the round button that opens it.
pub(super) const BUTTON: f32 = 32.;
const WIDTH: f32 = 440.;
const PADDING: f32 = 12.;

fn verdict_look(verdict: Verdict) -> (Icon, &'static str) {
    match verdict {
        Verdict::Approve => (Icon::Check, "Approve"),
        Verdict::RequestChanges => (Icon::CircleX, "Request changes"),
        Verdict::Comment | Verdict::Unknown => (Icon::MessageSquare, "Comment"),
    }
}

impl PullRequestView {
    /// Whether the composer is for a review. It can only be what the user may do.
    fn is_review(&self, detail: &Detail) -> bool {
        !detail.verdicts().is_empty() && (self.is_reviewing || !detail.can_comment())
    }

    fn composer_field(&self) -> Field {
        let is_review = self.detail.as_ref().is_some_and(|detail| self.is_review(detail));
        if is_review { Field::Review } else { Field::Talk }
    }

    /// Lets the user write. What is there from before stays.
    pub(super) fn focus_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.composer_field();
        self.open_field(field, "", window, cx);
    }

    pub(super) fn composer_button(&self, detail: &Detail, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !detail.can_comment() && detail.verdicts().is_empty() {
            return None;
        }
        let count = self.review.comments.len();
        let button = div()
            .id("composer")
            .absolute()
            .right(px(INSET))
            .bottom(px(12.))
            .flex()
            .items_center()
            .justify_center()
            .size(px(BUTTON))
            .rounded(px(theme().circle(BUTTON)))
            .border_1()
            .border_color(theme().popover_edge)
            .bg(theme().popover)
            .shadow_md()
            .cursor_pointer()
            .occlude()
            .hover(|style| style.bg(theme().accent_on_background))
            .child(icon(Icon::MessageSquare, 16., theme().foreground))
            .when(count > 0, |button| button.child(parts::bubble(count)))
            .on_click(cx.listener(|this, _, window, cx| {
                if this.popup == Some(Popup::Composer) {
                    this.close_popup(window, cx);
                } else {
                    this.open_composer(window, cx);
                }
            }));
        Some(button.into_any_element())
    }

    pub(super) fn composer(&mut self, detail: &Arc<Detail>, window: &mut Window, cx: &mut Context<Self>) -> Div {
        let width = WIDTH.min(self.width - 2. * INSET);
        let inner = width - 2. * (PADDING + 1.);
        let is_review = self.is_review(detail);
        let count = self.review.comments.len();
        let can_choose = detail.can_comment() && !detail.verdicts().is_empty();
        let title = if can_choose {
            let view = cx.entity();
            let review = if count > 0 { format!("Review ({count})").into() } else { "Review".into() };
            parts::segmented(
                "composer-mode",
                &[(false, "Comment".into()), (true, review)],
                is_review,
                move |on, window, cx| {
                    view.update(cx, |view, cx| {
                        view.is_reviewing = on;
                        view.focus_composer(window, cx);
                    });
                },
            )
        } else {
            div().child(if is_review { "Review pull request" } else { "Comment on pull request" })
        };
        let discard = (is_review && count > 0).then(|| {
            ui::icon_button("discard-comments", Icon::Trash, 24., 14., theme().muted).cursor_pointer().on_click(
                cx.listener(|this, _, _, cx| {
                    this.review.comments.clear();
                    this.rebuild(cx);
                }),
            )
        });
        let close = ui::icon_button("close-composer", Icon::X, 24., 14., theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.close_popup(window, cx)));
        let head = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .mb(px(12.))
            .child(div().flex().flex_1().child(title))
            .children(discard)
            .child(close);
        let (placeholder, buttons) = if is_review {
            let placeholder = match self.verdict {
                Verdict::Approve => "Summarize your review (optional)",
                _ if count > 0 => "Summarize your review (optional)",
                _ => "Summarize your review or add line comments",
            };
            (placeholder, self.review_buttons(cx))
        } else {
            ("Leave a comment", self.comment_buttons(detail, cx))
        };
        let field = self.field(&self.composer_field(), placeholder, inner, window, cx);
        let note = (is_review && count > 0).then(|| {
            parts::muted(format!("{} will be sent with it.", parts::counted(count, "line comment"))).mt(px(8.))
        });
        parts::popover(width).p(px(PADDING)).child(head).children(field).children(note).child(buttons.mt(px(8.)))
    }

    fn comment_buttons(&self, detail: &Detail, cx: &mut Context<Self>) -> Div {
        let is_sending = self.is_changing(|kind| matches!(kind, Kind::Comment(_)));
        let can_send = self.can_submit(&Field::Talk, cx);
        // Closing it can come with a last word.
        let can_act = can_send && self.running().is_none();
        let follow = if detail.can(Action::Reopen) {
            let button = parts::button("reopen", Some(Icon::PullRequest), "Reopen with comment", Tone::Outline);
            let act = cx.listener(|this, _: &ClickEvent, window, cx| {
                this.submit(&Field::Talk, window, cx);
                this.run(Action::Reopen, cx);
            });
            Some(parts::live(button, can_act, act))
        } else if detail.can(Action::Close) {
            let word = if self.is_armed(Armed::Close) { "Confirm close?" } else { "Close with comment" };
            let button = parts::button("close", Some(Icon::PullRequestClosed), word, Tone::Danger);
            let act = cx.listener(|this, _: &ClickEvent, window, cx| this.press(Armed::Close, window, cx));
            Some(parts::live(button, can_act, act))
        } else {
            None
        };
        let send = parts::button(
            "comment",
            Some(Icon::Send),
            if is_sending { "Posting..." } else { "Comment" },
            Tone::Outline,
        );
        let send =
            parts::live(send, can_send, cx.listener(|this, _, window, cx| this.submit(&Field::Talk, window, cx)));
        div().flex().justify_end().gap(px(8.)).children(follow).child(send)
    }

    fn review_buttons(&self, cx: &mut Context<Self>) -> Div {
        let (symbol, word) = verdict_look(self.verdict);
        let verdict = div()
            .id("verdict")
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .h(px(24.))
            .px(px(7.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(theme().button_edge)
            .bg(theme().button)
            .hover(|style| style.bg(theme().button_hover))
            .child(icon(symbol, 12., theme().muted))
            .child(SharedString::from(word))
            .child(icon(Icon::ChevronDown, 12., theme().muted));
        let verdict = parts::opener(verdict, cx.listener(|this, at, _, cx| this.open_verdicts(*at, cx)));
        let is_sending = self.is_changing(|kind| matches!(kind, Kind::Review { .. }));
        let word = if is_sending { "Submitting..." } else { "Submit review" };
        let send = parts::live(
            parts::button("submit-review", None, word, Tone::Primary),
            self.can_submit(&Field::Review, cx),
            cx.listener(|this, _, window, cx| this.submit(&Field::Review, window, cx)),
        );
        div().flex().justify_end().gap(px(8.)).child(verdict).child(send)
    }
}
