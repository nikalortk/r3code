//! The page that a new thread begins on.

use std::sync::Arc;

use gpui::{
    Div, FontWeight, InteractiveElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    px,
};
use r3code_core::model::Project;

use crate::{
    assets::{Icon, icon},
    composer::{OnPress, Press},
    header,
    text::{Spaced, Type},
    theme::{Fonts, theme},
    ui,
};

const SPACING: f32 = -0.75;
/// The project's name when it has a line of its own, with the space above.
const NAME: f32 = 32.;

/// The room above the box.
const LIFT: f32 = 84.;

/// Where a new thread will work.
pub enum Place<'a> {
    /// The projects are not known yet.
    Unknown,
    /// There are no projects, but maybe threads can do without one.
    Nowhere {
        has_scratch: bool,
    },
    /// Nothing says which project it could be.
    Undecided,
    Project(&'a Arc<Project>),
    /// Without any project.
    Scratch,
}

/// What a new thread starts with, besides its model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Settings {
    /// `None` for folders without git, where there is only one way to work.
    pub folder: Option<(Icon, SharedString)>,
    pub branch: Option<SharedString>,
    pub access: Option<(Icon, SharedString)>,
}

/// Where the box begins in a window of this height. `has_name` is for a project's name that has
/// a line of its own.
fn top(height: f32, has_name: bool) -> f32 {
    let lift = LIFT + if has_name { NAME } else { 0. };
    header::HEIGHT + ((height - header::HEIGHT - 160.) / 2.).max(lift + 16.)
}

/// Returns the page, and where its box begins in the window.
pub fn landing(
    width: f32,
    place: &Place,
    composer: Div,
    settings: Settings,
    on_press: &OnPress,
    window: &Window,
    fonts: &Fonts,
) -> (Div, f32) {
    let viewport = window.viewport_size();
    let look = Type { size: 30., line_height: 36., weight: FontWeight::NORMAL, color: theme().foreground };
    let project = if let Place::Project(project) = place { Some(*project) } else { None };
    let press = |press: Press| {
        let on_press = on_press.clone();
        move |_: &gpui::ClickEvent, window: &mut Window, cx: &mut gpui::App| on_press(&press, window, cx)
    };
    let heading = |text: &str| Spaced::new(text, look, SPACING, window, fonts);
    let whole = project.map(|project| heading(&format!("What should we build in {}?", project.title)));
    let whole = whole.filter(|heading| heading.width() <= width && viewport.width >= px(1024.));
    let name = project.filter(|_| whole.is_none());
    let top = top(viewport.height.into(), name.is_some());
    let short = if matches!(place, Place::Scratch | Place::Nowhere { .. }) {
        "What should we work on?"
    } else {
        "What should we build?"
    };
    let without = ("or start without a project", Press::NoProject);
    let choices = match place {
        Place::Unknown => Vec::new(),
        Place::Nowhere { has_scratch } => {
            [("Add a project", Press::AddProject)].into_iter().chain(has_scratch.then_some(without)).collect()
        }
        Place::Project(_) => vec![without],
        Place::Undecided | Place::Scratch => vec![("Choose a project", Press::Project)],
    };
    let whose = if matches!(place, Place::Nowhere { .. }) { Press::AddProject } else { Press::Project };
    let page = div()
        .absolute()
        .top(px(top - LIFT - if name.is_some() { NAME } else { 0. }))
        .flex()
        .flex_col()
        .items_center()
        .w(px(width))
        .child(
            div()
                .id("choose-project")
                .cursor_pointer()
                .on_click(press(whose))
                .child(whole.unwrap_or_else(|| heading(short)).show()),
        )
        .children(name.map(|project| {
            let name = ui::cut_off(ui::shared(&project.title));
            name.max_w_full().h(px(NAME)).pt(px(8.)).text_size(px(16.)).line_height(px(24.))
        }))
        .child(
            div()
                .flex()
                .gap(px(4.))
                .mt(px(10.))
                .h(px(20.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(theme().muted)
                .children(choices.into_iter().map(|(label, chosen)| {
                    div()
                        .id(label)
                        .cursor_pointer()
                        .hover(|style| style.text_color(theme().foreground))
                        .on_click(press(chosen))
                        .child(label)
                })),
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
                .text_color(theme().muted)
                .children(settings.folder.map(|(symbol, label)| setting(symbol, label)))
                .child(div().flex_1())
                .children(settings.branch.map(|label| setting(Icon::GitBranch, label).flex_shrink(1.).min_w_0()))
                .children(settings.access.map(|(symbol, label)| setting(symbol, label))),
        );
    (page, top)
}

fn setting(symbol: Icon, label: SharedString) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .child(icon(symbol, 12., theme().muted).flex_none())
        .child(ui::cut_off(label))
}
