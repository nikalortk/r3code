//! Small elements that the tabs of a pull request have in common.

use gpui::{
    AnyElement, App, BoxShadow, ClickEvent, Div, ElementId, FontWeight, Hsla, InteractiveElement, MouseButton,
    ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, point,
    prelude::FluentBuilder, px, transparent_black,
};
use r3code_core::{
    model::PullRequestState,
    pull_request::{
        model::{Actor, CheckStatus, Detail, Label},
        status::Overall,
    },
    theme::css::Part,
    time::{Ts, relative},
};

use crate::{
    assets::{Icon, icon},
    theme::{BLACK, Fonts, WHITE, fade, hex, theme},
    ui::{self, grouped},
};

/// Between the page's edges and what it shows.
pub const INSET: f32 = 16.;
/// Of someone's picture next to their name.
pub const AVATAR: f32 = 16.;

/// The icon and the color of its state.
pub fn state_look(detail: &Detail) -> (Icon, Hsla) {
    match detail.state {
        PullRequestState::Merged => (Icon::GitMerge, theme().pull_request_merged),
        PullRequestState::Closed => (Icon::PullRequestClosed, theme().pull_request_closed),
        _ if detail.is_draft => (Icon::PullRequestDraft, theme().muted),
        _ => (Icon::PullRequest, theme().pull_request_open),
    }
}

pub fn overall_look(overall: Overall) -> (Icon, Hsla) {
    match overall {
        Overall::None => (Icon::CircleDashed, theme().muted),
        Overall::Pending => (Icon::CircleDot, theme().warning),
        Overall::Failing => (Icon::CircleX, theme().error),
        Overall::Passing => (Icon::CircleCheck, theme().success),
    }
}

/// The icon, the color and the name of a check's state.
pub fn check_look(status: CheckStatus) -> (Icon, Hsla, &'static str) {
    match status {
        CheckStatus::Pending => (Icon::CircleDot, theme().warning, "Running"),
        CheckStatus::ActionRequired => (Icon::CircleAlert, theme().warning, "Awaiting action"),
        CheckStatus::Success => (Icon::CircleCheck, theme().success, "Passed"),
        CheckStatus::Failure => (Icon::CircleX, theme().error, "Failed"),
        CheckStatus::Cancelled => (Icon::OctagonX, theme().error, "Cancelled"),
        CheckStatus::Skipped => (Icon::CircleSlash, theme().muted, "Skipped"),
        CheckStatus::Neutral | CheckStatus::Unknown => (Icon::CircleDashed, theme().muted, "Neutral"),
    }
}

/// "5m ago".
pub fn ago(at: Ts) -> SharedString {
    relative(at, Ts::now()).into()
}

/// "1 comment" or "3 comments".
pub fn counted(count: usize, one: &str) -> SharedString {
    format!("{} {one}{}", grouped(count as u64), if count == 1 { "" } else { "s" }).into()
}

pub fn login(actor: Option<&Actor>) -> SharedString {
    actor.map_or_else(|| "ghost".into(), |actor| ui::shared(&actor.login))
}

/// The first letter of someone's name, in the place of their picture.
pub fn avatar(actor: Option<&Actor>, size: f32) -> Div {
    let letter: String = login(actor).chars().next().into_iter().flat_map(char::to_uppercase).collect();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(theme().circle(size)))
        .bg(theme().accent_on_background)
        .text_size(px((size * 0.5).max(9.)))
        .line_height(px(size))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .child(letter)
}

/// Someone's picture and name.
pub fn person(actor: Option<&Actor>) -> Div {
    div()
        .flex()
        .min_w_0()
        .items_center()
        .gap(px(6.))
        .child(avatar(actor, AVATAR))
        .child(ui::cut_off(login(actor)).font_weight(FontWeight::MEDIUM).text_color(theme().foreground))
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div().text_color(theme().muted).child(text.into())
}

/// Between two things that say something about the same.
pub fn dot() -> Div {
    div().flex_none().text_color(fade(theme().muted, 0.5)).child("·")
}

/// Small text in a frame of its color.
pub fn badge(text: impl Into<SharedString>, color: Hsla) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(18.))
        .px(px(5.))
        .rounded(px(theme().round(5.)))
        .bg(fade(color, 0.1))
        .text_size(px(11.))
        .line_height(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(text.into())
}

/// A label in the color that the repository gave it.
pub fn label(label: &Label) -> Div {
    let color = u32::from_str_radix(label.color.trim_start_matches('#'), 16).map_or(theme().muted, hex);
    // Hosts choose these for dark text on them, so they have to become readable themselves.
    let text =
        if theme().is_dark { Hsla { l: color.l.max(0.7), ..color } } else { Hsla { l: color.l.min(0.38), ..color } };
    div()
        .flex()
        .min_w_0()
        .items_center()
        .h(px(20.))
        .max_w(px(192.))
        .px(px(7.))
        .rounded(px(theme().circle(20.)))
        .border_1()
        .border_color(fade(color, 0.35))
        .bg(fade(color, 0.12))
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text)
        .child(ui::cut_off(ui::shared(&label.name)))
}

/// "+12 −3", in the font for code.
pub fn lines(additions: u64, deletions: u64, size: f32, fonts: &Fonts) -> Div {
    let count = |sign: char, count: u64, color| {
        div().text_color(if count > 0 { color } else { theme().muted }).child(format!("{sign}{}", grouped(count)))
    };
    div()
        .flex()
        .flex_none()
        .gap(px(6.))
        .font_family(fonts.code.clone())
        .text_size(px(size))
        .child(count('+', additions, theme().success))
        .child(count('−', deletions, theme().error))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Without anything around it, before the pointer is on it.
    Quiet,
    Outline,
    Primary,
    Danger,
}

/// A small button with an icon, a word, or both.
pub fn button(
    id: impl Into<ElementId>,
    symbol: Option<Icon>,
    label: impl Into<SharedString>,
    tone: Tone,
) -> Stateful<Div> {
    let label = label.into();
    let (color, symbol_color) = match tone {
        Tone::Quiet => (theme().muted, theme().muted),
        Tone::Outline => (theme().foreground, theme().muted),
        Tone::Primary => (theme().primary_text, theme().primary_text),
        Tone::Danger => (theme().error, theme().error),
    };
    let (back, edge, hover) = match tone {
        Tone::Quiet => (transparent_black(), transparent_black(), theme().accent),
        Tone::Outline => (theme().button, theme().button_edge, theme().button_hover),
        Tone::Primary => (theme().primary, theme().primary, fade(theme().primary, 0.9)),
        Tone::Danger => (theme().button, fade(theme().danger, 0.32), fade(theme().danger, 0.08)),
    };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(5.))
        .h(px(24.))
        .px(px(7.))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .border_1()
        .border_color(edge)
        .bg(back)
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(color)
        .hover(move |style| style.bg(hover))
        .children(symbol.map(|symbol| icon(symbol, 14., symbol_color).flex_none()))
        .when(!label.is_empty(), |button| button.child(label))
}

/// Lets a button work, or shows that it can't now.
pub fn live(
    button: Stateful<Div>,
    is_enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    if !is_enabled {
        return button.opacity(0.5);
    }
    button.cursor_pointer().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(on_click)
}

/// A few choices next to each other, one of which is on.
pub fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, SharedString)],
    current: T,
    pick: impl Fn(T, &mut Window, &mut App) + Clone + 'static,
) -> Div {
    let items = options.iter().enumerate().map(|(index, (value, label))| {
        let (value, is_on, pick) = (*value, *value == current, pick.clone());
        div()
            .id((id, index))
            .flex()
            .flex_none()
            .items_center()
            .h(px(24.))
            .px(px(10.))
            .rounded(px(theme().round(6.)))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .cursor_pointer()
            .text_color(if is_on { theme().foreground } else { theme().muted })
            .when(is_on, |item| {
                item.bg(theme().segment_on).when(!theme().is_dark, |item| item.shadow(vec![shadow(0.1, 1., 2.)]))
            })
            .when(!is_on, |item| item.hover(|style| style.bg(theme().segment_hover).text_color(theme().foreground)))
            .on_click(move |_, window, cx| pick(value, window, cx))
            .child(label.clone())
    });
    div().flex().flex_none().gap(px(2.)).p(px(2.)).rounded(px(theme().round(8.))).bg(theme().segments).children(items)
}

fn shadow(opacity: f32, below: f32, blur: f32) -> BoxShadow {
    BoxShadow {
        color: fade(BLACK, opacity),
        offset: point(px(0.), px(below)),
        blur_radius: px(blur),
        spread_radius: px(0.),
        inset: false,
    }
}

/// What lies over the page. Nothing behind it gets the pointer.
pub fn popover(width: f32) -> Div {
    div()
        .w(px(width))
        .rounded(px(theme().round(12.)))
        .border_1()
        .border_color(theme().popover_edge)
        .bg(theme().popover)
        .shadow(vec![BoxShadow { color: theme().dialog_shadow, ..shadow(0., 8., 24.) }])
        .occlude()
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
}

/// A box that tells of something, with an icon in front of it.
pub fn alert(is_problem: bool, title: Option<SharedString>, text: SharedString, buttons: Vec<AnyElement>) -> Div {
    let (back, edge, symbol, color) = if is_problem {
        (theme().problem, theme().problem_edge, Icon::CircleAlert, theme().error)
    } else {
        (theme().warning_surface, theme().warning_edge, Icon::TriangleAlert, theme().warning_icon)
    };
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(8.))
        .rounded(px(theme().round(8.)))
        .border_1()
        .border_color(edge)
        .bg(back)
        .child(icon(symbol, 14., color).flex_none())
        .child(
            div()
                .flex_1()
                .min_w_0()
                .children(title.map(|title| div().font_weight(FontWeight::MEDIUM).child(title)))
                .child(text),
        )
        .children(buttons)
}

/// The number on a round button.
pub fn bubble(count: usize) -> Div {
    div()
        .absolute()
        .top(px(-4.))
        .right(px(-4.))
        .flex()
        .items_center()
        .justify_center()
        .h(px(14.))
        .min_w(px(14.))
        .px(px(4.))
        .rounded(px(theme().circle(14.)))
        .bg(theme().link)
        .text_size(px(10.))
        .line_height(px(14.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(WHITE)
        .child(SharedString::from(count.to_string()))
}

/// A box that is checked or not.
pub fn checkbox(is_checked: bool) -> Div {
    let edge = if is_checked { theme().primary } else { theme().checkbox_line };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(14.))
        .rounded(px(theme().round(4.)))
        .border_1()
        .border_color(edge)
        .when(is_checked, |tick| tick.bg(theme().primary).child(icon(Icon::Check, 12., theme().primary_text)))
}

/// Stands in for a pull request that is on its way.
pub fn skeleton(width: f32) -> Div {
    let width = (width - 2. * INSET).max(0.);
    let block = |part: f32, height: f32| {
        div()
            .flex_none()
            .w(px(width * part))
            .h(px(height))
            .rounded(px(theme().round(6.)))
            .bg(fade(theme().foreground, 0.06))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(INSET))
        .child(block(0.3, 12.))
        .child(block(0.7, 20.))
        .child(block(0.5, 12.))
        .child(block(1., 1.))
        .child(block(0.35, 24.))
        .child(block(1., 88.))
        .child(block(1., 120.))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_agree_with_their_words() {
        assert_eq!([0, 1, 1200].map(|count| counted(count, "file")), ["0 files", "1 file", "1,200 files"]);
    }

    #[test]
    fn people_without_an_account_are_ghosts() {
        assert_eq!(login(None), "ghost");
        assert_eq!(login(Some(&Actor { login: "mona".into(), is_bot: false })), "mona");
    }
}
