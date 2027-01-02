//! The page itself: pictures of it in the place they have, and the pointer and keys that go to it.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use gpui::{
    Animation, AnimationExt, App, Bounds, Context, Corners, DispatchPhase, Div, ElementInputHandler,
    EntityInputHandler, InteractiveElement, IntoElement, KeyDownEvent, KeyUpEvent, Modifiers, ModifiersChangedEvent,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, NavigationDirection, ParentElement, Pixels, Point,
    ScrollEvent, Styled, Task, UTF16Selection, Window, canvas, div, point, px, size,
};
use r3code_core::{
    browser::{Button, Controller, Input, Page, Press, Room, keys, modifiers},
    client::BrowserCommand,
};

use super::BrowserView;
use crate::{
    assets::{Icon, icon},
    theme::{fade, theme},
};

/// A pointer moves more often than a page can follow.
const INTERVAL: Duration = Duration::from_millis(8);
/// How far one line of a wheel goes. Most wheels move three lines at a time.
const WHEEL_LINE: f32 = 40.;

/// What the user holds down, and what the page was not told yet.
#[derive(Default)]
pub(super) struct Gesture {
    buttons: u8,
    held: Vec<(MouseButton, Button)>,
    /// Where the pointer was last, in the page's units.
    at: (f32, f32),
    /// By the names that they have here.
    keys: Vec<(String, keys::Key)>,
    modifiers: Modifiers,
    /// The newest move of the pointer or the wheel, which the next one can replace.
    waiting: Option<Input>,
    sent_at: Option<Instant>,
    _later: Option<Task<()>>,
}

fn bits(held: Modifiers) -> u8 {
    modifiers(held.alt, held.control, held.platform, held.shift)
}

/// The modifier keys, and whether they are held.
fn modifier_keys(held: Modifiers) -> [(bool, keys::Key); 4] {
    let key = |key: &str, code: &str, number| keys::Key { key: key.into(), code: code.into(), number };
    [
        (held.shift, key("Shift", "ShiftLeft", 16)),
        (held.control, key("Control", "ControlLeft", 17)),
        (held.alt, key("Alt", "AltLeft", 18)),
        (held.platform, key("Meta", "MetaLeft", 91)),
    ]
}

/// Where a page of this size is in its place: entirely visible, as large as possible, and in the
/// middle.
pub(super) fn fitted(place: Bounds<Pixels>, (width, height): (f32, f32)) -> Bounds<Pixels> {
    let (room_width, room_height) = (f32::from(place.size.width), f32::from(place.size.height));
    let scale = (room_width / width.max(1.)).min(room_height / height.max(1.));
    let (width, height) = (width * scale, height * scale);
    let (left, top) = ((room_width - width) / 2., (room_height - height) / 2.);
    Bounds::new(place.origin + point(px(left), px(top)), size(px(width), px(height)))
}

/// Joins two moves that follow each other, if nothing gets lost.
fn joined(before: &Input, next: &Input) -> Option<Input> {
    match (before, next) {
        (
            Input::Mouse { action: Press::Move, buttons, modifiers, .. },
            Input::Mouse { action: Press::Move, buttons: next_buttons, modifiers: next_modifiers, .. },
        ) if (buttons, modifiers) == (next_buttons, next_modifiers) => Some(next.clone()),
        (
            &Input::Wheel { x, y, delta_x, delta_y, modifiers },
            &Input::Wheel { x: next_x, y: next_y, delta_x: more_x, delta_y: more_y, modifiers: next_modifiers },
        ) if (x, y, modifiers) == (next_x, next_y, next_modifiers) => {
            Some(Input::Wheel { x, y, delta_x: delta_x + more_x, delta_y: delta_y + more_y, modifiers })
        }
        _ => None,
    }
}

impl BrowserView {
    /// Finds out how much room the page has, and lets the server draw it for that.
    fn fit(&mut self, bounds: Bounds<Pixels>, window: &Window) {
        self.bounds = bounds;
        let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        if width < 1. || height < 1. || !self.is_on_server() || self.tab.is_none() {
            return;
        }
        let scale = window.scale_factor();
        let whole = |scale: f32| ((width * scale).round() as u32, (height * scale).round() as u32);
        let room = Room { page: whole(1.), pixels: whole(scale) };
        if self.room != Some(room) {
            self.room = Some(room);
            self.send(BrowserCommand::Show(self.key.clone(), room));
        }
    }

    /// How large the page is, in its own units. Before the server says so, it has all the room.
    fn size(&self) -> (f32, f32) {
        self.viewport.unwrap_or((self.bounds.size.width.into(), self.bounds.size.height.into()))
    }

    /// Where a place in the page is on the screen, from the upper left corner of the page's room,
    /// and how large one of its units is.
    pub(super) fn on_screen(&self, (x, y): (f32, f32)) -> ((f32, f32), f32) {
        let shown = fitted(self.bounds, self.size());
        let scale = f32::from(shown.size.width) / self.size().0.max(1.);
        let corner = shown.origin - self.bounds.origin;
        ((f32::from(corner.x) + x * scale, f32::from(corner.y) + y * scale), scale)
    }

    /// The place in the page at a position in the window. Outside of it there is none, unless the
    /// closest one will do.
    fn in_page(&self, position: Point<Pixels>, takes_closest: bool) -> Option<(f32, f32)> {
        let (width, height) = self.size();
        let shown = fitted(self.bounds, (width, height));
        if !takes_closest && !shown.contains(&position) {
            return None;
        }
        let scale = f32::from(shown.size.width) / width.max(1.);
        let from = position - shown.origin;
        let (x, y) = (f32::from(from.x) / scale, f32::from(from.y) / scale);
        Some((x.clamp(0., (width - 1.).max(0.)), y.clamp(0., (height - 1.).max(0.))))
    }

    /// Sends something after everything that came before it.
    fn act(&mut self, input: Input) {
        self.flush();
        self.input(input);
    }

    fn flush(&mut self) {
        self.gesture._later = None;
        if let Some(input) = self.gesture.waiting.take() {
            self.gesture.sent_at = Some(Instant::now());
            self.input(input);
        }
    }

    /// Sends a move at once if the last one is long enough ago, or else together with the next.
    fn move_soon(&mut self, input: Input, cx: &Context<Self>) {
        let waiting = self.gesture.waiting.take();
        let joined = waiting.as_ref().and_then(|before| joined(before, &input));
        if let Some(before) = waiting.filter(|_| joined.is_none()) {
            self.input(before);
        }
        self.gesture.waiting = Some(joined.unwrap_or(input));
        let passed = self.gesture.sent_at.map_or(INTERVAL, |at| at.elapsed());
        if passed >= INTERVAL {
            self.flush();
        } else if self.gesture._later.is_none() {
            self.gesture._later = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(INTERVAL - passed).await;
                _ = this.update(cx, |this, _| this.flush());
            }));
        }
    }

    fn mouse(&self, action: Press, button: Button, click_count: usize, held: Modifiers) -> Input {
        let (x, y) = self.gesture.at;
        Input::Mouse { action, x, y, button, buttons: self.gesture.buttons, click_count, modifiers: bits(held) }
    }

    fn on_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        cx.stop_propagation();
        if self.select.take().is_some() {
            cx.notify();
        }
        if !self.is_mine() {
            return;
        }
        let button = match event.button {
            MouseButton::Left => Button::Left,
            MouseButton::Middle => Button::Middle,
            MouseButton::Right => Button::Right,
            MouseButton::Navigate(direction) => {
                let delta = if direction == NavigationDirection::Back { -1 } else { 1 };
                return self.act(Input::History { delta });
            }
        };
        let Some(at) = self.in_page(event.position, false) else { return };
        self.gesture.at = at;
        self.gesture.buttons |= button.bit();
        self.gesture.held.retain(|(held, _)| *held != event.button);
        self.gesture.held.push((event.button, button));
        self.act(self.mouse(Press::Down, button, event.click_count.max(1), event.modifiers));
        // The pointer may leave the page from now on.
        cx.notify();
    }

    fn on_move(&mut self, event: &MouseMoveEvent, cx: &Context<Self>) {
        if !self.is_mine() {
            return;
        }
        if event.pressed_button.is_none() && !self.gesture.held.is_empty() {
            // It was let go where the window could not see it.
            self.release_buttons();
        }
        let is_held = !self.gesture.held.is_empty();
        let Some(at) = self.in_page(event.position, is_held) else { return };
        if at == self.gesture.at {
            return;
        }
        self.gesture.at = at;
        let button = self.gesture.held.last().map_or(Button::None, |(_, button)| *button);
        self.move_soon(self.mouse(Press::Move, button, 0, event.modifiers), cx);
    }

    fn on_release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        let Some(index) = self.gesture.held.iter().position(|(held, _)| *held == event.button) else { return };
        let (_, button) = self.gesture.held.remove(index);
        self.gesture.buttons &= !button.bit();
        if let Some(at) = self.in_page(event.position, true) {
            self.gesture.at = at;
        }
        self.act(self.mouse(Press::Up, button, event.click_count.max(1), event.modifiers));
        cx.notify();
    }

    fn release_buttons(&mut self) {
        for (_, button) in std::mem::take(&mut self.gesture.held) {
            self.gesture.buttons &= !button.bit();
            self.act(self.mouse(Press::Up, button, 1, Modifiers::default()));
        }
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let Some((x, y)) = self.in_page(event.position, false).filter(|_| self.is_mine()) else { return };
        let moved = event.delta.pixel_delta(px(WHEEL_LINE));
        let (delta_x, delta_y) = (-f32::from(moved.x), -f32::from(moved.y));
        if (delta_x, delta_y) != (0., 0.) {
            self.move_soon(Input::Wheel { x, y, delta_x, delta_y, modifiers: bits(event.modifiers) }, cx);
        }
    }

    fn key_input(action: Press, key: &keys::Key, text: Option<String>, held: Modifiers) -> Input {
        let keys::Key { key, code, number } = key.clone();
        Input::Key { action, key, code, key_code: number, text, modifiers: bits(held) }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.focus.is_focused(window) || !self.composing.is_empty() {
            return;
        }
        let stroke = &event.keystroke;
        let held = stroke.modifiers;
        if self.select.is_some() {
            self.choose_by_key(&stroke.key, cx);
            return cx.stop_propagation();
        }
        if !self.is_mine() {
            return;
        }
        if stroke.key == "escape" && held.shift {
            // The only way out for those who have no pointer.
            cx.stop_propagation();
            return self.edit_address(window, cx);
        }
        let is_command = if cfg!(target_os = "macos") { held.platform } else { held.control };
        let is_paste = (stroke.key == "v" && is_command && !held.alt) || (stroke.key == "insert" && held.shift);
        if is_paste
            && let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()).filter(|text| !text.is_empty())
        {
            cx.stop_propagation();
            return self.act(Input::Text { text });
        }
        let writes = !held.control && !held.platform;
        let written = stroke.key_char.as_deref().filter(|_| writes);
        let Some(key) = keys::key(&stroke.key, written, held.shift) else { return };
        let text = match &*key.key {
            "Enter" if writes => Some("\r".to_owned()),
            _ if writes && key.key.chars().count() == 1 => Some(key.key.clone()),
            _ => None,
        };
        cx.stop_propagation();
        self.act(Self::key_input(Press::Down, &key, text, held));
        self.gesture.keys.retain(|(name, _)| *name != stroke.key);
        self.gesture.keys.push((stroke.key.clone(), key));
    }

    fn on_key_up(&mut self, event: &KeyUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keys = &mut self.gesture.keys;
        let Some(index) = keys.iter().position(|(name, _)| *name == event.keystroke.key) else { return };
        let (_, key) = keys.remove(index);
        cx.stop_propagation();
        self.act(Self::key_input(Press::Up, &key, None, event.keystroke.modifiers));
    }

    fn on_modifiers(&mut self, event: &ModifiersChangedEvent, window: &mut Window, _: &mut Context<Self>) {
        if self.focus.is_focused(window) && self.is_mine() {
            self.hold_modifiers(event.modifiers);
        }
    }

    fn hold_modifiers(&mut self, held: Modifiers) {
        let before = modifier_keys(std::mem::replace(&mut self.gesture.modifiers, held));
        for ((was_held, key), (is_held, _)) in before.into_iter().zip(modifier_keys(held)) {
            if was_held != is_held {
                let action = if is_held { Press::Down } else { Press::Up };
                self.act(Self::key_input(action, &key, None, held));
            }
        }
    }

    /// Lets go of everything that is held, because the page does not get to know when it ends.
    pub(super) fn let_go(&mut self, cx: &mut Context<Self>) {
        self.release_buttons();
        for (_, key) in std::mem::take(&mut self.gesture.keys) {
            self.act(Self::key_input(Press::Up, &key, None, Modifiers::default()));
        }
        self.hold_modifiers(Modifiers::default());
        self.composing.clear();
        cx.notify();
    }

    fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx);
        if let Some(picture) = &self.picture {
            let shown = fitted(bounds, self.size());
            // A picture that can't be drawn is soon followed by another.
            _ = window.paint_image(shown, shown, Corners::default(), picture.image.clone(), 0, false);
        }
        if !self.gesture.held.is_empty() {
            // Also when the pointer has left the page.
            let view = cx.weak_entity();
            window.on_mouse_event({
                let view = view.clone();
                move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        _ = view.update(cx, |this, cx| this.on_move(event, cx));
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble {
                    _ = view.update(cx, |this, cx| this.on_release(event, cx));
                }
            });
        }
    }

    /// Everything below the bars.
    pub(super) fn area(&self, cx: &Context<Self>) -> Div {
        let view = cx.entity();
        let fit = {
            let view = view.clone();
            move |bounds, window: &mut Window, cx: &mut App| view.update(cx, |view, _| view.fit(bounds, window))
        };
        let paint = move |bounds, (), window: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| view.paint(bounds, window, cx));
        };
        let buttons = [
            MouseButton::Left,
            MouseButton::Middle,
            MouseButton::Right,
            MouseButton::Navigate(NavigationDirection::Back),
            MouseButton::Navigate(NavigationDirection::Forward),
        ];
        let page = div()
            .id("page")
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .on_key_up(cx.listener(Self::on_key_up))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                // While a button is held, the window itself tells.
                if this.gesture.held.is_empty() {
                    this.on_move(event, cx);
                }
            }))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(canvas(fit, paint).size_full());
        let page =
            buttons.into_iter().fold(page, |page, button| page.on_mouse_down(button, cx.listener(Self::on_press)));
        // The window goes to another thread with these.
        let page =
            buttons[3..].iter().fold(page, |page, button| page.on_mouse_up(*button, |_, _, cx| cx.stop_propagation()));
        let is_open = matches!(self.page(), Page::Loading { .. } | Page::Loaded { .. });
        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(page)
            .children(self.agent().filter(|_| is_open))
            .children(self.cover(cx))
            .children(self.menu(cx))
            .children(self.cards(cx))
    }

    /// An agent's pointer.
    fn agent(&self) -> Option<Div> {
        let agent = self.agent.as_ref()?;
        let controller = self.control.as_ref()?.controller;
        if controller == Controller::You {
            return None;
        }
        let ((left, top), _) = self.on_screen(agent.at);
        let ping = (agent.clicks > 0).then(|| {
            div().absolute().rounded_full().bg(theme().primary).with_animation(
                ("click", agent.clicks),
                Animation::new(Duration::from_millis(600)),
                |ping, passed| {
                    let side = 16. * (1. + passed);
                    ping.size(px(side)).left(px(-side / 2.)).top(px(-side / 2.)).opacity(0.25 * (1. - passed))
                },
            )
        });
        let mark = |symbol, color| icon(symbol, 20., color).absolute().left(px(-3.)).top(px(-3.));
        let pointer = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .opacity(if agent.is_bright { 1. } else { 0.35 })
            .children(ping)
            .child(mark(Icon::MousePointerFilled, theme().background))
            .child(mark(Icon::MousePointer, theme().primary));
        Some(pointer)
    }

    /// Something that lies over the whole page.
    pub(super) fn over(content: impl IntoElement) -> Div {
        div()
            .absolute()
            .inset_0()
            .occlude()
            .bg(theme().background)
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(content)
    }

    /// What shows where the picture of the page would be when there is nothing else to say.
    pub(super) fn words(text: impl IntoElement) -> Div {
        div()
            .flex()
            .size_full()
            .items_center()
            .justify_center()
            .p(px(16.))
            .text_center()
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(fade(theme().muted, 1.))
            .child(div().max_w(px(384.)).child(text))
    }
}

impl EntityInputHandler for BrowserView {
    fn text_for_range(
        &mut self,
        _: Range<usize>,
        _: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        None
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let end = self.composing.encode_utf16().count();
        Some(UTF16Selection { range: end..end, reversed: false })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        (!self.composing.is_empty()).then(|| 0..self.composing.encode_utf16().count())
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.composing.clear();
    }

    /// Only an input method writes this way. Keys go to the page as they are.
    fn replace_text_in_range(&mut self, _: Option<Range<usize>>, text: &str, _: &mut Window, _: &mut Context<Self>) {
        self.composing.clear();
        let text: String = text.chars().filter(|character| !character.is_control()).collect();
        if !text.is_empty() {
            self.act(Input::Text { text });
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) {
        text.clone_into(&mut self.composing);
    }

    /// The server does not say where the page's caret is.
    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let ((left, top), _) = self.on_screen(self.gesture.at);
        Some(Bounds::new(bounds.origin + point(px(left), px(top)), size(px(1.), px(20.))))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_keep_their_shape() {
        let place = Bounds::new(point(px(100.), px(50.)), size(px(800.), px(600.)));
        assert_eq!(fitted(place, (800., 600.)), place);
        let phone = fitted(place, (300., 600.));
        assert_eq!(phone, Bounds::new(point(px(350.), px(50.)), size(px(300.), px(600.))));
        let wide = fitted(place, (1600., 600.));
        assert_eq!(wide, Bounds::new(point(px(100.), px(200.)), size(px(800.), px(300.))));
    }

    #[test]
    fn moves_join_when_nothing_gets_lost() {
        let wheel = |x, delta_y| Input::Wheel { x, y: 1., delta_x: 0., delta_y, modifiers: 0 };
        assert_eq!(joined(&wheel(1., 5.), &wheel(1., 7.)), Some(wheel(1., 12.)));
        assert!(joined(&wheel(1., 5.), &wheel(2., 7.)).is_none());
        let hover = |x, buttons| Input::Mouse {
            action: Press::Move,
            x,
            y: 0.,
            button: Button::None,
            buttons,
            click_count: 0,
            modifiers: 0,
        };
        assert_eq!(joined(&hover(1., 0), &hover(9., 0)), Some(hover(9., 0)));
        assert!(joined(&hover(1., 1), &hover(9., 0)).is_none());
        assert!(joined(&wheel(1., 5.), &hover(9., 0)).is_none());
    }
}
