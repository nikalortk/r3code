//! The bar above a thread, with its project and title.

use std::sync::Arc;

use gpui::{
    App, Entity, InteractiveElement, IntoElement, MouseButton, ParentElement, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use r3code_core::model::Project;

use crate::{
    assets::Icon,
    images::Images,
    theme::{self, fade},
    ui,
};

pub const HEIGHT: f32 = 52.;

/// `has_details` is for a window with the details card in it.
pub fn header(
    project: Option<&Arc<Project>>,
    title: SharedString,
    has_details: bool,
    images: &Entity<Images>,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement {
    let button = |id, symbol| ui::icon_button(id, symbol, 28., 16., fade(theme::FOREGROUND, 0.8));
    div()
        .flex()
        .flex_none()
        .items_center()
        .w_full()
        .h(px(HEIGHT))
        .pl(px(20.))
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
                    .text_color(theme::MUTED)
                    .child(ui::project_icon(project, 14., false, images, window, cx))
                    .child(ui::shared(&project.title)),
            )
            .child(div().text_color(theme::MUTED).child("/"))
        })
        .child(ui::cut_off(title).flex_1().text_color(theme::FOREGROUND))
        .child(
            div()
                .flex()
                .flex_none()
                .gap(px(4.))
                .child(
                    button("details", Icon::SquareMenu).when(has_details, |button| button.bg(fade(theme::WHITE, 0.04))),
                )
                .child(button("bottom-panel", Icon::PanelBottom))
                .child(button("right-panel", Icon::PanelRight)),
        )
}
