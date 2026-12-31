//! Small elements that several views use.

use std::sync::Arc;

use gpui::{
    App, Div, ElementId, Entity, FontWeight, Hsla, InteractiveElement, IntoElement, ObjectFit, ParentElement,
    SharedString, Stateful, Styled, StyledImage, Svg, Window, div, img, px,
};
use r3code_core::{
    client::{Asset, ImageRequest},
    model::{Project, ProjectIcon, PullRequest, PullRequestState},
    raster::{Fit, Space},
    sidebar::{Monogram, Status},
};

use crate::{
    assets::{Icon, Mark, icon, mark},
    images::{Images, Loaded, Picture},
    theme::{self, Fonts, fade, hex},
};

/// A square button that only shows an icon.
pub fn icon_button(id: impl Into<ElementId>, symbol: Icon, side: f32, size: f32, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(side))
        .rounded(px(8.))
        .hover(|style| style.bg(fade(theme::WHITE, 0.04)))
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
        img(picture.image).size(px(size)).rounded(px(size / 4.)).object_fit(ObjectFit::Contain).grayscale(is_gray)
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
            _ => div().size_full().rounded(px(size / 4.)).bg(fade(color, 0.14)),
        }
    };
    if project.project_icon.is_some() {
        return tile.child(monogram(cx));
    }
    let request = ImageRequest {
        asset: Asset::ProjectFavicon { cwd: project.workspace_root.clone(), path: project.favicon_path.clone() },
        space: Space { width: side, height: side, fit: Fit::Icon },
    };
    match images.update(cx, |images, _| images.get(request)) {
        Loaded::Ready(picture) => tile.child(show(picture)),
        Loaded::Pending | Loaded::Missing => tile.child(monogram(cx)),
    }
}

/// Letters on a tile. They are stretched to fill it, which only drawings can do.
fn draw_monogram(monogram: &Monogram, font: &str) -> String {
    let color = project_color(monogram.color);
    let escape = |text: &str| text.replace('&', "&amp;").replace('<', "&lt;").replace('"', "&quot;");
    let width = if monogram.text.chars().count() == 1 { 6 } else { 12 };
    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16" rx="4" fill="#{color:06x}" fill-opacity=".14"/><text x="8" y="10.8" text-anchor="middle" fill="#{color:06x}" font-family="{}, monospace" font-size="8.25" font-weight="700" textLength="{width}" lengthAdjust="spacingAndGlyphs">{}</text></svg>"##,
        escape(font),
        escape(&monogram.text),
    )
}

/// Tailwind's 400 shades, which T3 Code offers for projects.
fn project_color(name: &str) -> u32 {
    match name {
        "red" => 0xff6467,
        "orange" => 0xff8904,
        "amber" => 0xffb900,
        "yellow" => 0xfdc700,
        "lime" => 0x9ae600,
        "green" => 0x05df72,
        "emerald" => 0x00d492,
        "teal" => 0x00d5be,
        "cyan" => 0x00d3f2,
        "sky" => 0x00bcff,
        "blue" => 0x51a2ff,
        "indigo" => 0x7c86ff,
        "violet" => 0xa684ff,
        "purple" => 0xc27aff,
        "fuchsia" => 0xed6aff,
        "pink" => 0xfb64b6,
        "rose" => 0xff637e,
        _ => 0x99a1af,
    }
}

/// The logo of whoever provides the model.
pub fn provider_icon(instance: Option<&str>, size: f32) -> impl IntoElement {
    let instance = instance.unwrap_or_default().to_ascii_lowercase();
    if instance.contains("codex") || instance.contains("openai") {
        mark(Mark::OpenAi, size, theme::FOREGROUND)
    } else if instance.contains("opencode") {
        mark(Mark::OpenCode, size, theme::FOREGROUND)
    } else if instance.contains("claude") {
        mark(Mark::Claude, size, theme::CLAUDE)
    } else {
        icon(Icon::Bot, size, theme::MUTED)
    }
}

/// A pull request's icon and color by its state.
pub fn pull_request_look(pull_request: &PullRequest) -> (Icon, Hsla) {
    let snapshot = pull_request.snapshot.as_ref();
    match snapshot.map(|snapshot| (snapshot.state, snapshot.is_draft)) {
        Some((PullRequestState::Merged, _)) => (Icon::GitMerge, fade(theme::VIOLET, 0.9)),
        Some((PullRequestState::Closed, _)) => (Icon::PullRequestClosed, fade(theme::RED, 0.9)),
        Some((_, true)) => (Icon::PullRequestDraft, theme::MUTED),
        Some((PullRequestState::Open, false)) => (Icon::PullRequest, fade(theme::EMERALD, 0.9)),
        _ => (Icon::PullRequest, theme::MUTED),
    }
}

/// A thread's color and symbol by what it is doing.
pub fn status_look(status: Status) -> (Hsla, Svg) {
    let filled = |color, symbol| (color, mark(symbol, 14., color));
    match status {
        Status::Working(_) | Status::SettingUp => (theme::LINK, icon(Icon::CircleDashed, 14., theme::LINK)),
        Status::Waiting(_) => (theme::MUTED, icon(Icon::CircleDotDashed, 14., theme::MUTED)),
        Status::Approval => filled(theme::WARNING, Mark::StatusShield),
        Status::Input => filled(theme::INDIGO, Mark::StatusHelp),
        Status::Action => filled(theme::INDIGO, Mark::StatusUserAlert),
        Status::GuestRequest => filled(theme::VIOLET, Mark::StatusUser),
        Status::Limited => filled(theme::WARNING, Mark::StatusAlert),
        Status::Failed => filled(theme::ERROR, Mark::StatusAlert),
        Status::Woke => filled(theme::LINK, Mark::StatusAlarm),
        Status::Done => filled(theme::SUCCESS, Mark::StatusCheck),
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
pub fn outline_button(id: impl Into<ElementId>, label: &'static str) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(24.))
        .px(px(7.))
        .rounded(px(8.))
        .border_1()
        .border_color(fade(theme::WHITE, 0.11))
        .bg(fade(theme::WHITE, 0.03))
        .hover(|style| style.bg(fade(theme::WHITE, 0.06)))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme::FOREGROUND)
        .child(label)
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
