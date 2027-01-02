//! What goes along with a prompt that is being written: small pictures, and a list of everything else.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Entity, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window, div, img, prelude::FluentBuilder, px,
};
use r3code_core::{
    attachment::File,
    client::{Asset, ImageRequest},
    model::Id,
    raster::Fit,
    side_chat::{self, Reference},
};

use crate::{
    assets::{Icon, icon, symbol},
    composer::{OnPress, Press},
    files::file_icon,
    images::{Images, Loaded},
    theme::{BLACK, WHITE, fade, theme},
    thread::{size, space},
    ui,
};

/// The side of a picture.
const SIDE: f32 = 64.;
const RADIUS: f32 = 8.;
const GAP: f32 = 8.;
/// The height of a file in the list.
const LINE: f32 = 28.;
/// More than this scrolls.
const HIGHEST: f32 = 3. * SIDE + 2.5 * GAP;

pub struct Attached {
    pub id: Id,
    pub file: Arc<File>,
    pub progress: Progress,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// On its way to the server.
    Uploading {
        /// Most are there before anyone could read that they are not.
        is_slow: bool,
    },
    Done,
    /// It did not get there, for this reason.
    Failed(SharedString),
}

/// What the files and the references take up in a box of this width.
pub fn height(files: &[Attached], references: usize, width: f32) -> f32 {
    let images = files.iter().filter(|attached| attached.file.is_image()).count();
    let others = files.len() - images + references;
    let in_row = (((width + GAP) / (SIDE + GAP)) as usize).max(1);
    let rows = images.div_ceil(in_row) as f32;
    let pictures = (rows * (SIDE + GAP) - GAP).max(0.);
    let list = others as f32 * LINE;
    let between = if images > 0 && others > 0 { GAP } else { 0. };
    (pictures + between + list).min(HIGHEST)
}

pub fn attachments(
    files: &[Attached],
    references: &[Reference],
    width: f32,
    images: &Entity<Images>,
    on_press: &OnPress,
    window: &Window,
    cx: &mut App,
) -> AnyElement {
    let (pictures, others): (Vec<_>, Vec<_>) = files.iter().partition(|attached| attached.file.is_image());
    let tiles: Vec<_> = pictures
        .into_iter()
        .enumerate()
        .map(|(place, attached)| tile(place, attached, images, on_press, window, cx))
        .collect();
    div()
        .id("attachments")
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(GAP))
        .w(px(width))
        .h(px(height(files, references.len(), width)))
        .overflow_y_scroll()
        .when(!tiles.is_empty(), |all| all.child(div().flex().flex_none().flex_wrap().gap(px(GAP)).children(tiles)))
        .when(!others.is_empty() || !references.is_empty(), |all| {
            let references = references.iter().map(|reference| reference_line(reference, on_press));
            let files = others.into_iter().map(|attached| line(attached, on_press));
            all.child(div().flex_none().children(references).children(files))
        })
        .into_any_element()
}

fn tile(
    place: usize,
    attached: &Attached,
    images: &Entity<Images>,
    on_press: &OnPress,
    window: &Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    let id = &attached.id;
    let request = ImageRequest { asset: Asset::Upload(id.clone()), space: space((SIDE, SIDE), Fit::Cover, window) };
    let picture = match images.update(cx, |images, _| images.get(request)) {
        Loaded::Ready(picture) => Some(
            img(picture.image)
                .size_full()
                .rounded(px(theme().round(RADIUS)))
                .object_fit(ObjectFit::Fill)
                .into_any_element(),
        ),
        Loaded::Pending => None,
        Loaded::Missing => {
            Some(ui::cut_off(attached.file.name.clone()).px(px(4.)).text_size(px(10.)).into_any_element())
        }
    };
    let has_failed = matches!(attached.progress, Progress::Failed(_));
    let is_slow = attached.progress == Progress::Uploading { is_slow: true };
    let button = |id: (&'static str, usize), symbol, size| {
        div()
            .id(id)
            .absolute()
            .flex()
            .items_center()
            .justify_center()
            .size(px(26.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(fade(WHITE, 0.2))
            .bg(fade(BLACK, 0.65))
            .hover(|style| style.bg(fade(BLACK, 0.8)))
            .cursor_pointer()
            // The picture below would open.
            .occlude()
            .child(icon(symbol, size, WHITE))
    };
    div()
        .id(("attached-image", place))
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(SIDE))
        .rounded(px(theme().round(RADIUS)))
        .bg(theme().message)
        .cursor_pointer()
        .on_click(pressed(on_press, Press::Open(id.clone())))
        .children(picture)
        .child(div().absolute().inset_0().rounded(px(theme().round(RADIUS))).border_1().border_color(if has_failed {
            fade(theme().error, 0.7)
        } else {
            fade(theme().border, 0.8)
        }))
        .when(is_slow, |tile| {
            tile.child(
                div()
                    .absolute()
                    .left(px(1.))
                    .right(px(1.))
                    .bottom(px(1.))
                    .flex()
                    .justify_center()
                    .py(px(2.))
                    .rounded_b(px(theme().round(RADIUS - 1.)))
                    .bg(fade(theme().background, 0.85))
                    .text_size(px(10.))
                    .line_height(px(12.))
                    .child("Uploading"),
            )
        })
        .when(has_failed, |tile| {
            let retry = button(("retry-image", place), Icon::RefreshCw, 12.).bottom(px(3.)).left(px(3.));
            tile.child(retry.on_click(pressed(on_press, Press::Retry(id.clone()))))
        })
        .child(
            button(("remove-image", place), Icon::X, 14.)
                .top(px(3.))
                .right(px(3.))
                .on_click(pressed(on_press, Press::Remove(id.clone()))),
        )
}

fn line(attached: &Attached, on_press: &OnPress) -> impl IntoElement + use<> {
    let Attached { id, file, progress } = attached;
    let (picture, color) = file_icon(&file.name);
    let about = match progress {
        Progress::Uploading { is_slow: true } => "Uploading".into(),
        Progress::Failed(reason) => reason.clone(),
        _ => SharedString::from(size(file.bytes.len() as u64)),
    };
    let has_failed = matches!(progress, Progress::Failed(_));
    let button = |name: &str, symbol, size| {
        ui::icon_button(SharedString::from(format!("{name}-{id}")), symbol, 24., size, theme().muted).cursor_pointer()
    };
    div()
        .flex()
        .items_center()
        .h(px(LINE))
        .gap(px(8.))
        .child(symbol(picture, 16., color))
        .child(ui::cut_off(file.name.clone()).flex_shrink(1.))
        .child(ui::cut_off(about).flex_shrink(4.).text_size(px(12.)).text_color(if has_failed {
            theme().error
        } else {
            theme().muted
        }))
        .when(has_failed, |line| {
            line.child(button("retry", Icon::RefreshCw, 12.).on_click(pressed(on_press, Press::Retry(id.clone()))))
        })
        .child(button("remove", Icon::X, 14.).on_click(pressed(on_press, Press::Remove(id.clone()))))
}

fn reference_line(reference: &Reference, on_press: &OnPress) -> impl IntoElement + use<> {
    let Reference { thread, label, .. } = reference;
    let id = SharedString::from(format!("remove-reference-{thread}"));
    let remove = ui::icon_button(id, Icon::X, 24., 14., theme().muted).cursor_pointer();
    div()
        .flex()
        .items_center()
        .h(px(LINE))
        .gap(px(8.))
        .child(icon(Icon::MessagesSquare, 16., theme().muted))
        .child(ui::cut_off(ui::shared(label)).flex_shrink(1.))
        .when(**label != *side_chat::TITLE, |line| {
            line.child(div().flex_none().text_size(px(12.)).text_color(theme().muted).child(side_chat::TITLE))
        })
        .child(remove.on_click(pressed(on_press, Press::RemoveReference(thread.clone()))))
}

fn pressed(on_press: &OnPress, press: Press) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
    let on_press = on_press.clone();
    move |_, window, cx| on_press(&press, window, cx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_make_the_box_taller() {
        let file = |name: &str, bytes: &[u8]| Attached {
            id: name.into(),
            file: File::new(name, bytes.to_vec()).unwrap().into(),
            progress: Progress::Done,
        };
        let png = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        let files = |images: usize, others: usize| -> Vec<Attached> {
            let images = (0..images).map(|_| file("a.png", &png));
            images.chain((0..others).map(|_| file("b.txt", b"b"))).collect()
        };
        // Three pictures fit next to each other here.
        let with_references = |references| height(&files(1, 0), references, 208.);
        assert_eq!([with_references(0), with_references(2)], [64., 128.]);
        let height = |images, others| height(&files(images, others), 0, 208.);
        assert_eq!(height(0, 0), 0.);
        assert_eq!([height(1, 0), height(3, 0), height(4, 0)], [64., 64., 136.]);
        assert_eq!([height(0, 2), height(1, 1)], [56., 100.]);
        assert_eq!(height(50, 50), HIGHEST);
    }
}
