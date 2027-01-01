//! The steps an agent takes between its replies.

use gpui::{
    AnyElement, Context, Div, ElementId, FontWeight, Hsla, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, prelude::FluentBuilder,
    px,
};
use r3code_core::{
    client::ImageRequest,
    markdown::thought_line,
    model::ItemBody,
    raster::Fit,
    time::Ts,
    timeline::{Group, Icon as StepIcon, Live, Row, RowId, Toggle, ViewedImage, Work},
};

use super::{
    ThreadView,
    motion::{Light, lit, width_of},
    small, space,
};
use crate::{
    assets::{Icon, Mark, icon, log_icon, mark},
    composer,
    document::missing_image,
    images::Loaded,
    selectable::Words,
    text::Type,
    theme::{Fonts, fade, theme},
    ui,
};

const LINE: &str = "step";
/// Icons of steps that went well are dimmer than their labels.
/// The color of the icon in front of a step.
pub(super) fn icon_color() -> Hsla {
    fade(theme().muted, 0.7)
}
/// The space on both sides of a line.
pub(super) const EDGE: f32 = 2.;
/// From there to a line's label.
pub(super) const LABEL: f32 = 30.;

/// Where lines start in a column, and how wide they are. Those of an open group stand in.
pub(super) fn lane(nested: bool, column: f32) -> (f32, f32) {
    if nested { (16., column - 22.) } else { (0., column) }
}

impl ThreadView {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn work(
        &mut self,
        index: usize,
        row_id: &RowId,
        work: &Work,
        created_at: Ts,
        toggle: &Toggle,
        open: bool,
        is_running: bool,
        nested: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (left, width) = lane(nested, self.width);
        let tone = tone(work);
        let is_error = matches!(work.item.body, ItemBody::Error(_));
        let is_notice = matches!(work.item.body, ItemBody::SystemNotice(_));
        let is_only_label = work.is_only_label();
        let text = match (work.is_reasoning() && open, is_running) {
            (true, true) => "Thinking".into(),
            (true, false) => "Thought".into(),
            _ => ui::shared(if nested { &work.label } else { &work.lone_label }),
        };
        let is_cut_off = || {
            let line = Type::body().shape(&text.replace('\n', " "), window, Fonts::get(cx));
            f32::from(line.width) > width - 2. * EDGE - LABEL
        };
        let can_open = match &work.detail {
            Some(_) => false,
            None if is_only_label => open || is_cut_off(),
            None => work.has_detail(),
        };
        // Opened, some labels show in full because nothing below repeats them.
        let is_whole = open && (is_only_label || (matches!(work.item.body, ItemBody::FileChange(_)) && is_cut_off()));
        let line = line(("step", index)).child(cell(step_icon(work.icon, tone.icon)));
        let line = if is_whole {
            line.h_auto().items_start().child(div().flex_1().min_w_0().text_color(tone.label).child(text))
        } else {
            let label = label(work, text, open).text_color(tone.label);
            line.child(label.when(is_error, |label| label.font_weight(FontWeight::MEDIUM)))
        };
        let line = if is_notice { line } else { self.timed(line, index, created_at, is_error, cx) };
        let line = if can_open { self.opening(line, toggle, open, cx) } else { line };
        let row = div().ml(px(left)).w(px(width)).child(match nested {
            true if open => line,
            true => line.mb(px(4.)),
            false => line.my(px(2.)),
        });
        row.children(work.detail.as_ref().map(|message| {
            let message = Words::new(ui::shared(message), self.selectable(row_id, 0));
            div().pl(px(LABEL)).pb(px(2.)).text_color(fade(theme().foreground, 0.8)).child(message)
        }))
        .into_any_element()
    }

    pub(super) fn group(&mut self, index: usize, group: &Group, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(live) = &group.live {
            return self.live(index, group, live, window, cx);
        }
        let color = if group.failed { theme().failed } else { icon_color() };
        let line = line(("group", index))
            .my(px(2.))
            .child(cell(step_icon(group.icon(), color)))
            .child(ui::cut_off(ui::shared(&group.label())).flex_1().text_color(theme().muted));
        let line = self.timed(line, index, group.created_at, false, cx);
        let toggle = group.toggle.clone();
        line.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx))).into_any_element()
    }

    /// What the agent is at, below what it thinks about it.
    fn live(
        &mut self,
        index: usize,
        group: &Group,
        live: &Live,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thought = live.thought.as_ref().filter(|_| !group.open).and_then(|thought| match &thought.item.body {
            ItemBody::Reasoning(reasoning) => Some(thought_line(&reasoning.text)).filter(|line| !line.is_empty()),
            _ => None,
        });
        let is_thought = live.thought.as_ref() == Some(&live.work);
        let label = match (is_thought && thought.is_some(), live.is_active) {
            (true, true) => "Thinking".into(),
            (true, false) => "Thought".into(),
            _ => SharedString::from(live.work.live_label.replace('\n', " ")),
        };
        let label = if live.is_active && !live.work.failed {
            let width = width_of(&label, window, cx).min(self.width - LABEL - 2. * EDGE);
            lit(label, Light::over_label(self.steps(cx), width), window, cx)
        } else {
            ui::cut_off(label).text_color(theme().muted)
        };
        let color = if live.work.failed { theme().failed } else { icon_color() };
        let toggle = group.toggle.clone();
        div()
            .id(("live", index))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx)))
            .children(thought.map(|thought| {
                line(("live-thought", index))
                    .my(px(2.))
                    .items_start()
                    .h_auto()
                    .child(cell(step_icon(StepIcon::Brain, icon_color())))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .line_clamp(4)
                            .text_ellipsis()
                            .text_color(theme().muted)
                            .child(SharedString::from(thought)),
                    )
            }))
            .child(line(("live-step", index)).my(px(2.)).child(cell(step_icon(live.work.icon, color))).child(label))
            .into_any_element()
    }

    pub(super) fn thinking(
        &mut self,
        index: usize,
        toggle: Option<&Toggle>,
        waiting_on: usize,
        is_live: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (symbol, label) = match waiting_on {
            0 => (StepIcon::Brain, "Thinking".into()),
            1 => (StepIcon::Bot, "Waiting on a subagent".into()),
            count => (StepIcon::Bot, SharedString::from(format!("Waiting on {count} subagents"))),
        };
        let line = line(("thinking", index)).my(px(2.));
        let line = if is_live {
            let light = Light::over_line(self.steps(cx), width_of(&label, window, cx) + LABEL + 2. * EDGE);
            line.child(cell(step_icon(symbol, light.on(EDGE + 12., icon_color())))).child(lit(
                label,
                light.from(EDGE + LABEL),
                window,
                cx,
            ))
        } else {
            line.child(cell(step_icon(symbol, icon_color()))).child(ui::cut_off(label).text_color(theme().muted))
        };
        match toggle.cloned() {
            Some(toggle) => line
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx)))
                .into_any_element(),
            None => line.into_any_element(),
        }
    }

    pub(super) fn viewed_images(
        &mut self,
        index: usize,
        row: &Row,
        images: &[ViewedImage],
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const HEIGHT: f32 = 160.;
        let space = space((composer::WIDTH, HEIGHT), Fit::Contain, window);
        let most = (self.width - 2. * EDGE, HEIGHT);
        let mut strip = div().flex().flex_wrap().items_start().gap(px(8.)).px(px(2.));
        for (place, image) in images.iter().enumerate() {
            let known = image.dimensions.map(|dimensions| fit((dimensions.width, dimensions.height), most));
            let asset = self.viewed_asset(image);
            let loaded = if image.pending {
                Loaded::Pending
            } else {
                self.picture(&row.id, ImageRequest { host: self.host(), asset, space }, cx)
            };
            strip = strip.child(match loaded {
                Loaded::Ready(picture) => frame(fit(picture.natural, most))
                    .child(img(picture.image).size_full().rounded(px(theme().round(8.))).object_fit(ObjectFit::Contain))
                    .child(edge())
                    .id(("viewed-image", index * 100 + place))
                    .cursor_pointer()
                    .on_click({
                        let image = image.clone();
                        cx.listener(move |this, _, window, cx| this.open_viewed(index, &image, HEIGHT, window, cx))
                    })
                    .into_any_element(),
                Loaded::Pending => frame(known.unwrap_or(unknown(HEIGHT))).child(edge()).into_any_element(),
                Loaded::Missing => {
                    let name = image.path.rsplit('/').next().unwrap_or_default();
                    frame(known.unwrap_or(unknown(HEIGHT))).child(edge()).child(missing(name)).into_any_element()
                }
            });
        }
        strip.into_any_element()
    }

    /// Adds the time to the end of a line. Mostly it only shows, and takes space, below the pointer.
    fn timed(&self, line: Stateful<Div>, index: usize, at: Ts, always: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_shown = always || self.pointed_step == Some(index);
        line.when(is_shown, |line| line.child(small(self.time(at), theme().muted).mr(px(4.)))).on_hover(cx.listener(
            move |this, is_pointed, _, cx| {
                if *is_pointed {
                    this.pointed_step = Some(index);
                } else if this.pointed_step == Some(index) {
                    this.pointed_step = None;
                }
                cx.notify();
            },
        ))
    }

    /// Makes a line open and close, with an arrow at its end.
    fn opening(&self, line: Stateful<Div>, toggle: &Toggle, open: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let arrow = if open { Icon::ChevronDown } else { Icon::ChevronRight };
        let toggle = toggle.clone();
        line.cursor_pointer()
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .justify_center()
                    .size(px(16.))
                    .when(!open, |cell| cell.invisible().group_hover(LINE, |style| style.visible()))
                    .child(log_icon(arrow, 12., icon_color())),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx)))
    }
}

/// A step in a few words. Some also say how it ended, and show that however long the rest is.
fn label(work: &Work, text: SharedString, open: bool) -> Div {
    let parts = div().flex().flex_1().min_w_0();
    if let Some(answer) = &work.answer {
        let color = if open { theme().muted } else { theme().foreground };
        return parts.gap(px(6.)).child(ui::cut_off(text)).child(ui::cut_off(ui::shared(answer)).text_color(color));
    }
    let notification = match &work.item.body {
        ItemBody::Notification(notification) if *notification.summary == *text => Some(notification),
        _ => None,
    };
    match notification.and_then(|notification| notification.about_command()) {
        Some((command, end)) => parts
            .child(ui::cut_off(command.to_owned()))
            .child(div().flex_none().child(SharedString::from(end.to_owned()))),
        None => ui::cut_off(text).flex_1(),
    }
}

struct Tone {
    icon: Hsla,
    label: Hsla,
}

fn tone(work: &Work) -> Tone {
    if let ItemBody::Error(error) = &work.item.body {
        let color = if error.failure.is_usage_limit() { theme().warning } else { theme().error };
        return Tone { icon: color, label: color };
    }
    Tone {
        icon: if work.failed { theme().failed } else { icon_color() },
        label: if work.is_tool() { theme().muted } else { fade(theme().foreground, 0.8) },
    }
}

/// One line of work. All of them are equally high.
pub(super) fn line(id: impl Into<ElementId>) -> Stateful<Div> {
    div().id(id).group(LINE).flex().items_center().h(px(24.)).px(px(EDGE)).gap(px(6.))
}

/// The space an icon has in front of a label.
pub(super) fn cell(symbol: impl IntoElement) -> Div {
    div().flex().flex_none().items_center().justify_center().size(px(24.)).child(symbol)
}

pub(super) fn step_icon(symbol: StepIcon, color: Hsla) -> impl IntoElement {
    let symbol = match symbol {
        StepIcon::Bot => Icon::Bot,
        StepIcon::Brain => Icon::Brain,
        StepIcon::Browser => return mark(Mark::Browser, 16., color),
        StepIcon::Globe => Icon::Globe,
        StepIcon::Check => Icon::Check,
        StepIcon::ListTodo => Icon::ListTodo,
        StepIcon::CircleAlert => Icon::CircleAlert,
        StepIcon::Computer => Icon::Monitor,
        StepIcon::Code => Icon::Code,
        StepIcon::Device => Icon::Smartphone,
        StepIcon::Eye => Icon::Eye,
        StepIcon::Hammer => Icon::Hammer,
        StepIcon::MessageCircle => Icon::MessageCircle,
        StepIcon::Search => Icon::Search,
        StepIcon::SquarePen => Icon::SquarePen,
        StepIcon::Terminal => Icon::Terminal,
        StepIcon::PullRequest => Icon::PullRequest,
        StepIcon::Wrench => Icon::Wrench,
        StepIcon::X => Icon::X,
        StepIcon::Zap => Icon::Zap,
        StepIcon::T3 => return mark(Mark::R3, 16., color),
    };
    log_icon(symbol, 16., color)
}

/// Where an image is or will be.
pub(super) fn frame((width, height): (f32, f32)) -> Div {
    let frame = div().relative().flex().flex_none().items_center().justify_center();
    frame.w(px(width)).h(px(height)).rounded(px(theme().round(8.))).bg(theme().frame)
}

/// The line around an image.
pub(super) fn edge() -> Div {
    div().absolute().inset_0().rounded(px(theme().round(8.))).border_1().border_color(fade(theme().border, 0.4))
}

/// Says that an image is not there.
pub(super) fn missing(name: &str) -> Div {
    let label = small(missing_image(name), theme().muted).flex_shrink_1().min_w_0().truncate();
    div()
        .flex()
        .items_center()
        .max_w_full()
        .p(px(8.))
        .gap(px(6.))
        .child(icon(Icon::TriangleAlert, 14., theme().muted))
        .child(label)
}

/// The size of a frame for an image that nothing is known about.
pub(super) fn unknown(height: f32) -> (f32, f32) {
    (height * 16. / 9., height)
}

/// The size of something that has to fit, but is never enlarged.
pub(super) fn fit((width, height): (f32, f32), most: (f32, f32)) -> (f32, f32) {
    let scale = (most.0 / width).min(most.1 / height).min(1.);
    (width * scale, height * scale)
}
