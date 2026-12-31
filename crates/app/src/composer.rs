//! The box a prompt is written in. It does not send anything yet.

use gpui::{
    App, BoxShadow, Div, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    Styled, Svg, div, img, point, prelude::FluentBuilder, px,
};
use r3code_core::{
    model::ThreadShell,
    models::{Label, Models},
};

use crate::{
    assets::{Icon, Mark, icon, mark},
    editor::{self, Editor},
    images::Picture,
    theme::{self, fade},
    ui,
};

/// How wide the box gets. In small windows it is narrower.
pub const WIDTH: f32 = 736.;
/// The box around a short prompt.
pub const HEIGHT: f32 = AROUND + 46.;
/// What the box takes up without the text.
const AROUND: f32 = 66.;
/// Between the edges of the box and the text.
const PADDING: f32 = 16.;
/// The send button's side.
pub const SEND: f32 = 32.;
/// How far a notice stands out above the box.
pub const NOTICE: f32 = 34.;

/// What the round button will do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Action {
    /// There is nothing to send yet.
    Idle,
    Send,
    /// Sends something while the agent works.
    Steer,
    /// Stops the agent.
    Stop,
    /// Lets the agent go on where it was stopped.
    Resume,
}

impl Action {
    /// What the button is for once there is something to send.
    pub fn with_text(self) -> Self {
        if self == Self::Stop { Self::Steer } else { Self::Send }
    }
}

/// The model a thread runs on, as its button names it.
#[derive(Clone, Debug, Default)]
pub struct Model {
    provider: Option<SharedString>,
    label: Label,
}

impl Model {
    pub fn of(thread: &ThreadShell, models: &Models) -> Self {
        let selection = thread.model_selection.as_ref();
        let instance = selection.map(|selection| &selection.instance_id).or(thread.provider_instance_id.as_ref());
        Self {
            provider: instance.map(ui::shared),
            label: selection.map(|selection| models.label(selection)).unwrap_or_default(),
        }
    }
}

/// The width that lines have in a box.
pub fn text_width(width: f32) -> f32 {
    width - 2. * (PADDING + 1.)
}

/// The height of the box, which grows with the text.
pub fn height(editor: &Editor) -> f32 {
    AROUND + editor.height()
}

/// A `notice` stands out above the space that the box itself takes up.
pub fn composer(
    width: f32,
    editor: &Entity<Editor>,
    model: &Model,
    action: Action,
    sky: Option<&Picture>,
    notice: Option<Div>,
    cx: &App,
) -> Div {
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height(editor.read(cx))))
        .children(notice.map(|notice| notice.absolute().left(px(22.)).top(px(-NOTICE))))
        .child(input(editor, model, action, sky, cx))
}

fn input(editor: &Entity<Editor>, model: &Model, action: Action, sky: Option<&Picture>, cx: &App) -> Div {
    let is_empty = editor.read(cx).draft().text().is_empty();
    let placeholder = ui::cut_off("Ask anything. @ files, $ skills, / commands")
        .absolute()
        .top(px(editor::EDGE))
        .left(px(editor::EDGE))
        .right(px(editor::EDGE))
        .text_color(theme::MUTED);
    div()
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .rounded(px(16.))
        .border_1()
        .border_color(fade(theme::WHITE, 0.055))
        .bg(theme::hex(0x0e0e0e))
        .shadow(vec![BoxShadow {
            color: fade(theme::BACKGROUND, 0.6),
            offset: point(px(0.), px(4.)),
            blur_radius: px(16.),
            spread_radius: px(0.),
            inset: false,
        }])
        .text_size(px(14.))
        .line_height(px(22.75))
        .child(div().absolute().top_0().left(px(15.)).right(px(15.)).h(px(1.)).bg(fade(theme::WHITE, 0.03)))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .mt(px(PADDING - editor::EDGE))
                .mx(px(PADDING - editor::EDGE))
                .mb(px(-editor::EDGE))
                .when(is_empty, |field| field.child(placeholder))
                .child(editor.clone()),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .h(px(48.))
                .px(px(8.))
                .child(ui::icon_button("attach", Icon::Paperclip, 28., 16., theme::MUTED))
                .child(
                    div()
                        .flex()
                        .flex_1()
                        .min_w_0()
                        .justify_end()
                        .when(!model.label.name.is_empty(), |space| space.child(model_button(model))),
                )
                .child(ui::icon_button("dictate", Icon::Mic, SEND, 16., theme::MUTED).ml(px(8.)))
                .child(action_button(action, sky).ml(px(8.))),
        )
}

/// A line about the connection. Its lower end is behind the box.
pub fn notice(width: f32, title: SharedString, reason: SharedString, action: Stateful<Div>) -> Div {
    div()
        .flex()
        .w(px(width - 44.))
        .h(px(NOTICE + 16.))
        .pt(px(4.))
        .px(px(3.))
        .gap(px(4.))
        .rounded_t(px(16.))
        .border_1()
        .border_b_0()
        .border_color(theme::hex(0x533609))
        .bg(theme::hex(0x21190d))
        .text_size(px(12.))
        .line_height(px(24.))
        .child(div().flex().flex_none().items_center().justify_center().size(px(24.)).child(icon(
            Icon::WifiOff,
            12.,
            theme::MUTED,
        )))
        .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(title))
        .child(ui::cut_off(reason).flex_1().text_color(theme::MUTED))
        .child(action)
}

/// A small button without a border, as notices have them.
pub fn notice_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(24.))
        .px(px(8.))
        .rounded(px(6.))
        .rounded_tr(px(11.))
        .font_weight(FontWeight::MEDIUM)
        .hover(|style| style.bg(fade(theme::WHITE, 0.08)))
        .child(label)
}

fn action_button(action: Action, sky: Option<&Picture>) -> Div {
    let button = div().relative().flex().flex_none().items_center().justify_center().size(px(SEND)).rounded_full();
    let night = |symbol: Svg| {
        let art = sky.map(|sky| img(sky.image.clone()).absolute().inset_0().size(px(SEND)));
        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .rounded_full()
            .bg(theme::hex(0x14143c))
            .children(art)
            .child(symbol)
    };
    match action {
        Action::Idle => button.opacity(0.64).child(night(mark(Mark::Send, 14., theme::WHITE))),
        Action::Send => button.child(night(mark(Mark::Send, 14., theme::WHITE))),
        Action::Steer => button.child(night(icon(Icon::CornerUpRight, 16., theme::WHITE))),
        Action::Resume => button.child(night(mark(Mark::Resume, 16., theme::WHITE))),
        Action::Stop => button.bg(theme::STOP).child(div().size(px(8.)).rounded(px(1.5)).bg(theme::WHITE)),
    }
}

fn model_button(model: &Model) -> impl IntoElement {
    let Label { name, effort, is_fast, has_workflows, context } = model.label.clone();
    let traits = (effort.is_some() || is_fast || has_workflows || context.is_some()).then(|| {
        let traits = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .ml(px(-2.))
            .text_color(theme::MUTED)
            .font_weight(FontWeight::NORMAL);
        traits
            .children(effort)
            .children(is_fast.then(|| icon(Icon::ZapFilled, 12., theme::MUTED)))
            .children(has_workflows.then(|| icon(Icon::Workflow, 12., theme::MUTED)))
            .children(context.map(|context| div().text_size(px(12.)).child(context)))
    });
    div()
        .id("model")
        .flex()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .h(px(28.))
        .px(px(9.))
        .gap(px(6.))
        .rounded(px(8.))
        .hover(|style| style.bg(fade(theme::WHITE, 0.04)))
        .child(ui::provider_icon(model.provider.as_deref(), 16.))
        .child(ui::cut_off(name).text_color(fade(theme::FOREGROUND, 0.8)))
        .children(traits)
}
