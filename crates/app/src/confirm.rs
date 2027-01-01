//! Asks before something is lost for good.

use gpui::{
    BoxShadow, Context, DismissEvent, EventEmitter, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, Render, SharedString, Stateful, StatefulInteractiveElement, Styled,
    Window, div, point, prelude::FluentBuilder, px,
};

use crate::theme::{WHITE, fade, theme};

const WIDTH: f32 = 512.;

/// The user wants it.
pub struct Confirmed;

pub struct Confirm {
    focus: FocusHandle,
    question: SharedString,
    /// What happens then.
    note: SharedString,
    /// Whether Enter confirms. At first it does not.
    is_sure: bool,
    /// Whether to show what Enter does, because the user has chosen with the keys.
    shows_focus: bool,
}

impl EventEmitter<Confirmed> for Confirm {}
impl EventEmitter<DismissEvent> for Confirm {}

impl Confirm {
    pub fn new(question: SharedString, note: SharedString, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self { focus, question, note, is_sure: false, shows_focus: false }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match &*event.keystroke.key {
            "escape" => cx.emit(DismissEvent),
            "tab" | "left" | "right" => (self.is_sure, self.shows_focus) = (!self.is_sure, true),
            "enter" | "space" if self.is_sure => cx.emit(Confirmed),
            "enter" | "space" => cx.emit(DismissEvent),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn button(&self, label: &'static str, is_sure: bool) -> Stateful<gpui::Div> {
        let has_focus = self.shows_focus && self.is_sure == is_sure;
        div()
            .id(label)
            .flex()
            .flex_none()
            .items_center()
            .h(px(32.))
            .px(px(11.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .when(has_focus, |button| button.border_color(theme().foreground))
            .child(label)
    }
}

impl Render for Confirm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .p(px(24.))
            .child(
                div()
                    .text_size(px(20.))
                    .line_height(px(27.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(self.question.clone()),
            )
            .child(div().text_color(theme().muted).child(self.note.clone()));
        let edge = |button: Stateful<gpui::Div>, is_sure: bool, color| {
            button.when(!(self.shows_focus && self.is_sure == is_sure), |button| button.border_color(color))
        };
        let cancel = edge(self.button("Cancel", false), false, theme().button_edge)
            .bg(theme().button)
            .hover(|style| style.bg(theme().button_hover))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        let confirm = edge(self.button("Confirm", true), true, theme().danger)
            .bg(theme().danger)
            .text_color(WHITE)
            .hover(|style| style.bg(fade(theme().danger, 0.9)))
            .on_click(cx.listener(|_, _, _, cx| cx.emit(Confirmed)));
        let buttons = div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .px(px(24.))
            .py(px(16.))
            .border_t_1()
            .border_color(theme().border)
            .bg(theme().frame)
            .child(cancel)
            .child(confirm);
        let dialog = div()
            .flex()
            .flex_col()
            .w(px(WIDTH))
            .max_w(window.viewport_size().width - px(32.))
            .overflow_hidden()
            .rounded(px(theme().round(16.)))
            .border_1()
            .border_color(theme().border)
            .bg(theme().background)
            .shadow(vec![BoxShadow {
                color: theme().dialog_shadow,
                offset: point(px(0.), px(24.)),
                blur_radius: px(64.),
                spread_radius: px(-24.),
                inset: false,
            }])
            .text_size(px(14.))
            .line_height(px(20.))
            .child(words)
            .child(buttons);
        // As in T3 Code, a press beside it is no answer.
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(fade(theme().background, 0.64))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(dialog)
    }
}
