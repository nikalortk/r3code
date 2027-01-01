//! What was sent to the agent, by the user or by others.

use std::{rc::Rc, time::Duration};

use gpui::{
    AnyElement, ClipboardItem, Context, Div, FontWeight, InteractiveElement, IntoElement, MouseButton, ObjectFit,
    ParentElement, SharedString, StatefulInteractiveElement, Styled, StyledImage, Window, div, img, linear_color_stop,
    linear_gradient, prelude::FluentBuilder, px, relative,
};
use r3code_core::{
    client::{Asset, ImageRequest},
    model::{Attachment, ItemStatus, TurnItem},
    prompt_link::prompt_link,
    raster::Fit,
    theme::css::Part,
    timeline::{Author, Prompt, Row, RowId, Toggle},
};

use super::{ThreadView, scroll::ScrollBox, small, small_button, space};
use crate::{
    assets::{Icon, icon, log_icon, symbol},
    canvas::{Canvas, CanvasElement, Rect},
    composer,
    document::Setting,
    files::file_icon,
    images::Loaded,
    text::Type,
    theme::{fade, styled, theme},
    ui,
};

/// How much of the column a prompt takes up at most.
const PART: f32 = 0.8;
const PADDING: f32 = 12.;
const RADIUS: f32 = 16.;
const JOINED_RADIUS: f32 = 6.;
/// Prompts from this height on are cut short.
const LONG: f32 = 352.;
const CUT: f32 = 176.;
/// How tall an opened prompt of an agent gets before it scrolls.
const MAX_FOLDED: f32 = 384.;
/// The width of several images together.
const COLLAGE: f32 = 320.;
const GROUP: &str = "prompt";
/// A button shows a check for this long after it copied.
const COPIED: Duration = Duration::from_secs(1);

/// What a button below a prompt puts on the clipboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Copied {
    Text,
    Link,
}

/// How a prompt stands to its neighbours.
#[derive(Clone, Copy)]
pub struct Joins {
    pub previous: bool,
    pub next: bool,
    pub continues_steer: bool,
}

impl ThreadView {
    /// How wide a prompt gets.
    fn prompt_width(&self) -> f32 {
        self.width * PART
    }

    /// The text of a prompt, laid out.
    fn prompt_text(&mut self, row: &Row, prompt: &Prompt, window: &Window, cx: &mut Context<Self>) -> Rc<Canvas> {
        let base = Type { color: theme().message_text, ..Type::body() };
        let setting = Setting { width: self.prompt_width() - 2. * PADDING, base, is_prompt: true };
        self.canvas(&row.id, &prompt.document.blocks, setting, window, cx)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn prompt(
        &mut self,
        index: usize,
        row: &Row,
        prompt: &Prompt,
        item: &TurnItem,
        open: bool,
        joins: Joins,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_folded = prompt.is_folded();
        let has_text = is_folded || !prompt.document.blocks.is_empty();
        let has_media = !prompt.images.is_empty() || !prompt.files.is_empty();
        let mut column = div().id(("prompt", index)).group(GROUP).flex().flex_col().items_end().gap(px(4.));
        if prompt.author == Author::T3Code {
            column = column.child(small("Sent by T3 Code", fade(theme().muted, 0.7)).text_size(px(11.)).mr(px(4.)));
        }
        column = column.children(delivery(prompt, item, joins.continues_steer));
        if !prompt.images.is_empty() {
            let is_last = !has_text && prompt.files.is_empty();
            column = column.child(self.images(row, &prompt.images, is_last, window, cx));
        }
        column = column.children(prompt.files.iter().enumerate().map(|(place, file)| {
            let is_joined = has_text && place + 1 == prompt.files.len();
            file_card(index, place, file, is_joined)
        }));
        if has_text {
            let bubble = styled(div().bg(theme().message).text_color(theme().message_text), Part::Bubble)
                .relative()
                .flex()
                .flex_col()
                .max_w(px(self.prompt_width()))
                .rounded(px(radius()))
                .when(has_media || joins.previous, |bubble| bubble.rounded_tr(px(joined_radius())))
                .when(joins.next, |bubble| bubble.rounded_br(px(joined_radius())));
            let bubble = if is_folded {
                self.folded(bubble, index, row, prompt, open, window, cx)
            } else {
                self.own(bubble, index, row, prompt, open, window, cx)
            };
            // Another prompt follows closely, so the line below goes to the side.
            column = column.child(bubble.when(joins.next, |bubble| {
                let beside = div().absolute().top_0().bottom_0().right(relative(1.)).mr(px(8.)).flex().items_center();
                bubble.child(beside.child(self.actions(index, row, prompt, item, cx)))
            }));
        }
        let shows_actions = !(joins.next && has_text) && (!is_folded || open);
        if shows_actions || prompt.model_switch.is_some() {
            let line = div().flex().items_center().justify_end().gap(px(8.)).pr(px(4.));
            column = column.child(
                line.when(shows_actions, |line| line.child(self.actions(index, row, prompt, item, cx)))
                    .children(prompt.model_switch.as_ref().map(|switch| small(ui::shared(switch), theme().muted))),
            );
        }
        column.into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn own(
        &mut self,
        bubble: Div,
        index: usize,
        row: &Row,
        prompt: &Prompt,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let canvas = self.prompt_text(row, prompt, window, cx);
        let text = CanvasElement::new(canvas.clone()).selectable(self.selectable(&row.id, 0));
        let bubble = bubble.p(px(PADDING));
        if canvas.height < LONG {
            return bubble.child(text);
        }
        let toggle = Toggle::Entry(row.id.owner.clone());
        let button = div()
            .id(("whole-prompt", index))
            .flex()
            .items_center()
            .h(px(24.))
            .px(px(7.))
            .rounded(px(theme().corner(Part::Button, 6.)))
            .cursor_pointer()
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme().muted)
            .hover(|style| style.bg(theme().accent).text_color(theme().foreground))
            .child(if open { "Show less" } else { "Show full message" })
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx)));
        let text = if open {
            div().child(text)
        } else {
            let fade_out = linear_gradient(
                180.,
                linear_color_stop(fade(theme().message, 0.), 0.),
                linear_color_stop(theme().message, 1.),
            );
            // Numbers of lists can stand out on the left.
            let cut = div().relative().h(px(CUT)).ml(px(-PADDING)).pl(px(PADDING)).w(px(PADDING + canvas.width));
            let cut = cut.overflow_hidden();
            cut.child(text).child(div().absolute().left_0().right_0().bottom_0().h(px(28.)).bg(fade_out))
        };
        bubble.child(text).child(div().flex().justify_end().mt(px(6.)).child(button))
    }

    /// One line that opens to the whole text. Agents and schedules write at length, which would
    /// bury what the user wrote.
    #[allow(clippy::too_many_arguments)]
    fn folded(
        &mut self,
        bubble: Div,
        index: usize,
        row: &Row,
        prompt: &Prompt,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (symbol, label) = match &prompt.author {
            Author::Agent(title) => (Icon::MessagesSquare, ui::shared(title)),
            _ => (Icon::CalendarClock, "Automation".into()),
        };
        let toggle = Toggle::Entry(row.id.owner.clone());
        let chevron = if open { Icon::ChevronUp } else { Icon::ChevronDown };
        let line = div()
            .id(("folded-prompt", index))
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(PADDING))
            .py(px(8.))
            .cursor_pointer()
            .line_height(px(20.))
            .child(log_icon(symbol, 16., theme().muted))
            .child(ui::cut_off(label).flex_none().max_w(px(self.prompt_width() / 2.)).text_color(theme().muted))
            .child(ui::cut_off(ui::shared(&prompt.first_line)).flex_1())
            .child(icon(chevron, 14., theme().muted))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx)));
        if !open {
            return bubble.child(line);
        }
        let canvas = self.prompt_text(row, prompt, window, cx);
        let text = ScrollBox::new(self.scroll(&row.id, 0), canvas, MAX_FOLDED - PADDING, false)
            .selectable(self.selectable(&row.id, 0));
        bubble.w(px(self.prompt_width())).child(line).child(div().px(px(PADDING)).pb(px(PADDING)).child(text))
    }

    /// When the prompt was sent, and buttons for it.
    fn actions(&self, index: usize, row: &Row, prompt: &Prompt, item: &TurnItem, cx: &mut Context<Self>) -> Div {
        let button = |copy: Copied, cx: &mut Context<Self>| {
            let (name, symbol) = match copy {
                Copied::Text => ("copy-prompt", Icon::Copy),
                Copied::Link => ("link-prompt", Icon::Link),
            };
            let has_copied = self.copied.as_ref().is_some_and(|(id, last, _)| *id == row.id && *last == copy);
            let (symbol, color) =
                if has_copied { (Icon::Check, theme().primary) } else { (symbol, theme().foreground) };
            let (id, text) = (row.id.clone(), prompt.text.clone());
            small_button((name, index), symbol, color)
                .cursor_pointer()
                // What is selected stays selected.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |this, _, _, cx| this.copy_prompt(&id, &text, copy, cx)))
        };
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .invisible()
            .group_hover(GROUP, |style| style.visible())
            .child(small(self.time(item.created_at()), theme().muted))
            .child(
                div()
                    .flex()
                    .gap(px(2.))
                    .children((!prompt.text.trim().is_empty()).then(|| button(Copied::Text, cx)))
                    .children(prompt.has_link.then(|| button(Copied::Link, cx))),
            )
    }

    fn copy_prompt(&mut self, row: &RowId, text: &str, copy: Copied, cx: &mut Context<Self>) {
        let text = match copy {
            Copied::Text => text.to_owned(),
            Copied::Link => prompt_link(text),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        let reset = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            _ = this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            });
        });
        self.copied = Some((row.clone(), copy, reset));
        cx.notify();
    }

    fn images(
        &mut self,
        row: &Row,
        images: &[Attachment],
        is_last: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let round = radius();
        let corner = if is_last { round } else { joined_radius() };
        if let [image] = images {
            let id = SharedString::from(format!("attachment-{}", image.id));
            let shown = self.lone_image(row, image, corner, window, cx).id(id).cursor_pointer();
            return div().flex_none().child(shown.on_click(Self::opens_attachment(images, 0, cx)));
        }
        let places = collage(images.len());
        let height = places.iter().map(|place| place.y + place.height).fold(0., f32::max);
        let mut frame = div().relative().flex_none().w(px(COLLAGE)).h(px(height));
        for (index, (image, place)) in images.iter().zip(places).enumerate() {
            let (right, bottom) = (place.x + place.width >= COLLAGE, place.y + place.height >= height);
            let radius = |is_corner: bool, radius: f32| if is_corner { radius } else { 0. };
            let corners = [
                radius(place.x == 0. && place.y == 0., round),
                radius(right && place.y == 0., round),
                radius(right && bottom, corner),
                radius(place.x == 0. && bottom, round),
            ];
            let cell = div()
                .id(SharedString::from(format!("attachment-{}", image.id)))
                .absolute()
                .left(px(place.x))
                .top(px(place.y))
                .w(px(place.width))
                .h(px(place.height))
                .cursor_pointer()
                .on_click(Self::opens_attachment(images, index, cx));
            frame =
                frame.child(match self.attachment(row, image, (place.width, place.height), Fit::Cover, window, cx) {
                    Loaded::Ready(picture) => {
                        cell.child(rounded(img(picture.image).size_full().object_fit(ObjectFit::Fill), corners))
                    }
                    Loaded::Pending | Loaded::Missing => rounded(cell.bg(theme().message), corners),
                });
        }
        let edge = rounded(div(), [round, round, corner, round]).absolute().inset_0();
        frame.child(edge.border_1().border_color(theme().picture_edge))
    }

    fn lone_image(
        &mut self,
        row: &Row,
        image: &Attachment,
        corner: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        const MAX_HEIGHT: f32 = 192.;
        const MIN_SIDE: f32 = 24.;
        let corners = [radius(), radius(), corner, radius()];
        let frame = |width: f32, height: f32| {
            rounded(div(), corners)
                .relative()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .w(px(width))
                .h(px(height))
        };
        let edge = rounded(div(), corners).absolute().inset_0().border_1().border_color(theme().picture_edge);
        match self.attachment(row, image, (composer::WIDTH * PART, MAX_HEIGHT), Fit::Contain, window, cx) {
            Loaded::Ready(picture) => {
                let (width, height) = picture.natural;
                let scale = (MAX_HEIGHT / height).min(self.prompt_width() / width).min(1.);
                frame((width * scale).max(MIN_SIDE.min(width)), height * scale)
                    .child(rounded(img(picture.image).size_full().object_fit(ObjectFit::Contain), corners))
                    .child(edge)
            }
            Loaded::Pending => frame(96., MAX_HEIGHT).bg(theme().message).child(edge),
            Loaded::Missing => {
                let name = small(ui::shared(&image.name), fade(theme().muted, 0.7)).text_size(px(11.)).truncate();
                frame(256., MAX_HEIGHT).px(px(8.)).child(name).child(edge)
            }
        }
    }

    fn attachment(
        &mut self,
        row: &Row,
        image: &Attachment,
        size: (f32, f32),
        fit: Fit,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Loaded {
        let request = ImageRequest {
            asset: Asset::Attachment { attachment_id: image.id.clone() },
            space: space(size, fit, window),
        };
        self.picture(&row.id, request, cx)
    }
}

fn radius() -> f32 {
    theme().corner(Part::Bubble, RADIUS)
}

/// Of corners next to something that belongs to the same message.
fn joined_radius() -> f32 {
    theme().round(JOINED_RADIUS).min(radius())
}

/// Corners from the top left one, clockwise.
fn rounded<T: Styled>(element: T, [top_left, top_right, bottom_right, bottom_left]: [f32; 4]) -> T {
    element.rounded_tl(px(top_left)).rounded_tr(px(top_right)).rounded_br(px(bottom_right)).rounded_bl(px(bottom_left))
}

/// Where each of several images goes.
fn collage(count: usize) -> Vec<Rect> {
    const GAP: f32 = 1.;
    const HALF: f32 = (COLLAGE - GAP) / 2.;
    match count {
        2 => vec![Rect::new(0., 0., HALF, 192.), Rect::new(HALF + GAP, 0., HALF, 192.)],
        3 => {
            let left = ((COLLAGE - GAP) * 0.6).round();
            let (x, width) = (left + GAP, COLLAGE - GAP - left);
            vec![Rect::new(0., 0., left, 192.), Rect::new(x, 0., width, 95.5), Rect::new(x, 96.5, width, 95.5)]
        }
        _ => (0..count)
            .map(|index| {
                let is_alone = index + 1 == count && index.is_multiple_of(2);
                let (x, y) = ((index % 2) as f32 * (HALF + GAP), (index / 2) as f32 * (96. + GAP));
                Rect::new(x, y, if is_alone { COLLAGE } else { HALF }, 96.)
            })
            .collect(),
    }
}

/// Whether a prompt reached the agent, for those that went out while it was working.
fn delivery(prompt: &Prompt, item: &TurnItem, continues_steer: bool) -> Option<Div> {
    let problem = match item.status {
        ItemStatus::Failed => Some("Not sent"),
        ItemStatus::Cancelled if prompt.is_steer => Some("Cancelled"),
        _ => None,
    };
    if problem.is_none() && (!prompt.is_steer || continues_steer) {
        return None;
    }
    let line = div()
        .flex()
        .items_center()
        .gap(px(4.))
        .mr(px(4.))
        .text_size(px(12.))
        .line_height(px(12.))
        .text_color(theme().muted);
    let line = line.when(prompt.is_steer, |line| {
        let label = if prompt.is_pending { "Steer · waiting to be read" } else { "Steer" };
        line.child(icon(Icon::Redo, 12., theme().muted)).child(label).when(problem.is_some(), |line| line.child("·"))
    });
    Some(line.children(problem.map(|problem| div().text_color(theme().error).child(problem))))
}

fn file_card(index: usize, place: usize, file: &Attachment, is_joined: bool) -> Div {
    let (picture, color) = file_icon(&file.name);
    let extension =
        file.name.rsplit_once('.').map(|(_, extension)| extension.to_uppercase()).filter(|text| text.len() <= 5);
    let size = size(file.size_bytes);
    let about = extension.map_or(size.clone(), |extension| format!("{extension} · {size}"));
    div()
        .flex()
        .flex_none()
        .items_center()
        .w(px(256.))
        .rounded(px(radius()))
        .when(is_joined, |card| card.rounded_br(px(joined_radius())))
        .bg(theme().message)
        .text_color(theme().message_text)
        .py(px(8.))
        .pl(px(8.))
        .pr(px(4.))
        .gap(px(12.))
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded(px(theme().round(8.)))
                .bg(fade(theme().background, 0.6))
                .child(symbol(picture, 16., color)),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .line_height(px(20.))
                .child(ui::cut_off(ui::shared(&file.name)).font_weight(FontWeight::MEDIUM))
                .child(small(about, theme().muted)),
        )
        .child(small_button(("download", index * 100 + place), Icon::Download, theme().muted))
}

/// Such as "1.5 KB".
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    // 1023.9 KB would read as "1024 KB".
    while value.round() >= 1024. && unit + 1 < UNITS.len() {
        value /= 1024.;
        unit += 1;
    }
    let is_exact = unit == 0 || (value >= 10. && unit < 3);
    if is_exact { format!("{value:.0} {}", UNITS[unit]) } else { format!("{value:.1} {}", UNITS[unit]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_fill_a_frame() {
        for count in 2..8 {
            let places = collage(count);
            assert_eq!(places.len(), count);
            let height = places.iter().map(|place| place.y + place.height).fold(0., f32::max);
            let area: f32 = places.iter().map(|place| (place.width + 1.) * (place.height + 1.)).sum();
            assert_eq!(area, (COLLAGE + 1.) * (height + 1.), "{count} images");
        }
    }

    #[test]
    fn sizes_are_short() {
        let sizes = [0, 900, 1536, 20_480, 1_048_500, 5_242_880, 21_474_836_480].map(size);
        assert_eq!(sizes, ["0 B", "900 B", "1.5 KB", "20 KB", "1.0 MB", "5.0 MB", "20.0 GB"]);
    }
}
