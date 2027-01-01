//! Shows a picture as large as the window allows, on top of everything else.

use std::time::Duration;

use gpui::{
    App, Bounds, Context, CursorStyle, DismissEvent, Div, Entity, EventEmitter, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, IsZero, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    ParentElement, PinchEvent, Pixels, Point, Render, ScrollEvent, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Task, Window, canvas, div, point, prelude::FluentBuilder, px, size,
};
use r3code_core::{
    client::{Asset, ImageRequest},
    model::Host,
    raster::{Fit, Space},
    theme::css::Part,
};

use crate::{
    assets::{Icon, icon},
    canvas::Rect,
    images::{Images, Loaded, Picture},
    theme::{BLACK, WHITE, fade, theme},
    ui,
};

const MAX_ZOOM: f32 = 8.;
/// The line with the name and the button that closes the picture.
const BAR: f32 = 32.;
const GAP: f32 = 8.;
/// The least room there is for the name.
const MIN_BAR: f32 = 224.;
/// The part of the window that is used.
const PART: f32 = 0.92;
const RADIUS: f32 = 8.;
/// How far an arrow key moves a picture that is zoomed in.
const STEP: f32 = 40.;
/// Clicks may move this much.
const STILL: f32 = 4.;
/// Zoomed in, pictures have at most this many pixels on a side. Larger ones would take up
/// hundreds of megabytes.
const DETAIL: f32 = 4096.;
/// How long the pointer rests on a button before it says what it does.
const TIP_DELAY: Duration = Duration::from_millis(600);
/// How long a check shows after a picture was added to the prompt.
const CHECK: Duration = Duration::from_secs(2);
/// The size of the note that a picture is not there.
const NOTE: (f32, f32) = (512., 192.);

/// Pictures that belong together, and which of them to show first.
#[derive(Clone)]
pub struct Gallery {
    /// The environment that has them.
    pub host: Host,
    pub shown: Vec<Shown>,
    pub index: usize,
    /// Whether these belong to a prompt that is still being written.
    pub is_draft: bool,
}

#[derive(Clone)]
pub struct Shown {
    pub asset: Asset,
    pub name: SharedString,
    /// The original's width and height, if they are known before it is here.
    pub size: Option<(f32, f32)>,
    /// A small version, which shows until there is a better one.
    pub preview: Option<Picture>,
}

impl Shown {
    /// Drawings can be enlarged without getting blurry.
    fn is_drawing(&self) -> bool {
        match &self.asset {
            Asset::MediaFile { path, .. } => path.to_ascii_lowercase().ends_with(".svg"),
            _ => false,
        }
    }

    /// What the picture's file is called. Its name here may be a description.
    fn file_name(&self) -> SharedString {
        match &self.asset {
            Asset::MediaFile { path, .. } => SharedString::new(path.rsplit('/').next().unwrap_or(path)),
            _ => self.name.clone(),
        }
    }
}

/// The user wants a picture in the prompt.
pub struct AddToChat {
    pub asset: Asset,
    pub name: SharedString,
}

/// What of a picture shows.
#[derive(Clone, Copy, Debug, PartialEq)]
struct View {
    /// 1 shows all of it.
    zoom: f32,
    /// What is cut off on the left and at the top.
    offset: (f32, f32),
}

const WHOLE: View = View { zoom: 1., offset: (0., 0.) };

/// Where things are in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Stage {
    window: (f32, f32),
    /// The picture's size when all of it shows.
    size: (f32, f32),
}

impl Stage {
    /// The most room that a picture has.
    fn area((width, height): (f32, f32)) -> (f32, f32) {
        // Next to it are the buttons for other pictures, and above it is the bar.
        ((width * PART - 96.).max(1.), (height * 0.86).min(height - 160.).max(1.))
    }

    /// Fits a picture into the window. Photos are never enlarged.
    fn new(window: (f32, f32), natural: (f32, f32), is_drawing: bool) -> Self {
        let area = Self::area(window);
        let most = if is_drawing { f32::INFINITY } else { 1. };
        let scale = (area.0 / natural.0).min(area.1 / natural.1).min(most);
        Self { window, size: (natural.0 * scale, natural.1 * scale) }
    }

    /// The part of the window that shows the picture. It grows with the picture for as long as
    /// there is room.
    fn frame(self, zoom: f32) -> Rect {
        let area = Self::area(self.window);
        let (width, height) = ((self.size.0 * zoom).min(area.0), (self.size.1 * zoom).min(area.1));
        let top = (self.window.1 - (BAR + GAP + height)) / 2. + BAR + GAP;
        Rect::new((self.window.0 - width) / 2., top, width, height)
    }

    /// Moves what shows, up to the picture's edges.
    fn moved(self, view: View, (x, y): (f32, f32)) -> View {
        let frame = self.frame(view.zoom);
        let furthest = |size: f32, shown: f32| (size * view.zoom - shown).max(0.);
        let offset = (
            (view.offset.0 + x).clamp(0., furthest(self.size.0, frame.width)),
            (view.offset.1 + y).clamp(0., furthest(self.size.1, frame.height)),
        );
        View { offset, ..view }
    }

    /// Zooms while the picture's part at `at` stays there. Without a place, that is the middle.
    fn zoomed(self, view: View, zoom: f32, at: Option<(f32, f32)>) -> View {
        let zoom = zoom.clamp(1., MAX_ZOOM);
        let (old, new) = (self.frame(view.zoom), self.frame(zoom));
        let at = at.unwrap_or((old.x + old.width / 2., old.y + old.height / 2.));
        let factor = zoom / view.zoom;
        let offset = (
            (view.offset.0 + at.0 - old.x) * factor - (at.0 - new.x),
            (view.offset.1 + at.1 - old.y) * factor - (at.1 - new.y),
        );
        self.moved(View { zoom, offset }, (0., 0.))
    }
}

/// A mouse button that is held down.
enum Press {
    /// Next to the picture, which closes it.
    Beside,
    Picture {
        start: (f32, f32),
        view: View,
        has_moved: bool,
    },
}

/// What the button next to the one that closes the picture does.
enum Tip {
    Hidden,
    Soon(#[expect(dead_code, reason = "the wait ends when this is dropped")] Task<()>),
    Shown,
}

pub struct Viewer {
    images: Entity<Images>,
    gallery: Gallery,
    view: View,
    /// The window's size that the view belongs to.
    window: (f32, f32),
    press: Option<Press>,
    tip: Tip,
    /// Takes the check away again that says that the picture is in the prompt.
    added: Option<Task<()>>,
    /// The picture in the size it has without zoom, or something close to it.
    whole: Option<Picture>,
    /// The picture with as many pixels as there are, for zooming in.
    detail: Option<Picture>,
    is_missing: bool,
    /// What has not arrived yet. Resizing a window would ask for far too many pictures if this
    /// was not waited for.
    awaited: Option<ImageRequest>,
    /// Everything that arrived. It goes when the viewer does.
    loaded: Vec<ImageRequest>,
    focus: FocusHandle,
}

impl EventEmitter<DismissEvent> for Viewer {}
impl EventEmitter<AddToChat> for Viewer {}

impl Viewer {
    pub fn new(images: Entity<Images>, gallery: Gallery, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        cx.on_release_in(window, |this, window, cx| {
            let loaded = std::mem::take(&mut this.loaded);
            this.images.update(cx, |images, _| loaded.iter().for_each(|request| images.forget(request, window)));
        })
        .detach();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let index = gallery.index;
        let mut viewer = Self {
            images,
            gallery,
            view: WHOLE,
            window: (0., 0.),
            press: None,
            tip: Tip::Hidden,
            added: None,
            whole: None,
            detail: None,
            is_missing: false,
            awaited: None,
            loaded: Vec::new(),
            focus,
        };
        viewer.show(index, cx);
        viewer
    }

    fn show(&mut self, index: usize, cx: &mut Context<Self>) {
        self.gallery.index = index;
        self.view = WHOLE;
        self.press = None;
        self.added = None;
        self.whole = self.shown().preview.clone();
        self.detail = None;
        self.is_missing = false;
        self.awaited = None;
        cx.notify();
    }

    /// Says that a picture is in the prompt now, if it still shows.
    pub fn confirm(&mut self, asset: &Asset, cx: &mut Context<Self>) {
        if self.shown().asset != *asset {
            return;
        }
        self.added = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(CHECK).await;
            _ = this.update(cx, |this, cx| {
                this.added = None;
                cx.notify();
            });
        }));
        cx.notify();
    }

    fn shown(&self) -> &Shown {
        &self.gallery.shown[self.gallery.index]
    }

    /// Goes to the next picture, or back. After the last one comes the first.
    fn turn(&mut self, is_forth: bool, cx: &mut Context<Self>) {
        let count = self.gallery.shown.len();
        if count > 1 {
            self.show((self.gallery.index + if is_forth { 1 } else { count - 1 }) % count, cx);
        }
    }

    /// `None` without a picture, or while its size is not known.
    fn stage(&self) -> Option<Stage> {
        let known = self.shown().size.filter(|_| !self.is_missing);
        let natural = self.whole.as_ref().map(|picture| picture.natural).or(known)?;
        Some(Stage::new(self.window, natural, self.shown().is_drawing()))
    }

    fn set_view(&mut self, change: impl FnOnce(Stage, View) -> View, cx: &mut Context<Self>) {
        if let Some(stage) = self.stage() {
            let view = change(stage, self.view);
            if self.view != view {
                self.view = view;
                cx.notify();
            }
        }
    }

    fn zoom_by(&mut self, factor: f32, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        self.set_view(|stage, view| stage.zoomed(view, view.zoom * factor, at), cx);
    }

    fn toggle_zoom(&mut self, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        self.set_view(|stage, view| stage.zoomed(view, if view.zoom > 1. { 1. } else { 2. }, at), cx);
    }

    /// Finds the picture for what shows now.
    fn load(&mut self, scale: f32, cx: &mut Context<Self>) {
        let area = Stage::area(self.window);
        let space = |(width, height): (f32, f32)| Space {
            width: width.round() as u32,
            height: height.round() as u32,
            fit: Fit::Contain,
        };
        let whole = space((area.0 * scale, area.1 * scale));
        let detail = space(((area.0 * scale).max(DETAIL), (area.1 * scale).max(DETAIL)));
        loop {
            let needs_detail =
                self.view.zoom > 1. && self.detail.is_none() && self.whole.as_ref().is_some_and(Picture::is_scaled);
            let wanted = if needs_detail { detail } else { whole };
            let asset = self.shown().asset.clone();
            let request = self.awaited.take().unwrap_or(ImageRequest { host: self.gallery.host, asset, space: wanted });
            let space = request.space;
            match self.images.update(cx, |images, _| images.get(request.clone())) {
                Loaded::Pending => {
                    self.awaited = Some(request);
                    return;
                }
                Loaded::Missing => {
                    self.is_missing = true;
                    return;
                }
                Loaded::Ready(picture) => {
                    if !self.loaded.contains(&request) {
                        self.loaded.push(request);
                    }
                    if space == detail {
                        self.detail = Some(picture.clone());
                    }
                    if space != detail || space == whole {
                        self.whole = Some(picture);
                    }
                    if space == wanted {
                        return;
                    }
                }
            }
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        if modifiers.control || modifiers.alt || modifiers.platform {
            return;
        }
        let is_wide =
            self.stage().is_some_and(|stage| stage.size.0 * self.view.zoom > stage.frame(self.view.zoom).width);
        let pan = |this: &mut Self, x, y, cx: &mut Context<Self>| {
            this.set_view(|stage, view| stage.moved(view, (x, y)), cx);
        };
        match &*event.keystroke.key {
            "escape" => cx.emit(DismissEvent),
            "left" if is_wide => pan(self, -STEP, 0., cx),
            "right" if is_wide => pan(self, STEP, 0., cx),
            "left" => self.turn(false, cx),
            "right" => self.turn(true, cx),
            "up" => pan(self, 0., -STEP, cx),
            "down" => pan(self, 0., STEP, cx),
            "enter" | "space" if !event.is_held => self.toggle_zoom(None, cx),
            "+" | "=" => self.zoom_by(1.5, None, cx),
            "-" => self.zoom_by(1. / 1.5, None, cx),
            "0" => self.set_view(|_, _| WHOLE, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    fn press(&mut self, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let start = pair(event.position);
        let frame = self.stage().map(|stage| stage.frame(self.view.zoom));
        self.press = match frame {
            Some(frame) if frame.contains(start) => Some(Press::Picture { start, view: self.view, has_moved: false }),
            _ => Some(Press::Beside),
        };
        cx.notify();
    }

    fn drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) {
            // It was let go somewhere else.
            if self.press.take().is_some() {
                cx.notify();
            }
            return;
        }
        let Some(Press::Picture { start, view, has_moved }) = &mut self.press else { return };
        let at = pair(event.position);
        let moved = (start.0 - at.0, start.1 - at.1);
        *has_moved |= moved.0.hypot(moved.1) > STILL;
        let view = *view;
        self.set_view(|stage, _| stage.moved(view, moved), cx);
    }

    fn release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let at = pair(event.position);
        let is_beside = self.stage().is_none_or(|stage| !stage.frame(self.view.zoom).contains(at));
        match self.press.take() {
            Some(Press::Beside) if is_beside => cx.emit(DismissEvent),
            // The second click of two would undo the first one.
            Some(Press::Picture { has_moved: false, .. }) if event.click_count < 2 => self.toggle_zoom(Some(at), cx),
            _ => {}
        }
        cx.notify();
    }

    fn wheel(&mut self, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(20.));
        let (x, y) = (f32::from(delta.x), f32::from(delta.y));
        if event.modifiers.control {
            self.zoom_by((y * 0.01).exp(), Some(pair(event.position)), cx);
        } else {
            let sideways = event.modifiers.shift && delta.x.is_zero();
            self.set_view(|stage, view| stage.moved(view, if sideways { (-y, 0.) } else { (-x, -y) }), cx);
        }
    }

    fn picture(&self, stage: Stage) -> Div {
        let View { zoom, offset } = self.view;
        let picture = self.detail.as_ref().filter(|_| zoom > 1.).or(self.whole.as_ref()).cloned();
        let cursor = match self.press {
            _ if zoom <= 1. => CursorStyle::PointingHand,
            Some(Press::Picture { .. }) => CursorStyle::ClosedHand,
            _ => CursorStyle::OpenHand,
        };
        let shows = canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                let Some(picture) = picture else { return };
                let origin = bounds.origin - point(px(offset.0), px(offset.1));
                let all = Bounds::new(origin, size(px(stage.size.0 * zoom), px(stage.size.1 * zoom)));
                _ = window.paint_image(bounds, all, px(theme().round(RADIUS)).into(), picture.image, 0, false);
            },
        );
        placed(stage.frame(zoom))
            .rounded(px(theme().round(RADIUS)))
            .bg(theme().background)
            .shadow_2xl()
            .cursor(cursor)
            .child(shows.size_full())
            .child(
                div().absolute().inset(px(-1.)).rounded(px(theme().round(RADIUS + 1.))).border_1().border_color(edge()),
            )
    }

    fn bar(&self, frame: Rect, cx: &Context<Self>) -> Div {
        let Gallery { shown, index, .. } = &self.gallery;
        let name = &self.shown().name;
        let title = match shown.len() {
            1 => name.clone(),
            count => format!("{name} ({}/{count})", index + 1).into(),
        };
        let width = frame.width.max(MIN_BAR);
        placed(Rect::new(frame.x + (frame.width - width) / 2., frame.y - GAP - BAR, width, BAR))
            .occlude()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(ui::cut_off(title).flex_1().font_weight(FontWeight::MEDIUM).text_color(fade(WHITE, 0.9)))
            .child(self.tool(cx))
            .child(button("close-picture", Icon::X, 16.).on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent))))
    }

    /// Puts the picture into the prompt box. For one that is there already, it will be for drawing
    /// on it, which does nothing yet.
    fn tool(&self, cx: &Context<Self>) -> Div {
        let (id, symbol, label) = if self.gallery.is_draft {
            ("draw-on-image", Icon::Pencil, "Draw on image")
        } else if self.added.is_some() {
            ("add-to-chat", Icon::Check, "Added to chat")
        } else {
            ("add-to-chat", Icon::MessageSquarePlus, "Add to chat")
        };
        let hover = cx.listener(|this, is_hovered: &bool, _, cx| {
            this.tip = Tip::Hidden;
            if *is_hovered {
                this.tip = Tip::Soon(cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(TIP_DELAY).await;
                    _ = this.update(cx, |this, cx| {
                        this.tip = Tip::Shown;
                        cx.notify();
                    });
                }));
            }
            cx.notify();
        });
        let click = cx.listener(|this, _, _, cx| {
            this.tip = Tip::Hidden;
            if !this.gallery.is_draft && !this.is_missing {
                let shown = this.shown();
                cx.emit(AddToChat { asset: shown.asset.clone(), name: shown.file_name() });
            }
            cx.notify();
        });
        let button = button(id, symbol, 16.).on_hover(hover).on_click(click);
        let button = button.when(self.is_missing, |button| button.opacity(0.5).cursor_default());
        div().relative().flex_none().child(button).when(matches!(self.tip, Tip::Shown), |tool| tool.child(tip(label)))
    }

    /// The button at the left or right edge for another picture.
    fn turner(&self, is_forth: bool, cx: &Context<Self>) -> Stateful<Div> {
        let (id, symbol) =
            if is_forth { ("next-picture", Icon::ChevronRight) } else { ("previous-picture", Icon::ChevronLeft) };
        let edge = px(self.window.0 * (1. - PART) / 2. + 1.);
        button(id, symbol, 20.)
            .absolute()
            .top(px((self.window.1 - BAR) / 2.))
            .map(|button| if is_forth { button.right(edge) } else { button.left(edge) })
            .occlude()
            .on_click(cx.listener(move |this, _, _, cx| this.turn(is_forth, cx)))
    }
}

impl Render for Viewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let size = (viewport.width.into(), viewport.height.into());
        if self.window != size {
            self.window = size;
            self.view = WHOLE;
            self.press = None;
        }
        self.load(window.scale_factor(), cx);
        let stage = self.stage();
        let frame = match stage {
            Some(stage) => stage.frame(self.view.zoom),
            None => Stage { window: size, size: NOTE }.frame(1.),
        };
        let has_others = self.gallery.shown.len() > 1;
        div()
            .id("viewer")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .bg(fade(BLACK, 0.75))
            .text_size(px(14.))
            .line_height(px(20.))
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event, _, cx| this.press(event, cx)))
            .on_mouse_move(cx.listener(|this, event, _, cx| this.drag(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, event, _, cx| this.release(event, cx)))
            .on_scroll(cx.listener(|this, event, _, cx| this.wheel(event, cx)))
            .on_pinch(cx.listener(|this, event: &PinchEvent, _, cx| {
                this.zoom_by(1. + event.delta, Some(pair(event.position)), cx);
            }))
            .children(match stage {
                Some(stage) => Some(self.picture(stage)),
                None => self.is_missing.then(|| note(frame)),
            })
            .child(self.bar(frame, cx))
            .when(has_others, |viewer| viewer.child(self.turner(false, cx)).child(self.turner(true, cx)))
    }
}

fn edge() -> gpui::Hsla {
    fade(theme().border, 0.7)
}

fn pair(position: Point<Pixels>) -> (f32, f32) {
    (position.x.into(), position.y.into())
}

fn placed(place: Rect) -> Div {
    div().absolute().left(px(place.x)).top(px(place.y)).w(px(place.width)).h(px(place.height))
}

fn button(id: &'static str, symbol: Icon, size: f32) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(BAR))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .cursor_pointer()
        .hover(|style| style.bg(fade(WHITE, 0.1)))
        .child(icon(symbol, size, fade(WHITE, 0.9)))
}

/// Says what the button around it does, above its middle.
fn tip(label: &'static str) -> Div {
    const ROOM: f32 = 200.;
    div().absolute().left(px((BAR - ROOM) / 2.)).bottom(px(BAR + 4.)).w(px(ROOM)).flex().justify_center().child(
        div()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(theme().round(6.)))
            .border_1()
            .border_color(theme().border)
            .bg(theme().card)
            .text_size(px(12.))
            .line_height(px(16.5))
            .text_color(theme().foreground)
            .child(label),
    )
}

/// Stands in for a picture that is not there.
fn note(frame: Rect) -> Div {
    placed(frame)
        .flex()
        .items_center()
        .justify_center()
        .p(px(24.))
        .rounded(px(theme().round(RADIUS)))
        .border_1()
        .border_color(edge())
        .bg(BLACK)
        .text_color(WHITE)
        .child("Image unavailable. The file may have been moved or deleted.")
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: (f32, f32) = (1000., 800.);

    /// Compares what went through a few calculations.
    fn assert_near(one: (f32, f32), other: (f32, f32)) {
        assert!((one.0 - other.0).abs() < 0.01 && (one.1 - other.1).abs() < 0.01, "{one:?} is not {other:?}");
    }

    /// The place in the picture, from 0 to 1, that shows at a place in the window.
    fn part_at(stage: Stage, view: View, at: (f32, f32)) -> (f32, f32) {
        let frame = stage.frame(view.zoom);
        (
            (view.offset.0 + at.0 - frame.x) / (stage.size.0 * view.zoom),
            (view.offset.1 + at.1 - frame.y) / (stage.size.1 * view.zoom),
        )
    }

    #[test]
    fn files_keep_their_name() {
        let name = |asset| Shown { asset, name: "A lantern".into(), size: None, preview: None }.file_name();
        assert_eq!(name(Asset::MediaFile { thread_id: "a".into(), path: "/w/art/lantern.png".into() }), "lantern.png");
        assert_eq!(name(Asset::Attachment { attachment_id: "b".into() }), "A lantern");
    }

    #[test]
    fn pictures_fit_the_window() {
        let size = |natural, is_drawing| Stage::new(WINDOW, natural, is_drawing).size;
        assert_near(size((3296., 1000.), false), (824., 250.));
        assert_near(size((1000., 6400.), false), (100., 640.));
        assert_near(size((100., 50.), false), (100., 50.));
        assert_near(size((100., 50.), true), (824., 412.));
        // The bar and the picture are in the middle together.
        let frame = Stage::new(WINDOW, (100., 60.), false).frame(1.);
        assert_eq!(frame, Rect::new(450., 390., 100., 60.));
    }

    #[test]
    fn zooming_keeps_what_the_pointer_is_on() {
        let stage = Stage::new(WINDOW, (1648., 1000.), false);
        let at = (300., 350.);
        let before = part_at(stage, WHOLE, at);
        let mut view = WHOLE;
        for zoom in [2., 5., 3.] {
            view = stage.zoomed(view, zoom, Some(at));
            assert_near(part_at(stage, view, at), before);
        }
        assert_eq!(stage.zoomed(view, 0.2, Some(at)), WHOLE);
        assert_eq!(stage.zoomed(view, 100., None).zoom, MAX_ZOOM);
        let middle = stage.zoomed(WHOLE, 2., None);
        let frame = stage.frame(2.);
        assert_near(part_at(stage, middle, (frame.x + frame.width / 2., frame.y + frame.height / 2.)), (0.5, 0.5));
    }

    #[test]
    fn pictures_move_up_to_their_edges() {
        let stage = Stage::new(WINDOW, (824., 100.), false);
        let view = stage.zoomed(WHOLE, 2., None);
        assert_near(stage.moved(view, (-5000., -5000.)).offset, (0., 0.));
        // Twice as high, it still fits, so it only moves sideways.
        assert_near(stage.moved(view, (5000., 5000.)).offset, (824., 0.));
        assert_eq!(stage.moved(WHOLE, (10., 10.)), WHOLE);
    }
}
