//! The bar above a thread, with its project and title.

use std::sync::Arc;

use gpui::{
    App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use r3code_core::{model::Project, theme::css::Part};

use crate::{
    assets::Icon,
    images::Images,
    theme::{styled, theme},
    ui,
};

pub const HEIGHT: f32 = 52.;

/// `left` is where the project begins. `has_details` is for a window with the details card in it.
pub fn header(
    project: Option<&Arc<Project>>,
    title: SharedString,
    left: f32,
    has_details: bool,
    images: &Entity<Images>,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    let button = |id, symbol| {
        let hover = theme().header_button_hover;
        ui::icon_button_on(id, symbol, 28., 16., theme().header_icon, hover).bg(theme().header_button)
    };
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
        .child(
            div()
                .flex()
                .flex_none()
                .gap(px(4.))
                .child(
                    button("details", Icon::SquareMenu)
                        .when(has_details, |button| button.bg(theme().header_button_hover)),
                )
                .child(button("bottom-panel", Icon::PanelBottom))
                .child(button("right-panel", Icon::PanelRight)),
        )
}
