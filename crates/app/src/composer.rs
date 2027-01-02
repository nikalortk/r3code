//! The box a prompt is written in.

use std::{rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt, AnyElement, App, BoxShadow, Div, Entity, FontWeight, Hsla, InteractiveElement,
    IntoElement, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Transformation, Window,
    div, img, percentage, point, prelude::FluentBuilder, px,
};
use r3code_core::{
    model::{Id, ModelSelection},
    models::{Label, Models},
    side_chat::Reference,
    theme::css::Part,
};

use crate::{
    assets::{Icon, Mark, icon, mark},
    attachments::{self, Attached, attachments},
    editor::{self, Editor},
    images::{Images, Picture},
    theme::{WHITE, fade, styled, theme},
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
/// Between attached files and the text.
const FILES_BELOW: f32 = 12.;
/// The send button's side.
pub const SEND: f32 = 32.;
/// How far a notice stands out above the box.
pub const NOTICE: f32 = 34.;
/// Between the model button's right end and the box.
pub const MODEL_RIGHT: f32 = 1. + 8. + 2. * (SEND + 8.);

/// What the user can press in the box and around it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Press {
    /// Picks files to attach.
    Attach,
    /// Shows an attached image in full.
    Open(Id),
    Remove(Id),
    /// Takes away what refers to a side chat.
    RemoveReference(Id),
    Retry(Id),
    /// Shows the models there are.
    Model,
    /// The round button.
    Act,
    /// Picks another project for a new thread.
    Project,
    NoProject,
    AddProject,
    CancelClone,
    RetryClone,
    /// Removes the project whose repository could not be cloned.
    RemoveProject,
    /// Closes the notice.
    Dismiss,
}

pub type OnPress = Rc<dyn Fn(&Press, &mut Window, &mut App)>;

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
    pub fn of(selection: &ModelSelection, models: &Models) -> Self {
        Self { provider: Some(ui::shared(&selection.instance_id)), label: models.label(selection) }
    }
}

/// Everything the box shows.
pub struct Content<'a> {
    pub editor: &'a Entity<Editor>,
    pub files: &'a [Attached],
    pub references: &'a [Reference],
    pub model: Model,
    pub action: Action,
    /// Whether the prompt is on its way.
    pub is_sending: bool,
    /// Whether files are being dragged over the page.
    pub awaits_drop: bool,
    pub sky: Option<&'a Picture>,
    pub notice: Option<Div>,
}

/// The width that lines have in a box.
pub fn text_width(width: f32) -> f32 {
    width - 2. * (PADDING + 1.)
}

/// The height of a box of this width, which grows with the text and the files.
pub fn height(width: f32, editor: &Editor, files: &[Attached], references: &[Reference]) -> f32 {
    let attached = attachments::height(files, references.len(), text_width(width));
    let attached = if attached > 0. { attached + FILES_BELOW } else { 0. };
    AROUND + attached + editor.height()
}

/// A notice stands out above the space that the box itself takes up.
pub fn composer(
    width: f32,
    content: Content,
    images: &Entity<Images>,
    on_press: &OnPress,
    window: &Window,
    cx: &mut App,
) -> Div {
    let Content { editor, files, references, model, action, is_sending, awaits_drop, sky, notice } = content;
    let files_shown = (!files.is_empty() || !references.is_empty())
        .then(|| attachments(files, references, text_width(width), images, on_press, window, cx));
    div()
        .relative()
        .flex_none()
        .w(px(width))
        .h(px(height(width, editor.read(cx), files, references)))
        .children(notice.map(|notice| notice.absolute().left(px(22.)).top(px(-NOTICE))))
        .child(
            input(editor, files_shown, &model, action_button(action, is_sending, sky, on_press), on_press, window, cx)
                .when(awaits_drop, |input| input.border_color(fade(theme().primary, 0.7))),
        )
}

fn input(
    editor: &Entity<Editor>,
    files: Option<impl IntoElement>,
    model: &Model,
    action: impl IntoElement,
    on_press: &OnPress,
    window: &Window,
    cx: &App,
) -> Div {
    let is_empty = editor.read(cx).draft().text().is_empty();
    let press = |press: Press| {
        let on_press = on_press.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut App| on_press(&press, window, cx)
    };
    let above = if files.is_some() { FILES_BELOW } else { PADDING };
    let placeholder = ui::cut_off("Ask anything. @ files, $ skills, / commands")
        .absolute()
        .top(px(editor::EDGE))
        .left(px(editor::EDGE))
        .right(px(editor::EDGE))
        .text_color(theme().muted);
    let part = if editor.read(cx).is_focused(window) { Part::FocusedComposer } else { Part::Composer };
    let corner = theme().corner(part, 16.);
    let (below, blur) = if theme().is_dark { (4., 16.) } else { (1., 2.) };
    let shadow = BoxShadow {
        color: theme().composer_shadow,
        offset: point(px(0.), px(below)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    };
    let field = div().border_1().border_color(theme().composer_edge).bg(theme().composer).shadow(vec![shadow]);
    styled(field, part)
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .rounded(px(corner))
        .text_size(px(14.))
        .line_height(px(22.75))
        .child(
            div()
                .absolute()
                .top_0()
                .left(px((corner - 1.).max(0.)))
                .right(px((corner - 1.).max(0.)))
                .h(px(1.))
                .bg(theme().composer_shine),
        )
        .children(files.map(|files| div().flex_none().mt(px(PADDING)).mx(px(PADDING)).child(files)))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .mt(px(above - editor::EDGE))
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
                .child(
                    ui::icon_button("attach", Icon::Paperclip, 28., 16., theme().muted)
                        .cursor_pointer()
                        .on_click(press(Press::Attach)),
                )
                .child(div().flex().flex_1().min_w_0().justify_end().when(!model.label.name.is_empty(), |space| {
                    space.child(model_button(model).cursor_pointer().on_click(press(Press::Model)))
                }))
                .child(ui::icon_button("dictate", Icon::Mic, SEND, 16., theme().muted).ml(px(8.)))
                .child(div().flex_none().ml(px(8.)).child(action)),
        )
}

/// How serious a notice is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    /// Something takes a while.
    Busy,
    /// Something has stopped, but can go on.
    Warning,
    /// Something did not work.
    Problem,
}

/// A line about what is wrong. Its lower end is behind the box.
pub fn notice(
    width: f32,
    (tone, symbol): (Tone, Icon),
    title: SharedString,
    reason: SharedString,
    actions: impl IntoIterator<Item = Stateful<Div>>,
) -> Div {
    let (color, border, background): (Hsla, Hsla, Hsla) = match tone {
        Tone::Busy => (theme().muted, theme().composer_edge, theme().composer),
        Tone::Warning => (theme().muted, theme().notice_edge, theme().notice),
        Tone::Problem => (theme().error, theme().problem_edge, theme().problem),
    };
    div()
        .flex()
        .w(px(width - 44.))
        .h(px(NOTICE + 16.))
        .pt(px(4.))
        .px(px(3.))
        .gap(px(4.))
        .rounded_t(px(theme().corner(Part::Composer, 16.)))
        .border_1()
        .border_b_0()
        .border_color(border)
        .bg(background)
        .text_size(px(12.))
        .line_height(px(24.))
        .child(div().flex().flex_none().items_center().justify_center().size(px(24.)).child(icon(symbol, 12., color)))
        .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(title))
        .child(ui::cut_off(reason).flex_1().text_color(theme().muted))
        .children(actions)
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
        .rounded(px(theme().corner(Part::Button, 6.)))
        .rounded_tr(px((theme().corner(Part::Composer, 16.) - 5.).max(0.)))
        .font_weight(FontWeight::MEDIUM)
        .hover(|style| style.bg(fade(theme().foreground, 0.08)))
        .child(label)
}

fn action_button(action: Action, is_sending: bool, sky: Option<&Picture>, on_press: &OnPress) -> Stateful<Div> {
    let corner = theme().circle(SEND);
    let button = div()
        .id("act")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(SEND))
        .rounded(px(corner))
        .on_click({
            let on_press = on_press.clone();
            move |_, window, cx| on_press(&Press::Act, window, cx)
        });
    // Themes without artwork have a plain button, which is grey while there is nothing to send.
    if !theme().has_artwork && action == Action::Idle && !is_sending {
        let symbol = mark(Mark::Send, 14., theme().muted);
        return button.bg(fade(theme().foreground, 0.12)).child(symbol);
    }
    let icon_color = theme().send_icon;
    let night = |symbol: AnyElement| {
        let art = sky.map(|sky| img(sky.image.clone()).absolute().inset_0().size(px(SEND)));
        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .size_full()
            .rounded(px(corner))
            .bg(theme().send)
            .children(art)
            .child(symbol)
    };
    if is_sending {
        let turning = icon(Icon::LoaderCircle, 16., icon_color).with_animation(
            "sending",
            Animation::new(Duration::from_secs(1)).repeat(),
            |mark, turned| mark.with_transformation(Transformation::rotate(percentage(turned))),
        );
        return button.opacity(0.64).child(night(turning.into_any_element()));
    }
    let button = if action == Action::Idle { button } else { button.cursor_pointer() };
    match action {
        Action::Idle => button.opacity(0.64).child(night(mark(Mark::Send, 14., icon_color).into_any_element())),
        Action::Send => button.child(night(mark(Mark::Send, 14., icon_color).into_any_element())),
        Action::Steer => button.child(night(icon(Icon::CornerUpRight, 16., icon_color).into_any_element())),
        Action::Resume => button.child(night(mark(Mark::Resume, 16., icon_color).into_any_element())),
        Action::Stop => button.bg(theme().stop).child(div().size(px(8.)).rounded(px(theme().fixed(1.5))).bg(WHITE)),
    }
}

fn model_button(model: &Model) -> Stateful<Div> {
    let Label { name, effort, is_fast, has_workflows, context } = model.label.clone();
    let traits = (effort.is_some() || is_fast || has_workflows || context.is_some()).then(|| {
        let traits = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .ml(px(-2.))
            .text_color(theme().muted)
            .font_weight(FontWeight::NORMAL);
        traits
            .children(effort)
            .children(is_fast.then(|| icon(Icon::ZapFilled, 12., theme().muted)))
            .children(has_workflows.then(|| icon(Icon::Workflow, 12., theme().muted)))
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
        .rounded(px(theme().corner(Part::Button, 8.)))
        .hover(|style| style.bg(theme().accent))
        .child(ui::provider_icon(model.provider.as_deref(), 16.))
        .child(ui::cut_off(name).text_color(fade(theme().foreground, 0.8)))
        .children(traits)
}
