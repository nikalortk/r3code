//! What dialogs with a field and a list below it have in common. T3 Code's command palette looks
//! like this.

use gpui::{
    BoxShadow, Div, Entity, FontWeight, InteractiveElement, ParentElement, SharedString, Stateful, Styled, Window, div,
    point, prelude::FluentBuilder, px,
};

use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    theme::{fade, theme},
    ui,
};

const WIDTH: f32 = 576.;
const HIGHEST: f32 = 420.;
/// The field above the list, and what the keys do below it.
pub const FIELD: f32 = 46.;
pub const FOOTER: f32 = 42.;
/// A row with one line.
pub const ROW: f32 = 32.;
pub const CONTROL: &str = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };

/// How high a dialog can get in this window.
pub fn highest(window: &Window) -> f32 {
    HIGHEST.min(f32::from(window.viewport_size().height) * 0.8)
}

/// The dialog itself, which the rest goes into.
pub fn dialog(window: &Window) -> Div {
    div()
        .flex()
        .flex_col()
        .w(px(WIDTH))
        .max_w(window.viewport_size().width - px(32.))
        .max_h(px(highest(window)))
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
}

/// Everything behind a dialog, with the dialog in its place.
pub fn backdrop(window: &Window) -> Div {
    let height = f32::from(window.viewport_size().height);
    let top = (height * 0.25).min(height * 0.9 - HIGHEST).max(height * 0.1);
    div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .justify_center()
        .items_start()
        .pt(px(top))
        .bg(fade(theme().background, 0.64))
}

pub fn back_button() -> Stateful<Div> {
    ui::icon_button("back", Icon::ArrowLeft, 32., 16., theme().muted).cursor_pointer()
}

/// The field at the top, after the button that leads back.
pub fn field(back: Stateful<Div>, editor: &Entity<Editor>, is_empty: bool, hint: SharedString) -> Div {
    const LINE: f32 = 22.75;
    let input = div()
        .relative()
        .flex_1()
        .min_w_0()
        .h(px(34.))
        .pt(px((34. - LINE) / 2. - editor::EDGE))
        .line_height(px(LINE))
        .when(is_empty, |field| {
            let place = div().absolute().left(px(editor::EDGE)).top(px((34. - LINE) / 2.));
            field.child(place.text_color(theme().muted).child(hint))
        })
        .child(editor.clone());
    div().flex().flex_none().items_center().px(px(8.)).py(px(6.)).child(back).child(input)
}

/// What a part of the list is about.
pub fn label(text: impl Into<SharedString>) -> Div {
    div()
        .flex_none()
        .px(px(16.))
        .pt(px(14.))
        .pb(px(6.))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .child(text.into())
}

/// One line of the list.
pub fn row(is_active: bool) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .min_h(px(28.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(theme().round(8.)))
        .line_height(px(20.))
        .when(is_active, |row| row.bg(fade(theme().foreground, 0.08)))
}

/// What a row is about, below its title.
pub fn about(text: impl Into<SharedString>) -> Div {
    ui::cut_off(text).text_size(px(12.)).line_height(px(16.)).text_color(fade(theme().muted, 0.7))
}

/// Says why there is nothing in the list.
pub fn note(text: impl Into<SharedString>) -> Div {
    div()
        .py(px(40.))
        .px(px(16.))
        .flex()
        .justify_center()
        .line_height(px(20.))
        .text_color(theme().muted)
        .child(text.into())
}

pub fn keycap(key: SharedString) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(20.))
        .min_w(px(20.))
        .px(px(4.))
        .rounded(px(theme().round(4.)))
        .bg(fade(theme().foreground, 0.07))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .child(key)
}

/// Says what the keys do. `enter` is for what Enter does, unless the field says so itself.
pub fn footer(enter: Option<&'static str>) -> Div {
    let key = |key: &'static str| keycap(key.into()).bg(fade(theme().foreground, 0.08)).text_color(theme().foreground);
    let arrow =
        |symbol| keycap("".into()).bg(fade(theme().foreground, 0.08)).child(icon(symbol, 12., theme().foreground));
    let hint = |keys: Vec<Div>, label: &'static str| {
        div().flex().flex_none().items_center().gap(px(6.)).child(div().flex().gap(px(4.)).children(keys)).child(label)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .px(px(16.))
        .py(px(10.))
        .gap(px(12.))
        .border_t_1()
        .border_color(fade(theme().foreground, 0.07))
        .bg(fade(theme().foreground, 0.025))
        .rounded_b(px(theme().round(15.)))
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .child(hint(vec![arrow(Icon::ArrowUp), arrow(Icon::ArrowDown)], "Navigate"))
        .children(enter.map(|label| hint(vec![key("Enter")], label)))
        .child(hint(vec![key("Backspace")], "Back"))
        .child(hint(vec![key("Esc")], "Back"))
}
