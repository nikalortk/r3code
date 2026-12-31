//! The page that a new thread begins on.

use std::sync::Arc;

use gpui::{Div, FontWeight, ParentElement, Styled, Window, div, prelude::FluentBuilder, px};
use r3code_core::model::Project;

use crate::{
    assets::{Icon, icon},
    header,
    text::{Spaced, Type},
    theme::{self, Fonts},
    ui,
};

const HEADING: Type = Type { size: 30., line_height: 36., weight: FontWeight::NORMAL, color: theme::FOREGROUND };
const SPACING: f32 = -0.75;
/// The project's name when it has a line of its own, with the space above.
const NAME: f32 = 32.;

pub fn landing(width: f32, project: Option<&Arc<Project>>, composer: Div, window: &Window, fonts: &Fonts) -> Div {
    let viewport = window.viewport_size();
    let heading = |text: &str| Spaced::new(text, HEADING, SPACING, window, fonts);
    let whole = project.map(|project| heading(&format!("What should we build in {}?", project.title)));
    let whole = whole.filter(|heading| heading.width() <= width && viewport.width >= px(1024.));
    let name = project.filter(|_| whole.is_none());
    let lift = 84. + if name.is_some() { NAME } else { 0. };
    let top = ((f32::from(viewport.height) - header::HEIGHT - 160.) / 2.).max(lift + 16.);
    div()
        .absolute()
        .top(px(header::HEIGHT + top - lift))
        .flex()
        .flex_col()
        .items_center()
        .w(px(width))
        .child(whole.unwrap_or_else(|| heading("What should we build?")).show())
        .children(name.map(|project| {
            let name = ui::cut_off(ui::shared(&project.title));
            name.max_w_full().h(px(NAME)).pt(px(8.)).text_size(px(16.)).line_height(px(24.))
        }))
        .child(
            div()
                .mt(px(10.))
                .h(px(20.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(theme::MUTED)
                .when(project.is_some(), |line| line.child("or start without a project")),
        )
        .child(composer.mt(px(18.)))
        .child(
            div()
                .flex()
                .items_center()
                .w_full()
                .overflow_hidden()
                .h(px(32.))
                .mt(px(4.))
                .px(px(15.))
                .gap(px(20.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme::MUTED)
                .child(setting(Icon::FolderGit, "New worktree"))
                .child(div().flex_1())
                .child(setting(Icon::GitBranch, "From main (remote)").flex_shrink(1.).min_w_0())
                .child(setting(Icon::ShieldOff, "Full access")),
        )
}

fn setting(symbol: Icon, label: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(icon(symbol, 12., theme::MUTED).flex_none())
        .child(ui::cut_off(label))
}
