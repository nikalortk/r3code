//! Small elements that several views use.

use std::{sync::Arc, time::Duration};

use gpui::{
    App, AppContext, Context, Div, ElementId, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ObjectFit,
    ParentElement, Render, SharedString, Stateful, StatefulInteractiveElement, Styled, StyledImage, Svg, Window, div,
    img, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Asset, ImageRequest},
    groups::Group,
    model::{Project, ProjectIcon, PullRequest, PullRequestState},
    raster::{Fit, Space},
    sidebar::{Monogram, Status},
    theme::css::Part,
};

use crate::{
    assets::{Icon, Mark, icon, mark},
    images::{Images, Loaded, Picture},
    theme::{CLAUDE, Fonts, fade, hex, styled, theme},
};

/// A square button that only shows an icon.
pub fn icon_button(id: impl Into<ElementId>, symbol: Icon, side: f32, size: f32, color: Hsla) -> Stateful<Div> {
    icon_button_on(id, symbol, side, size, color, theme().accent)
}

/// The same on something that has another color for the button that the pointer is on.
pub fn icon_button_on(
    id: impl Into<ElementId>,
    symbol: Icon,
    side: f32,
    size: f32,
    color: Hsla,
    hover: Hsla,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(side))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .hover(move |style| style.bg(hover))
        .child(icon(symbol, size, color))
}

/// A project's picture, or the icon or letters that stand in for it. `is_gray` takes the color away.
pub fn project_icon(
    project: &Project,
    size: f32,
    is_gray: bool,
    images: &Entity<Images>,
    window: &Window,
    cx: &mut App,
) -> Div {
    let tile = div().flex().flex_none().items_center().justify_center().size(px(size));
    match &project.project_icon {
        Some(ProjectIcon::Lucide { name, color }) => {
            let symbol = match &**name {
                "message-square-dashed" => Icon::MessageSquareDashed,
                "messages-square" => Icon::MessagesSquare,
                "terminal" => Icon::Terminal,
                "globe" => Icon::Globe,
                "bot" => Icon::Bot,
                "folder" => Icon::Folder,
                "hammer" => Icon::Hammer,
                "wrench" => Icon::Wrench,
                "server" => Icon::Server,
                _ => Icon::FolderCode,
            };
            let color = hex(project_color(color.as_deref().filter(|_| !is_gray).unwrap_or("gray")));
            return tile.child(icon(symbol, size, color));
        }
        Some(ProjectIcon::Emoji { emoji }) => {
            return tile.text_size(px(size * 0.8)).line_height(px(size)).child(SharedString::from(emoji.clone()));
        }
        Some(ProjectIcon::Monogram { .. }) | None => {}
    }
    let side = (size * window.scale_factor()).round() as u32;
    let show = |picture: Picture| {
        img(picture.image)
            .size(px(size))
            .rounded(px(theme().fixed(size / 4.)))
            .object_fit(ObjectFit::Contain)
            .grayscale(is_gray)
    };
    let monogram = |cx: &mut App| {
        let monogram = Monogram::of(project);
        let color = hex(project_color(monogram.color));
        let font = Fonts::get(cx).code.clone();
        match images
            .update(cx, |images, cx| images.monogram(monogram, side, |monogram| draw_monogram(monogram, &font), cx))
        {
            Loaded::Ready(picture) => div().child(show(picture)),
            _ if is_gray => div(),
            _ => div().size_full().rounded(px(theme().fixed(size / 4.))).bg(fade(color, 0.14)),
        }
    };
    if project.project_icon.is_some() {
        return tile.child(monogram(cx));
    }
    match favicon(project, side, images, cx) {
        Loaded::Ready(picture) => tile.child(show(picture)),
        Loaded::Pending | Loaded::Missing => tile.child(monogram(cx)),
    }
}

/// The same for one of a group's projects. If it has no picture, another one's stands in for it.
pub fn group_icon(
    project: &Project,
    group: &Group,
    size: f32,
    is_gray: bool,
    images: &Entity<Images>,
    window: &Window,
    cx: &mut App,
) -> Div {
    let side = (size * window.scale_factor()).round() as u32;
    let mut shown = project;
    if project.project_icon.is_none() && matches!(favicon(project, side, images, cx), Loaded::Missing) {
        let mut others = std::iter::once(&group.project).chain(&group.members);
        let has_icon = |other: &&Arc<Project>| {
            other.project_icon.is_some() || matches!(favicon(other, side, images, cx), Loaded::Ready(_))
        };
        shown = others.find(has_icon).map_or(project, |other| other);
    }
    project_icon(shown, size, is_gray, images, window, cx)
}

fn favicon(project: &Project, side: u32, images: &Entity<Images>, cx: &mut App) -> Loaded {
    let request = ImageRequest {
        asset: Asset::ProjectFavicon { cwd: project.workspace_root.clone(), path: project.favicon_path.clone() },
        space: Space { width: side, height: side, fit: Fit::Icon },
    };
    images.update(cx, |images, _| images.get(request))
}

/// Letters on a tile. They are stretched to fill it, which only drawings can do.
fn draw_monogram(monogram: &Monogram, font: &str) -> String {
    let color = project_color(monogram.color);
    let corner = theme().fixed(4.);
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    let width = if monogram.text.chars().count() == 1 { 6 } else { 12 };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16" rx="{corner}" fill="#{color:06x}" fill-opacity=".14"/><text x="8" y="10.8" text-anchor="middle" fill="#{color:06x}" font-family="{}, monospace" font-size="8.25" font-weight="700" textLength="{width}" lengthAdjust="spacingAndGlyphs">{}</text></svg>"##,
        escape(font),
        escape(&monogram.text),
    )
}

/// The colors that T3 Code offers for projects: Tailwind's 600 shades on light, and its 400 shades
/// on dark.
fn project_color(name: &str) -> u32 {
    let (light, dark) = match name {
        "red" => (0xe7000b, 0xff6467),
        "orange" => (0xf54900, 0xff8904),
        "amber" => (0xe17100, 0xffb900),
        "yellow" => (0xd08700, 0xfdc700),
        "lime" => (0x5ea500, 0x9ae600),
        "green" => (0x00a63e, 0x05df72),
        "emerald" => (0x009966, 0x00d492),
        "teal" => (0x009689, 0x00d5be),
        "cyan" => (0x0092b8, 0x00d3f2),
        "sky" => (0x0084d1, 0x00bcff),
        "blue" => (0x155dfc, 0x51a2ff),
        "indigo" => (0x4f39f6, 0x7c86ff),
        "violet" => (0x7f22fe, 0xa684ff),
        "purple" => (0x9810fa, 0xc27aff),
        "fuchsia" => (0xc800de, 0xed6aff),
        "pink" => (0xe60076, 0xfb64b6),
        "rose" => (0xec003f, 0xff637e),
        _ => (0x4a5565, 0x99a1af),
    };
    if theme().is_dark { dark } else { light }
}

/// The logo of whoever provides the model.
pub fn provider_icon(instance: Option<&str>, size: f32) -> impl IntoElement {
    let instance = instance.unwrap_or_default().to_ascii_lowercase();
    if instance.contains("codex") || instance.contains("openai") {
        mark(Mark::OpenAi, size, theme().foreground)
    } else if instance.contains("opencode") {
        mark(Mark::OpenCode, size, theme().foreground)
    } else if instance.contains("claude") {
        mark(Mark::Claude, size, hex(CLAUDE))
    } else {
        icon(Icon::Bot, size, theme().muted)
    }
}

/// A pull request's icon and color by its state.
pub fn pull_request_look(pull_request: &PullRequest) -> (Icon, Hsla) {
    let snapshot = pull_request.snapshot.as_ref();
    match snapshot.map(|snapshot| (snapshot.state, snapshot.is_draft)) {
        Some((PullRequestState::Merged, _)) => (Icon::GitMerge, theme().pull_request_merged),
        Some((PullRequestState::Closed, _)) => (Icon::PullRequestClosed, theme().pull_request_closed),
        Some((_, true)) => (Icon::PullRequestDraft, theme().muted),
        Some((PullRequestState::Open, false)) => (Icon::PullRequest, theme().pull_request_open),
        _ => (Icon::PullRequest, theme().muted),
    }
}

/// A thread's color and symbol by what it is doing.
pub fn status_look(status: Status) -> (Hsla, Svg) {
    let filled = |color, symbol| (color, mark(symbol, 14., color));
    match status {
        Status::Working(_) | Status::SettingUp => (theme().link, icon(Icon::CircleDashed, 14., theme().link)),
        Status::Waiting(_) => (theme().muted, icon(Icon::CircleDotDashed, 14., theme().muted)),
        Status::Approval => filled(theme().warning, Mark::StatusShield),
        Status::Input => filled(theme().question, Mark::StatusHelp),
        Status::Action => filled(theme().question, Mark::StatusUserAlert),
        Status::GuestRequest => filled(theme().guest, Mark::StatusUser),
        Status::Limited => filled(theme().warning, Mark::StatusAlert),
        Status::Failed => filled(theme().error, Mark::StatusAlert),
        Status::Woke => filled(theme().link, Mark::StatusAlarm),
        Status::Done => filled(theme().success, Mark::StatusCheck),
    }
}

/// The icon of the computer a thread runs on.
pub fn machine_icon(machine: Option<&str>) -> Icon {
    match machine {
        Some("laptop") => Icon::Laptop,
        Some("phone") => Icon::Smartphone,
        Some("desktop") => Icon::Monitor,
        _ => Icon::Server,
    }
}

/// Text that ends in "…" when it doesn't fit.
pub fn cut_off(text: impl Into<SharedString>) -> Div {
    div().min_w_0().truncate().child(text.into())
}

pub fn shared(text: &Arc<str>) -> SharedString {
    text.clone().into()
}

/// A small button with a word on it.
pub fn outline_button(id: impl Into<ElementId>, label: impl IntoElement) -> Stateful<Div> {
    styled(div().border_color(theme().button_edge).bg(theme().button), Part::Button)
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(24.))
        .px(px(7.))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .border_1()
        .hover(|style| style.bg(theme().button_hover))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().foreground)
        .child(label)
}

/// How long the pointer rests on something before it says what it is.
pub const TIP_DELAY: Duration = Duration::from_millis(600);

/// Says what something is or does, in words.
struct Tip {
    text: SharedString,
    is_code: bool,
}

impl Render for Tip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fonts = Fonts::get(cx);
        tip_frame()
            .font_family(if self.is_code { fonts.code.clone() } else { fonts.text.clone() })
            .child(self.text.clone())
    }
}

/// What the words of a tip lie on.
pub fn tip_frame() -> Div {
    div()
        .max_w(px(320.))
        .px(px(8.))
        .py(px(4.))
        .rounded(px(theme().round(6.)))
        .border_1()
        .border_color(theme().popover_edge)
        .bg(theme().popover)
        .shadow_md()
        .text_color(theme().foreground)
        .text_size(px(12.))
        .line_height(px(16.))
}

/// Shows words while the pointer rests on an element.
pub fn tipped(element: Stateful<Div>, text: impl Into<SharedString>) -> Stateful<Div> {
    with_tip(element, text.into(), false)
}

/// The same in the font for code.
pub fn code_tipped(element: Stateful<Div>, text: impl Into<SharedString>) -> Stateful<Div> {
    with_tip(element, text.into(), true)
}

fn with_tip(element: Stateful<Div>, text: SharedString, is_code: bool) -> Stateful<Div> {
    let build = move |_: &mut Window, cx: &mut App| cx.new(|_| Tip { text: text.clone(), is_code }).into();
    element.tooltip(build).tooltip_show_delay(TIP_DELAY)
}

/// How a checkbox looks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    Yes,
    /// Only some of what it stands for.
    Some,
    No,
}

pub fn checkbox(check: Check) -> Div {
    let mark = (check == Check::Yes).then(|| icon(Icon::Check, 12., theme().send_icon));
    let is_checked = check == Check::Yes;
    let edge = if is_checked { theme().primary } else { fade(theme().foreground, 0.55) };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(theme().round(4.)))
        .border_1()
        .border_color(edge)
        .bg(if is_checked { theme().primary } else { theme().background })
        .children(mark)
        .when(check == Check::Some, |field| field.child(div().w(px(8.)).h(px(1.5)).bg(theme().foreground)))
}

/// "11820" reads as "11,820".
pub fn grouped(count: u64) -> String {
    let digits = count.to_string();
    let mut text = String::with_capacity(digits.len() + digits.len() / 3);
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_numbers_are_grouped() {
        assert_eq!([0, 999, 1000, 11_820, 1_234_567].map(grouped), ["0", "999", "1,000", "11,820", "1,234,567"]);
    }
}
