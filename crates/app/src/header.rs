//! The bar above a thread, with its project and title.

use std::sync::Arc;

use gpui::{
    App, Div, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::{model::Project, terminal::panels::Side, theme::css::Part};

use crate::{
    assets::{Icon, icon},
    images::Images,
    panes::{Act, OnAct, on_click},
    theme::{styled, theme},
    ui,
};

pub const HEIGHT: f32 = 52.;

/// The buttons that open what is around a thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Toggles {
    /// Without a folder there is nowhere for a terminal to start.
    pub is_enabled: bool,
    pub is_drawer_open: bool,
    pub is_panel_open: bool,
}

impl Toggles {
    /// Where there is nothing to open.
    pub const DISABLED: Self = Self { is_enabled: false, is_drawer_open: false, is_panel_open: false };

    pub fn show(self, on_act: &OnAct) -> [Stateful<Div>; 2] {
        let sides = [
            ("bottom-panel", Icon::PanelBottom, Side::Drawer, self.is_drawer_open),
            ("right-panel", Icon::PanelRight, Side::Panel, self.is_panel_open),
        ];
        sides.map(|(id, symbol, side, is_open)| {
            if !self.is_enabled {
                return still_button(id, symbol).opacity(0.5);
            }
            button(id, symbol)
                .when(is_open, |button| button.bg(theme().header_button_hover))
                .on_click(on_click(on_act, Act::Toggle(side)))
        })
    }
}

/// A button in the bar.
pub fn button(id: &'static str, symbol: Icon) -> Stateful<Div> {
    still_button(id, symbol).hover(|style| style.bg(theme().header_button_hover))
}

/// The same without an answer to the pointer. The bar itself would move the window.
fn still_button(id: &'static str, symbol: Icon) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(28.))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .bg(theme().header_button)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(icon(symbol, 16., theme().header_icon))
}

/// The button for the details card. `has_card` is for a window with the card in it.
pub fn details_button(has_card: bool) -> Stateful<Div> {
    button("details", Icon::SquareMenu).when(has_card, |button| button.bg(theme().header_button_hover))
}

/// `left` is where the project begins.
pub fn header(
    project: Option<&Arc<Project>>,
    title: SharedString,
    left: f32,
    buttons: impl IntoIterator<Item = Stateful<Div>>,
    images: &Entity<Images>,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    styled(div().bg(theme().header).text_color(theme().header_text), Part::Header)
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(px(HEIGHT))
        .pl(px(left))
        .pr(px(13.))
        .gap(px(12.))
        .text_size(px(14.))
        .line_height(px(20.))
        .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
        .when_some(project, |bar, project| {
            bar.child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme().muted)
                    .child(ui::project_icon(project, 14., false, images, window, cx))
                    .child(ui::shared(&project.title)),
            )
            .child(div().text_color(theme().muted).child("/"))
        })
        .child(ui::cut_off(title).flex_1())
        .child(div().flex().flex_none().gap(px(4.)).children(buttons))
}
