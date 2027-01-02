//! The fields that the user writes in: comments, replies, and what is already there and changes.

use std::sync::Arc;

use gpui::{
    AnyElement, AppContext, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window,
    div, prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    change::{Kind, LineComment},
    model::CommentKind,
};

use super::{
    Popup, PullRequestView,
    parts::{self, Tone},
};
use crate::{
    editor::{EDGE, Editor, EditorEvent},
    theme::{fade, theme},
    ui,
};

/// What a field is for. What is written in it stays until it is sent or given up.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Title,
    Description,
    /// Another text for a comment that is there.
    Comment(Arc<str>),
    Reply(Arc<str>),
    /// A comment about the line that was chosen, as part of a review.
    Line,
    /// A comment on everything.
    Talk,
    /// What a review says besides its comments on lines.
    Review,
    /// What the user looks for in a list of people or labels.
    Search,
}

/// Between a field's edge and its text.
const PADDING: f32 = 10.;

impl PullRequestView {
    /// Opens a field with what is already written, and lets the user type.
    pub(super) fn open_field(&mut self, field: Field, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        if !self.fields.contains_key(&field) {
            let editor = cx.new(|cx| match field {
                Field::Title => Editor::line_with(text, window, cx),
                Field::Search => Editor::line(window, cx),
                _ => Editor::note(text, window, cx),
            });
            let of = field.clone();
            cx.subscribe_in(&editor, window, move |this, _, event, window, cx| match event {
                EditorEvent::Used if of == Field::Search => this.searched(cx),
                // It may have another height now.
                EditorEvent::Used => {
                    this.remeasure();
                    cx.notify();
                }
                EditorEvent::Submit => this.submit(&of, window, cx),
                EditorEvent::Menu(_) | EditorEvent::Files(_) => {}
            })
            .detach();
            self.fields.insert(field.clone(), editor);
        }
        if let Some(editor) = self.fields.get(&field) {
            editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        self.rebuild(cx);
    }

    pub(super) fn has_field(&self, field: &Field) -> bool {
        self.fields.contains_key(field)
    }

    pub(super) fn written(&self, field: &Field, cx: &Context<Self>) -> String {
        self.fields.get(field).map(|editor| editor.read(cx).draft().text().to_owned()).unwrap_or_default()
    }

    /// Gives up what is written in a field.
    pub(super) fn drop_field(&mut self, field: &Field, window: &mut Window, cx: &mut Context<Self>) {
        if self.fields.remove(field).is_some() {
            self.previewed.remove(field);
            if *field == Field::Line {
                self.code.draft = None;
            }
            window.focus(&self.focus, cx);
            self.rebuild(cx);
        }
    }

    /// Whether a field has the keys.
    pub(super) fn is_writing(&self, field: &Field, window: &Window, cx: &Context<Self>) -> bool {
        self.fields.get(field).is_some_and(|editor| editor.read(cx).focus_handle().is_focused(window))
    }

    /// Leaves the field that has the keys. Returns whether there was one.
    pub(super) fn leave_field(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let field = self.fields.keys().find(|field| self.is_writing(field, window, cx)).cloned();
        let Some(field) = field else { return false };
        self.drop_field(&field, window, cx);
        true
    }

    /// Closes the field whose text the host has now.
    pub(super) fn leave_field_of(&mut self, kind: &Kind, window: &mut Window, cx: &mut Context<Self>) {
        let field = match kind {
            Kind::Title(_) => Field::Title,
            Kind::Description(_) => Field::Description,
            Kind::Rewrite { comment, .. } => Field::Comment(comment.clone()),
            Kind::Reply { thread, .. } => Field::Reply(thread.clone()),
            Kind::Comment(_) => Field::Talk,
            Kind::Review { body, comments, .. } => {
                // An approval with the button leaves alone what the user is still writing.
                self.review.comments.retain(|comment| !comments.contains(comment));
                if !self.review.comments.is_empty() || self.written(&Field::Review, cx).trim_end() != &**body {
                    return;
                }
                Field::Review
            }
            Kind::Run { .. }
            | Kind::Resolve { .. }
            | Kind::React { .. }
            | Kind::Viewed { .. }
            | Kind::Reviewers { .. }
            | Kind::Labels { .. } => return,
        };
        if matches!(field, Field::Talk | Field::Review) && self.popup == Some(Popup::Composer) {
            self.close_popup(window, cx);
        }
        self.drop_field(&field, window, cx);
    }

    /// What sending a field asks of the host. `None` when there is nothing to send.
    fn kind_of(&self, field: &Field, cx: &Context<Self>) -> Option<Kind> {
        let text = self.written(field, cx);
        let is_blank = text.trim().is_empty();
        let body: Arc<str> = text.trim_end().into();
        Some(match field {
            Field::Description => Kind::Description(body),
            Field::Review => return self.review.submit(self.verdict, &text, self.seen_head.clone()),
            _ if is_blank => return None,
            Field::Title => Kind::Title(text.trim().into()),
            Field::Comment(comment) => {
                let known = self.items.iter().flat_map(|item| item.comments()).find(|known| known.id == *comment)?;
                let kind = if known.kind == CommentKind::Unknown { CommentKind::Line } else { known.kind };
                Kind::Rewrite { comment: comment.clone(), kind, body }
            }
            Field::Reply(thread) => Kind::Reply { thread: thread.clone(), body },
            Field::Talk => Kind::Comment(body),
            Field::Line | Field::Search => return None,
        })
    }

    pub(super) fn can_submit(&self, field: &Field, cx: &Context<Self>) -> bool {
        match field {
            Field::Line => !self.written(field, cx).trim().is_empty(),
            _ => self.kind_of(field, cx).is_some_and(|kind| !self.is_sending(&kind)),
        }
    }

    /// Whether the same field is on its way already.
    fn is_sending(&self, kind: &Kind) -> bool {
        self.is_changing(|sent| std::mem::discriminant(sent) == std::mem::discriminant(kind))
    }

    pub(super) fn submit(&mut self, field: &Field, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_submit(field, cx) {
            return;
        }
        if *field == Field::Line {
            if let Some(draft) = self.code.draft.take() {
                let body = self.written(field, cx).trim_end().into();
                let comment = LineComment { path: draft.path, old_path: draft.old_path, line: draft.line, body };
                self.review.comments.push(comment);
                self.is_reviewing = true;
            }
            self.drop_field(field, window, cx);
            return;
        }
        let Some(kind) = self.kind_of(field, cx) else { return };
        // Without a difference, there is nothing to tell the host.
        let detail = self.detail.as_ref();
        let is_same = match &kind {
            Kind::Title(title) => detail.is_some_and(|detail| detail.title == *title),
            Kind::Description(body) => detail.is_some_and(|detail| detail.body == *body),
            _ => false,
        };
        if is_same { self.drop_field(field, window, cx) } else { self.change(kind, cx) }
    }

    /// The field itself, this wide.
    pub(super) fn field(
        &self,
        field: &Field,
        placeholder: &'static str,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let editor = self.fields.get(field)?;
        let is_line = *field == Field::Title;
        if !is_line {
            let inner = width - 2. * (PADDING + 1.);
            editor.update(cx, |editor, cx| editor.set_width(inner, window, cx));
        }
        let shown = editor.read(cx);
        let is_empty = shown.draft().text().is_empty();
        // Room for a few lines, even before there are any.
        let fewest = match field {
            Field::Description | Field::Comment(_) => 6.,
            Field::Talk | Field::Review | Field::Line | Field::Reply(_) => 3.,
            Field::Title | Field::Search => 1.,
        };
        let height = shown.height().max(fewest * crate::text::BODY_LINE);
        let height = if is_line { crate::text::BODY_LINE } else { height };
        let edge = if shown.is_focused(window) { theme().focus } else { theme().composer_edge };
        let hint =
            ui::cut_off(placeholder).absolute().top(px(EDGE)).left(px(EDGE)).right(px(EDGE)).text_color(theme().muted);
        let inner =
            div().relative().h(px(height + 2. * EDGE)).when(is_empty, |inner| inner.child(hint)).child(editor.clone());
        let frame = div()
            .w(px(width))
            .px(px(PADDING - EDGE))
            .py(px(if is_line { 0. } else { 4. }))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(edge)
            .bg(theme().composer)
            .text_size(px(14.))
            .line_height(px(crate::text::BODY_LINE))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(inner);
        Some(frame)
    }

    /// A field with the buttons that send it or give it up. Longer texts can be read as they will
    /// look before that.
    pub(super) fn field_with_buttons(
        &mut self,
        field: &Field,
        placeholder: &'static str,
        send: &'static str,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let is_changing_text = matches!(field, Field::Title | Field::Description | Field::Comment(_));
        let is_previewed = self.previewed.contains(field);
        let input = self.field(field, placeholder, width, window, cx)?;
        let modes = (is_changing_text && *field != Field::Title).then(|| self.modes(field, is_previewed, cx));
        let input = if is_previewed { self.preview(field, width, window, cx) } else { input };
        let is_sending = self.kind_of(field, cx).is_some_and(|kind| self.is_sending(&kind));
        let (of, other) = (field.clone(), field.clone());
        let id = |name: &str| SharedString::from(format!("{name}-{field:?}"));
        let cancel = parts::live(
            parts::button(id("cancel"), None, "Cancel", Tone::Ghost),
            !is_sending,
            cx.listener(move |this, _, window, cx| this.drop_field(&of, window, cx)),
        );
        let (label, tone) = match is_changing_text {
            true if is_sending => ("Saving...", Tone::Outline),
            true => (send, Tone::Outline),
            false if is_sending => ("Sending...", Tone::Primary),
            false => (send, Tone::Primary),
        };
        let send = parts::live(
            parts::button(id("send"), None, label, tone),
            self.can_submit(field, cx),
            cx.listener(move |this, _, window, cx| this.submit(&other, window, cx)),
        );
        let buttons = div().flex().justify_end().gap(px(8.)).child(cancel).child(send);
        let modes = modes.map(|modes| div().flex().child(modes));
        let all = div().flex().flex_col().gap(px(8.)).children(modes).child(input).child(buttons);
        Some(all.into_any_element())
    }

    /// Chooses between the field and how its text will look.
    fn modes(&self, field: &Field, is_previewed: bool, cx: &mut Context<Self>) -> Div {
        let (view, field) = (cx.entity(), field.clone());
        let options = [(false, "Write".into()), (true, "Preview".into())];
        parts::segmented("editor-mode", &options, is_previewed, move |is_on, window, cx| {
            view.update(cx, |view, cx| {
                if is_on {
                    view.previewed.insert(field.clone());
                } else {
                    view.previewed.remove(&field);
                    if let Some(editor) = view.fields.get(&field) {
                        editor.update(cx, |editor, cx| editor.focus(window, cx));
                    }
                }
                view.remeasure();
                cx.notify();
            });
        })
    }

    fn preview(&mut self, field: &Field, width: f32, window: &mut Window, cx: &mut Context<Self>) -> Div {
        const INSET: f32 = 12.;
        let body: Arc<str> = self.written(field, cx).into();
        let canvas = self.text(&body, width - 2. * (INSET + 1.), window, cx);
        let text = match canvas {
            Some(canvas) => div().child(self.readable(&body, canvas, cx)),
            None => parts::muted("Nothing to preview."),
        };
        text.w(px(width))
            .px(px(INSET))
            .py(px(8.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(fade(theme().border, 0.6))
    }
}
