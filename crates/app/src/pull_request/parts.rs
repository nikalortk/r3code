//! Small elements that the tabs of a pull request have in common.

use std::{cell::Cell, rc::Rc, time::Duration};

use gpui::{
    Animation, AnimationExt, AnyElement, App, Bounds, BoxShadow, ClickEvent, Div, ElementId, FontWeight, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Rgba, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Svg, Transformation, Window, canvas, div, point, prelude::FluentBuilder, px,
    radians, transparent_black,
};
use r3code_core::{
    model::PullRequestState,
    pull_request::{
        model::{Actor, Check, CheckStatus, Detail, Label},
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
        Overall::None => (Icon::CircleDot, theme().muted),
        Overall::Pending => (Icon::CircleDot, theme().warning),
        Overall::Failing => (Icon::CircleX, theme().error),
        Overall::Passing => (Icon::CircleCheck, theme().success),
    }
}

/// The icon, the color and the name of a check's state.
pub fn check_look(check: &Check) -> (Icon, Hsla, &'static str) {
    let quiet = fade(theme().muted, 0.7);
    match check.status {
        CheckStatus::Pending => (Icon::LoaderCircle, theme().warning, "Running"),
        CheckStatus::ActionRequired if check.is_workflow_approval() => {
            (Icon::CircleAlert, theme().warning, "Awaiting approval")
        }
        CheckStatus::ActionRequired => (Icon::CircleAlert, theme().warning, "Awaiting action"),
        CheckStatus::Success => (Icon::CircleCheck, theme().success, "Passed"),
        CheckStatus::Failure => (Icon::CircleX, theme().error, "Failed"),
        CheckStatus::Cancelled => (Icon::OctagonX, quiet, "Cancelled"),
        CheckStatus::Skipped => (Icon::CircleSlash, quiet, "Skipped"),
        CheckStatus::Neutral | CheckStatus::Unknown => (Icon::CircleDashed, quiet, "Neutral"),
    }
}

/// The icon of a check. It turns while the check runs.
pub fn check_icon(check: &Check) -> AnyElement {
    let (symbol, color, _) = check_look(check);
    let symbol = icon(symbol, 14., color).flex_none();
    if check.status != CheckStatus::Pending {
        return symbol.into_any_element();
    }
    let turn = Animation::new(Duration::from_secs(1)).repeat();
    let turned = |symbol: Svg, part: f32| {
        symbol.with_transformation(Transformation::rotate(radians(part * std::f32::consts::TAU)))
    };
    symbol.with_animation(SharedString::from(format!("running-{}", check.name)), turn, turned).into_any_element()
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
pub fn letter(actor: Option<&Actor>, size: f32) -> Div {
    let letter: String = login(actor).chars().next().into_iter().flat_map(char::to_uppercase).collect();
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(size))
        .rounded(px(theme().circle(size)))
        .bg(theme().accent_on_background)
        .text_size(px(10.))
        .line_height(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .child(letter)
}

pub fn muted(text: impl Into<SharedString>) -> Div {
    div().text_color(theme().muted).child(text.into())
}

/// Between two things that say something about the same.
pub fn dot() -> Div {
    div().flex_none().text_color(fade(theme().muted, 0.5)).child("·")
}

/// Small text in its color, for what a review decided.
pub fn badge(symbol: Option<Icon>, text: impl Into<SharedString>, color: Option<Hsla>) -> Div {
    let back = if theme().is_dark { 0.16 } else { 0.08 };
    let shown = color.unwrap_or(theme().foreground);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(16.))
        .px(px(3.))
        .rounded(px(theme().round(4.)))
        .border_1()
        .border_color(if color.is_some() { transparent_black() } else { theme().button_edge })
        .when_some(color, |badge, color| badge.bg(fade(color, back)))
        .text_size(px(10.))
        .line_height(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(shown)
        .children(symbol.map(|symbol| icon(symbol, 12., shown).flex_none()))
        .child(text.into())
}

/// Something like a button that only says something.
pub fn state_badge(symbol: Icon, color: Hsla, word: SharedString) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .px(px(7.))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .border_1()
        .border_color(theme().button_edge)
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(icon(symbol, 14., color).flex_none())
        .when(!word.is_empty(), |badge| badge.child(word))
}

fn mixed(one: Hsla, part: f32, other: Hsla) -> Hsla {
    let (one, other) = (Rgba::from(one), Rgba::from(other));
    let mix = |one: f32, other: f32| one * part + other * (1. - part);
    Rgba { r: mix(one.r, other.r), g: mix(one.g, other.g), b: mix(one.b, other.b), a: 1. }.into()
}

/// A label in the color that the repository gave it.
pub fn label(id: impl Into<ElementId>, label: &Label) -> Stateful<Div> {
    let color = u32::from_str_radix(label.color.trim_start_matches('#'), 16).ok().filter(|_| !label.color.is_empty());
    let (back, text) = match color.map(hex) {
        Some(color) => {
            let (back, part) = if theme().is_dark { (0.12, 0.45) } else { (0.08, 0.3) };
            (fade(color, back), mixed(color, part, theme().foreground))
        }
        None => (theme().accent_on_background, theme().foreground),
    };
    let chip = div()
        .id(id)
        .flex()
        .min_w_0()
        .items_center()
        .h(px(18.))
        .max_w(px(192.))
        .px(px(4.))
        .rounded(px(theme().round(4.)))
        .bg(back)
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(text)
        .child(ui::cut_off(ui::shared(&label.name)));
    match label.description.as_ref().filter(|text| !text.is_empty()) {
        Some(text) => ui::tipped(chip, ui::shared(text)),
        None => chip,
    }
}

/// "+12 -3", in the font for code. Nothing without any lines.
pub fn lines(additions: u64, deletions: u64, size: f32, fonts: &Fonts) -> Div {
    let count = |sign: char, count: u64, color| div().text_color(color).child(format!("{sign}{}", grouped(count)));
    let row = div().flex().flex_none().gap(px(4.)).font_family(fonts.code.clone()).text_size(px(size));
    if additions + deletions == 0 {
        return row;
    }
    row.child(count('+', additions, theme().success)).child(count('-', deletions, theme().error))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Without anything around it, before the pointer is on it.
    Ghost,
    /// The same, and its words are muted, too.
    Quiet,
    Outline,
    Primary,
    /// Like [`Tone::Outline`], with words that warn.
    Danger,
    Warning,
}

/// A small button with an icon, a word, or both.
pub fn button(
    id: impl Into<ElementId>,
    symbol: Option<Icon>,
    label: impl Into<SharedString>,
    tone: Tone,
) -> Stateful<Div> {
    small_button(id, symbol, label, tone, 14.)
}

/// The same with an icon of some size.
pub fn small_button(
    id: impl Into<ElementId>,
    symbol: Option<Icon>,
    label: impl Into<SharedString>,
    tone: Tone,
    symbol_size: f32,
) -> Stateful<Div> {
    let label = label.into();
    let (color, symbol_color) = match tone {
        Tone::Quiet => (theme().muted, theme().muted),
        Tone::Ghost | Tone::Outline => (theme().foreground, theme().muted),
        Tone::Primary => (theme().primary_text, theme().primary_text),
        Tone::Danger => (theme().error, theme().error),
        Tone::Warning => (theme().warning_icon, theme().warning_icon),
    };
    let (back, edge, hover) = match tone {
        Tone::Ghost | Tone::Quiet => (transparent_black(), transparent_black(), theme().accent),
        Tone::Outline => (theme().button, theme().button_edge, theme().button_hover),
        Tone::Primary => (theme().primary, theme().primary, fade(theme().primary, 0.9)),
        Tone::Danger => (theme().button, theme().button_edge, fade(theme().danger, 0.04)),
        Tone::Warning => (theme().warning_surface, theme().warning_edge, fade(theme().warning_icon, 0.08)),
    };
    let hover_edge = if tone == Tone::Danger { fade(theme().danger, 0.32) } else { edge };
    let hover_color = if tone == Tone::Quiet { theme().foreground } else { color };
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .gap(px(6.))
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
        .hover(move |style| style.bg(hover).border_color(hover_edge).text_color(hover_color))
        .children(symbol.map(|symbol| icon(symbol, symbol_size, symbol_color).flex_none().mx(px(-2.))))
        .when(!label.is_empty(), |button| button.child(label))
}

/// Lets a button work, or shows that it can't now.
pub fn live(
    button: Stateful<Div>,
    is_enabled: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    if !is_enabled {
        return button.opacity(0.64);
    }
    button.cursor_pointer().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(on_click)
}

/// A button that something opens next to, which has to know where the button is.
pub fn opener(button: Stateful<Div>, open: impl Fn(&Bounds<Pixels>, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    let place = Rc::new(Cell::new(Bounds::default()));
    let measured = place.clone();
    let measure = canvas(move |bounds, _, _| measured.set(bounds), |_, (), _, _| {});
    live(button.relative().child(measure.absolute().inset_0()), true, move |_, window, cx| {
        open(&place.get(), window, cx);
    })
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
    fn colors_mix_by_their_parts() {
        let gray = Rgba::from(mixed(WHITE, 0.25, BLACK));
        assert!((gray.r - 0.25).abs() < 0.01 && (gray.b - 0.25).abs() < 0.01);
    }

    #[test]
    fn people_without_an_account_are_ghosts() {
        assert_eq!(login(None), "ghost");
        assert_eq!(login(Some(&Actor { login: "mona".into(), ..Actor::default() })), "mona");
    }
}
