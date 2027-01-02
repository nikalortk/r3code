//! A terminal: draws what its program writes, and passes on what is typed into it.

use std::{
    ops::Range,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, DispatchPhase, ElementInputHandler, EntityInputHandler,
    EventEmitter, FocusHandle, Font, FontFallbacks, FontFeatures, FontStyle, FontWeight, Hsla, InteractiveElement,
    IntoElement, KeyBinding, KeyDownEvent, Modifiers, ModifiersChangedEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, NoAction, ParentElement, Pixels, Point, Render, ScrollEvent, SharedString, Styled,
    Task, TextRun, UTF16Selection, Window, actions, canvas, div, fill, point, prelude::FluentBuilder, px, size,
};
use r3code_core::{
    client::{Client, Command, TerminalCommand, TerminalEvent},
    terminal::{
        Grid, Key, Launch,
        input::{self, Button, Held, Pointer},
        screen::{Cells, Cursor, Form, Frame, Link, Place, Rgb, Row, Run, Screen, Unit, Wish},
    },
};

use crate::{
    canvas::{Rect, paint_line},
    shapes,
    theme::{Fonts, hex, theme},
};

const TEXT: f32 = 12.;
/// How far a "g" goes below the line, by the size of the letters. Not every system tells.
const TAIL: f32 = 0.21;
/// Around everything that the program writes.
const PADDING: f32 = 4.;
/// Without a place on the screen yet, a terminal has the size that terminals always had.
const USUAL: Grid = Grid { cols: 80, rows: 24 };

const BAR: f32 = 6.;
const LOWEST_THUMB: f32 = 18.;
/// How close to the right edge the pointer takes hold of the bar.
const BAR_REACH: f32 = 10.;

const BLINK: Duration = Duration::from_millis(500);
/// The cursor stays after this many changes, which must be an even number.
const BLINKS: usize = 30;
/// How often a selection goes on to the next line while the pointer is outside.
const SCROLLS: Duration = Duration::from_millis(50);

const CONTEXT: Option<&str> = Some("Terminal");

/// Fonts with the symbols that prompts like to use.
const SYMBOLS: [&str; 9] = [
    "Symbols Nerd Font Mono",
    "Symbols Nerd Font",
    "JetBrainsMono Nerd Font",
    "JetBrainsMono NF",
    "FiraCode Nerd Font",
    "Hack Nerd Font",
    "MesloLGS NF",
    "CaskaydiaCove Nerd Font",
    "PowerlineSymbols",
];

actions!(terminal, [SplitRight, SplitDown, NewTerminal, CloseTerminal, NextTerminal, PreviousTerminal]);

/// T3 Code's shortcuts in terminals. This has to come after those for the whole window, because
/// some of them belong to the program here.
pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let ([right, down, new, close, next, previous], others) = (
        ["cmd-d", "cmd-shift-d", "cmd-n", "cmd-w", "cmd-shift-]", "cmd-shift-["],
        ["cmd-[", "cmd-]", "cmd-shift-o", "cmd-alt-n", "cmd-shift-m", "cmd-p", "cmd-shift-p", "cmd-t", "cmd-u"],
    );
    #[cfg(not(target_os = "macos"))]
    let ([right, down, new, close, next, previous], others) = (
        ["ctrl-d", "ctrl-shift-d", "ctrl-n", "ctrl-w", "ctrl-alt-]", "ctrl-alt-["],
        [
            "ctrl-[",
            "ctrl-]",
            "ctrl-shift-o",
            "ctrl-alt-n",
            "ctrl-shift-m",
            "ctrl-p",
            "ctrl-shift-p",
            "ctrl-t",
            "ctrl-u",
        ],
    );
    cx.bind_keys(others.map(|keys| KeyBinding::new(keys, NoAction, CONTEXT)));
    cx.bind_keys([
        KeyBinding::new(right, SplitRight, CONTEXT),
        KeyBinding::new(down, SplitDown, CONTEXT),
        KeyBinding::new(new, NewTerminal, CONTEXT),
        KeyBinding::new(close, CloseTerminal, CONTEXT),
        KeyBinding::new(next, NextTerminal, CONTEXT),
        KeyBinding::new(previous, PreviousTerminal, CONTEXT),
    ]);
}

/// What the window around a terminal has to know.
pub enum Notice {
    /// It gets the keys now.
    Focused,
    /// The user wants a menu at this place in the window.
    Menu(Point<Pixels>),
}

/// The size of a character, and how far below its top the letters stand.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Metrics {
    width: f32,
    height: f32,
    baseline: f32,
}

impl Metrics {
    fn new(window: &Window, cx: &App) -> Self {
        let system = window.text_system();
        let font = system.resolve_font(&Fonts::get(cx).code());
        let width = system.advance(font, px(TEXT), 'M').map_or(TEXT * 0.6, |advance| advance.width.into());
        let (above, below) = (f32::from(system.cap_height(font, px(TEXT))), TEXT * TAIL);
        let letters = above + below;
        let height = (TEXT * 1.35).round().max(letters.ceil());
        Self { width: width.max(1.), height, baseline: ((height - letters) / 2. + above).round() }
    }
}

/// What the pointer does for as long as its button is held.
enum Drag {
    Select,
    /// Moves the bar, which was taken hold of this far below its top.
    Scroll(f32),
    /// The program follows it. This is the last place that it was told about.
    Report(Button, Place),
}

pub struct TerminalView {
    key: Key,
    client: Client,
    launch: Launch,
    focus: FocusHandle,
    screen: Screen,
    metrics: Option<Metrics>,
    /// What fits into its place. Without one, it was not on the screen yet.
    room: Option<Grid>,
    /// The size that the program writes for. Others who have the terminal open share it.
    shared: Option<Grid>,
    /// Whether the client follows what it writes.
    is_followed: bool,
    bounds: Bounds<Pixels>,
    /// What was drawn last, as long as that is still right.
    frame: Option<Rc<Frame>>,
    had_keys: bool,
    has_caret: bool,
    _blink: Option<Task<()>>,
    /// Ends a pause that a program asked for, in case it forgets to.
    _pause: Option<Task<()>>,
    drag: Option<Drag>,
    /// Where the pointer is during a drag, and what scrolls while it is outside.
    pointer: Point<Pixels>,
    _scrolling: Option<Task<()>>,
    /// The wheel's movement that did not make up a whole line yet.
    wheel: f32,
    /// The link under the pointer, while the key that opens it is held.
    link: Option<Link>,
    /// What an input method is composing.
    composing: String,
}

impl EventEmitter<Notice> for TerminalView {}

impl TerminalView {
    pub fn new(client: Client, key: Key, launch: Launch, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |this, window, cx| {
            this.wake(window, cx);
            cx.emit(Notice::Focused);
        })
        .detach();
        cx.on_blur(&focus, window, |this, window, cx| this.wake(window, cx)).detach();
        cx.observe_window_activation(window, |this, window, cx| this.wake(window, cx)).detach();
        Self {
            key,
            client,
            launch,
            focus,
            screen: Screen::new(USUAL, theme().terminal),
            metrics: None,
            room: None,
            shared: None,
            is_followed: false,
            bounds: Bounds::default(),
            frame: None,
            had_keys: false,
            has_caret: false,
            _blink: None,
            _pause: None,
            drag: None,
            pointer: Point::default(),
            _scrolling: None,
            wheel: 0.,
            link: None,
            composing: String::new(),
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn send(&self, command: TerminalCommand) {
        self.client.send(Command::Terminal(self.key.clone(), command));
    }

    /// Nobody sees it for now. Once it is drawn again, it goes on where it was.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.is_followed) {
            self.send(TerminalCommand::Leave);
            // Otherwise it might be shown as it was without being drawn.
            cx.notify();
        }
    }

    /// Uses the fonts and colors that there are now.
    pub fn lay_out_again(&mut self, cx: &mut Context<Self>) {
        self.screen.set_palette(theme().terminal);
        self.metrics = None;
        self.changed(cx);
    }

    pub fn handle(&mut self, event: TerminalEvent, cx: &mut Context<Self>) {
        match event {
            TerminalEvent::Replaced(history) => self.screen.replace(&history),
            TerminalEvent::Output(output) => self.screen.write(&output),
            TerminalEvent::Resized(grid) => {
                self.shared = Some(grid);
                self.resize();
            }
            TerminalEvent::Problem(reason) => self.screen.write(&format!("\r\n[terminal] {reason}\r\n")),
            TerminalEvent::Ended => {}
        }
        for wish in self.screen.wishes() {
            match wish {
                Wish::Reply(text) => self.send(TerminalCommand::Write { text, is_reply: true }),
                Wish::Copy(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            }
        }
        self._pause = self.screen.held_until().map(|until| {
            let wait = until.saturating_duration_since(Instant::now());
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                _ = this.update(cx, |this, cx| {
                    this.screen.release();
                    this.changed(cx);
                });
            })
        });
        self.changed(cx);
    }

    fn changed(&mut self, cx: &mut Context<Self>) {
        self.frame = None;
        self.link = None;
        cx.notify();
    }

    fn resize(&mut self) {
        let Some(room) = self.room else { return };
        self.screen.resize(self.shared.map_or(room, |shared| shared.within(room)));
        self.frame = None;
    }

    /// Finds out how much fits into its place, and tells the program.
    fn fit(&mut self, bounds: Bounds<Pixels>, window: &Window, cx: &App) {
        self.bounds = bounds;
        let metrics = *self.metrics.get_or_insert_with(|| Metrics::new(window, cx));
        let inside = [bounds.size.width, bounds.size.height].map(|space| f32::from(space) - 2. * PADDING);
        let grid = Grid::of((inside[0], inside[1]), (metrics.width, metrics.height));
        let has_changed = self.room != Some(grid);
        if has_changed {
            self.room = Some(grid);
            self.screen.set_cell((metrics.width, metrics.height));
            self.resize();
        }
        if !self.is_followed {
            self.is_followed = true;
            self.send(TerminalCommand::Open { launch: self.launch.clone(), grid });
        } else if has_changed {
            self.send(TerminalCommand::Resize(grid));
        }
    }

    /// Shows the cursor and lets it blink, until nothing has happened for a while.
    fn wake(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.has_caret = self.focus.is_focused(window) && window.is_window_active();
        self._blink = self.has_caret.then(|| {
            cx.spawn(async move |this, cx| {
                for _ in 0..BLINKS {
                    cx.background_executor().timer(BLINK).await;
                    let blink = |this: &mut Self, cx: &mut Context<Self>| {
                        this.has_caret = !this.has_caret;
                        cx.notify();
                    };
                    if this.update(cx, blink).is_err() {
                        return;
                    }
                }
            })
        });
        cx.notify();
    }

    /// Passes on what the user typed or pasted.
    fn write(&mut self, text: String, window: &Window, cx: &mut Context<Self>) {
        self.screen.scroll_to_end();
        self.screen.deselect();
        self.send(TerminalCommand::Write { text, is_reply: false });
        self.changed(cx);
        self.wake(window, cx);
    }

    pub fn has_selection(&self) -> bool {
        self.screen.selected().is_some()
    }

    /// Whether what the program writes now is further down.
    pub fn is_scrolled(&self) -> bool {
        self.frame.as_ref().is_some_and(|frame| frame.below > 0)
    }

    pub fn copy(&self, cx: &mut Context<Self>) {
        if let Some(text) = self.screen.selected() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    pub fn paste(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()).filter(|text| !text.is_empty()) {
            self.write(input::paste(&text, self.screen.mode()), window, cx);
        }
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        self.screen.select_all();
        self.changed(cx);
    }

    pub fn scroll_to_end(&mut self, cx: &mut Context<Self>) {
        self.screen.scroll_to_end();
        self.changed(cx);
    }

    fn scroll(&mut self, rows: i32, cx: &mut Context<Self>) {
        self.screen.scroll(rows);
        self.changed(cx);
    }

    /// Does what a key means to the terminal itself. Returns whether it means anything.
    fn on_own_key(&mut self, key: &str, held: Modifiers, window: &Window, cx: &mut Context<Self>) -> bool {
        let Modifiers { control, alt, shift, platform, .. } = held;
        let is_mac = cfg!(target_os = "macos");
        let only_shift = shift && !control && !alt && !platform;
        let with_both = if is_mac { platform && !control && !alt && !shift } else { control && shift && !alt };
        let only_control = control && !shift && !alt && !platform;
        let has_history = !self.screen.is_alternate();
        let page = self.screen.grid().rows.saturating_sub(1).max(1).into();
        match key {
            "c" if with_both => self.copy(cx),
            "insert" if only_control => self.copy(cx),
            // What is selected goes first, and after that the key stops the program again.
            "c" if only_control && !is_mac && self.has_selection() => {
                self.copy(cx);
                self.screen.deselect();
                self.changed(cx);
            }
            "v" if with_both => self.paste(window, cx),
            "insert" if only_shift => self.paste(window, cx),
            "a" if with_both => self.select_all(cx),
            "pageup" if only_shift && has_history => self.scroll(-page, cx),
            "pagedown" if only_shift && has_history => self.scroll(page, cx),
            "home" if with_both && has_history => self.scroll(i32::MIN / 2, cx),
            "end" if with_both && has_history => self.scroll_to_end(cx),
            _ => return false,
        }
        true
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.composing.is_empty() {
            return;
        }
        let stroke = &event.keystroke;
        let held = stroke.modifiers;
        if !self.on_own_key(&stroke.key, held, window, cx) {
            if held.platform {
                return;
            }
            let held = Held { shift: held.shift, alt: held.alt, control: held.control };
            // Plain text goes on to the input method, and comes back from there.
            let Some(text) = input::key(&stroke.key, stroke.key_char.as_deref(), held, self.screen.mode()) else {
                return;
            };
            self.write(text, window, cx);
        }
        cx.stop_propagation();
    }

    /// The upper left corner of the first character. Once there is a history, the last line is
    /// always at the lower edge.
    fn origin(&self, metrics: Metrics) -> (f32, f32) {
        let has_history = self.frame.as_ref().is_some_and(|frame| frame.above + frame.below > 0);
        let rows = f32::from(self.screen.grid().rows) * metrics.height;
        let rest = f32::from(self.bounds.size.height) - 2. * PADDING - rows;
        (PADDING, PADDING + if has_history { rest.max(0.) } else { 0. })
    }

    /// The character at a position in the window, and whether that is on its right half. Outside,
    /// it is the closest one.
    fn place_at(&self, position: Point<Pixels>) -> Option<(Place, bool)> {
        let metrics = self.metrics?;
        let (left, top) = self.origin(metrics);
        let x = (f32::from(position.x - self.bounds.left()) - left) / metrics.width;
        let y = (f32::from(position.y - self.bounds.top()) - top) / metrics.height;
        let Grid { cols, rows } = self.screen.grid();
        let column = (x.max(0.) as usize).min(usize::from(cols) - 1);
        let row = (y.max(0.) as usize).min(usize::from(rows) - 1);
        Some((Place { column, row }, x - column as f32 >= 0.5))
    }

    /// Tells the program about the pointer, if it wants to know. With one of these keys, the
    /// pointer is for the terminal itself.
    fn report(&self, pointer: Pointer, place: Place, held: Modifiers) -> bool {
        if held.shift || held.control || held.platform {
            return false;
        }
        let held = Held { shift: held.shift, alt: held.alt, control: held.control };
        let sent = input::pointer(pointer, (place.column, place.row), held, self.screen.mode());
        let is_sent = sent.is_some();
        if let Some(text) = sent {
            self.send(TerminalCommand::Write { text, is_reply: false });
        }
        is_sent
    }

    /// The bar on the right, as its thumb's top and height, unless everything fits.
    fn thumb(&self) -> Option<(f32, f32)> {
        let frame = self.frame.as_ref()?;
        let hidden = (frame.above + frame.below) as f32;
        if hidden == 0. || self.screen.is_alternate() {
            return None;
        }
        let (track, rows) = (self.track(), f32::from(self.screen.grid().rows));
        let height = (track * rows / (rows + hidden)).max(LOWEST_THUMB).min(track);
        Some(((track - height) * frame.above as f32 / hidden, height))
    }

    fn track(&self) -> f32 {
        f32::from(self.bounds.size.height) - 2. * PADDING
    }

    fn on_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((place, is_right)) = self.place_at(event.position) else { return };
        self.pointer = event.position;
        if let Some((top, height)) = self.thumb()
            && self.bounds.right() - event.position.x <= px(BAR_REACH)
        {
            let pointer = f32::from(event.position.y - self.bounds.top()) - PADDING;
            let is_on_thumb = (top..top + height).contains(&pointer);
            self.drag = Some(Drag::Scroll(if is_on_thumb { pointer - top } else { height / 2. }));
            self.follow_pointer(cx);
            return;
        }
        if let Some(link) = self.link.as_ref().filter(|_| opens_links(event.modifiers)) {
            cx.open_url(&link.url);
            return;
        }
        if self.report(Pointer::Press(Button::Left), place, event.modifiers) {
            self.drag = Some(Drag::Report(Button::Left, place));
            return;
        }
        self.drag = Some(Drag::Select);
        let unit = match event.click_count {
            0 | 1 => Unit::Character,
            2 => Unit::Word,
            _ => Unit::Line,
        };
        if event.modifiers.shift && event.click_count <= 1 && self.has_selection() {
            self.screen.select_to(place, is_right);
        } else {
            self.screen.select(unit, place, is_right);
        }
        self.changed(cx);
    }

    fn on_middle_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((place, _)) = self.place_at(event.position) else { return };
        if self.report(Pointer::Press(Button::Middle), place, event.modifiers) {
            self.drag = Some(Drag::Report(Button::Middle, place));
            cx.notify();
            return;
        }
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()).filter(|text| !text.is_empty()) {
            self.write(input::paste(&text, self.screen.mode()), window, cx);
        }
    }

    fn on_right_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        let Some((place, _)) = self.place_at(event.position) else { return };
        if self.report(Pointer::Press(Button::Right), place, event.modifiers) {
            self.drag = Some(Drag::Report(Button::Right, place));
            cx.notify();
        } else {
            cx.emit(Notice::Menu(event.position));
        }
    }

    /// The pointer has moved with a button held.
    fn on_drag(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        self.pointer = event.position;
        if event.pressed_button.is_none() {
            // It was let go where the window could not see it.
            self.drag = None;
            self._scrolling = None;
            cx.notify();
            return;
        }
        if let Some(Drag::Report(button, last)) = self.drag
            && let Some((place, _)) = self.place_at(event.position)
        {
            if place != last {
                self.report(Pointer::Move(Some(button)), place, event.modifiers);
                self.drag = Some(Drag::Report(button, place));
            }
            return;
        }
        self.follow_pointer(cx);
    }

    fn follow_pointer(&mut self, cx: &mut Context<Self>) {
        match self.drag {
            Some(Drag::Select) => {
                let Some((place, is_right)) = self.place_at(self.pointer) else { return };
                self.screen.select_to(place, is_right);
                let outside = self.pointer.y < self.bounds.top() || self.pointer.y > self.bounds.bottom();
                match &self._scrolling {
                    None if outside => self._scrolling = Some(Self::keep_scrolling(cx)),
                    Some(_) if !outside => self._scrolling = None,
                    _ => {}
                }
                self.changed(cx);
            }
            Some(Drag::Scroll(held_at)) => {
                let (Some((_, height)), Some(frame)) = (self.thumb(), &self.frame) else { return };
                let room = (self.track() - height).max(1.);
                let top = f32::from(self.pointer.y - self.bounds.top()) - PADDING - held_at;
                let hidden = (frame.above + frame.below) as f32;
                let above = (hidden * (top / room).clamp(0., 1.)).round();
                self.screen.scroll_to((hidden - above) as usize);
                self.changed(cx);
            }
            Some(Drag::Report(..)) | None => {}
        }
    }

    fn keep_scrolling(cx: &Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(SCROLLS).await;
                let scroll = |this: &mut Self, cx: &mut Context<Self>| {
                    this.screen.scroll(if this.pointer.y < this.bounds.top() { -1 } else { 1 });
                    this.follow_pointer(cx);
                };
                if this.update(cx, scroll).is_err() {
                    return;
                }
            }
        })
    }

    fn on_release(&mut self, event: &MouseUpEvent, cx: &mut Context<Self>) {
        self._scrolling = None;
        match self.drag.take() {
            Some(Drag::Report(button, last)) => {
                let place = self.place_at(event.position).map_or(last, |(place, _)| place);
                self.report(Pointer::Release(button), place, event.modifiers);
            }
            // Where there is a second clipboard, it holds what was selected last.
            #[cfg(any(target_os = "linux", target_os = "freebsd"))]
            Some(Drag::Select) => {
                if let Some(text) = self.screen.selected() {
                    cx.write_to_primary(ClipboardItem::new_string(text));
                }
            }
            _ => {}
        }
        cx.notify();
    }

    /// The pointer has moved without a button held.
    fn on_hover(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.drag.is_some() || event.pressed_button.is_some() {
            return;
        }
        let before = std::mem::replace(&mut self.pointer, event.position);
        self.find_link(event.modifiers, cx);
        let places = [before, event.position].map(|position| self.place_at(position).map(|(place, _)| place));
        if let [before, Some(place)] = places
            && before != Some(place)
        {
            self.report(Pointer::Move(None), place, event.modifiers);
        }
    }

    fn on_modifiers(&mut self, event: &ModifiersChangedEvent, _: &mut Window, cx: &mut Context<Self>) {
        self.find_link(event.modifiers, cx);
    }

    fn find_link(&mut self, held: Modifiers, cx: &mut Context<Self>) {
        let is_wanted = opens_links(held) && self.bounds.contains(&self.pointer);
        let place = self.place_at(self.pointer).filter(|_| is_wanted);
        let link = place.and_then(|(place, _)| self.screen.link_at(place));
        if self.link != link {
            self.link = link;
            cx.notify();
        }
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(metrics) = self.metrics else { return };
        cx.stop_propagation();
        let moved = self.wheel - f32::from(event.delta.pixel_delta(px(metrics.height)).y) / metrics.height;
        let rows = moved.trunc();
        self.wheel = moved - rows;
        let rows = rows as i32;
        if rows == 0 {
            return;
        }
        if self.screen.wants_pointer() && !event.modifiers.shift {
            let Some((place, _)) = self.place_at(event.position) else { return };
            let button = if rows < 0 { Button::WheelUp } else { Button::WheelDown };
            for _ in 0..rows.unsigned_abs() {
                self.report(Pointer::Press(button), place, event.modifiers);
            }
        } else if self.screen.is_alternate() {
            self.send(TerminalCommand::Write { text: input::scroll(rows, self.screen.mode()), is_reply: false });
        } else {
            self.scroll(rows, cx);
        }
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(metrics) = self.metrics else { return };
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx);
        let has_keys = self.focus.is_focused(window) && window.is_window_active();
        if self.had_keys != has_keys {
            self.had_keys = has_keys;
            self.frame = None;
        }
        let frame = self.frame.get_or_insert_with(|| Rc::new(self.screen.frame(has_keys))).clone();
        let painter = Painter::new(metrics, bounds, self.origin(metrics), window, cx);
        window.paint_quad(fill(bounds, color(frame.background)));
        for (index, row) in frame.rows.iter().enumerate() {
            painter.fills(index, &row.fills, window);
        }
        for Cells { row, columns } in &frame.selected {
            window.paint_quad(fill(painter.cells(*row, columns), theme().terminal_selection));
        }
        for (index, row) in frame.rows.iter().enumerate() {
            painter.row(index, row, window, cx);
        }
        for Cells { row, columns } in self.link.iter().flat_map(|link| &link.cells) {
            painter.line(*row, columns, false, color(theme().terminal.foreground), window);
        }
        if let Some(cursor) = &frame.cursor
            && !self.composing.is_empty()
        {
            painter.composing(cursor.at, &self.composing, color(frame.background), window, cx);
        } else if let Some(cursor) = frame.cursor.as_ref().filter(|_| self.has_caret || !has_keys) {
            painter.cursor(cursor, window, cx);
        }
        if let Some((top, height)) = self.thumb() {
            let place = Rect::new(f32::from(bounds.size.width) - BAR, PADDING + top, BAR - 2., height);
            let corner = px(theme().circle(BAR - 2.));
            window.paint_quad(fill(place.at(bounds.origin), theme().scroll_thumb).corner_radii(corner));
        }
        if self.drag.is_some() {
            // Also when the pointer has left the terminal.
            let view = cx.weak_entity();
            window.on_mouse_event({
                let view = view.clone();
                move |event: &MouseMoveEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble {
                        _ = view.update(cx, |this, cx| this.on_drag(event, cx));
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
}

/// Whether a click opens links with these keys held.
fn opens_links(held: Modifiers) -> bool {
    !held.shift && !held.alt && if cfg!(target_os = "macos") { held.platform } else { held.control }
}

impl Render for TerminalView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = cx.entity();
        let fit = {
            let view = view.clone();
            move |bounds, window: &mut Window, cx: &mut App| view.update(cx, |view, cx| view.fit(bounds, window, cx))
        };
        let paint = move |bounds, (), window: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| view.paint(bounds, window, cx))
        };
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .map(|view| if self.link.is_some() { view.cursor_pointer() } else { view.cursor(CursorStyle::IBeam) })
            .on_key_down(cx.listener(Self::on_key))
            .on_modifiers_changed(cx.listener(Self::on_modifiers))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_press))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_press))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_press))
            .on_mouse_move(cx.listener(Self::on_hover))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(canvas(fit, paint).size_full())
    }
}

fn color(Rgb(red, green, blue): Rgb) -> Hsla {
    hex(u32::from_be_bytes([0, red, green, blue]))
}

/// Knows where each character is.
struct Painter {
    metrics: Metrics,
    /// The first character's upper left corner in the window.
    left: f32,
    top: f32,
    scale: f32,
    font: Font,
}

impl Painter {
    fn new(metrics: Metrics, bounds: Bounds<Pixels>, (left, top): (f32, f32), window: &Window, cx: &App) -> Self {
        let mut font = Fonts::get(cx).code();
        // Each character has a cell for itself.
        font.features = FontFeatures::disable_ligatures();
        font.fallbacks = Some(FontFallbacks::from_fonts(SYMBOLS.map(String::from).into()));
        let (left, top) = (f32::from(bounds.left()) + left, f32::from(bounds.top()) + top);
        Self { metrics, left, top, scale: window.scale_factor(), font }
    }

    /// Rows begin on whole pixels of the screen, so that nothing shows between them.
    fn top_of(&self, row: usize) -> f32 {
        ((self.top + row as f32 * self.metrics.height) * self.scale).round() / self.scale
    }

    fn left_of(&self, column: usize) -> f32 {
        self.left + column as f32 * self.metrics.width
    }

    fn rect(&self, row: usize, columns: &Range<usize>) -> Rect {
        let (left, top) = (self.left_of(columns.start), self.top_of(row));
        Rect::new(left, top, self.left_of(columns.end) - left, self.top_of(row + 1) - top)
    }

    fn cells(&self, row: usize, columns: &Range<usize>) -> Bounds<Pixels> {
        let mut rect = self.rect(row, columns);
        let snap = |x: f32| (x * self.scale).round() / self.scale;
        let right = snap(rect.x + rect.width);
        rect.x = snap(rect.x);
        rect.width = right - rect.x;
        rect.at(Point::default())
    }

    fn fills(&self, row: usize, fills: &[(Range<usize>, Rgb)], window: &mut Window) {
        for (columns, filled) in fills {
            window.paint_quad(fill(self.cells(row, columns), color(*filled)));
        }
    }

    fn row(&self, index: usize, row: &Row, window: &mut Window, cx: &mut App) {
        for run in &row.runs {
            self.run(index, run, window, cx);
        }
        for shape in &row.shapes {
            let place = self.rect(index, &shape.columns);
            shapes::paint(shape.character, place, self.metrics.height, color(shape.color), window);
        }
        for rule in &row.rules {
            self.line(index, &rule.columns, rule.is_through, color(rule.color), window);
        }
    }

    fn run(&self, row: usize, run: &Run, window: &mut Window, cx: &mut App) {
        let mut font = self.font.clone();
        if run.is_bold {
            font.weight = FontWeight::BOLD;
        }
        if run.is_italic {
            font.style = FontStyle::Italic;
        }
        // A run that is twice as wide as it is long has wide characters.
        let count = run.text.chars().count().max(1);
        let width = if run.columns.len() >= 2 * count { 2. } else { 1. } * self.metrics.width;
        self.text(row, run.columns.start, run.text.clone().into(), font, color(run.color), width, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &self,
        row: usize,
        column: usize,
        text: SharedString,
        font: Font,
        color: Hsla,
        width: f32,
        window: &mut Window,
        cx: &mut App,
    ) {
        let look =
            TextRun { len: text.len(), font, color, background_color: None, underline: None, strikethrough: None };
        let line = window.text_system().shape_line(text, px(TEXT), &[look], Some(px(width)));
        let top = self.top_of(row) + self.metrics.baseline - f32::from(line.ascent);
        paint_line(&line, point(px(self.left_of(column)), px(top)), window, cx);
    }

    /// A line below characters, or through them.
    fn line(&self, row: usize, columns: &Range<usize>, is_through: bool, color: Hsla, window: &mut Window) {
        let height = self.metrics.height;
        let below = if is_through { (height * 0.55).round() } else { height - 2. };
        let mut bounds = self.cells(row, columns);
        bounds.origin.y += px(below);
        bounds.size.height = px(1.);
        window.paint_quad(fill(bounds, color));
    }

    fn cursor(&self, cursor: &Cursor, window: &mut Window, cx: &mut App) {
        let Cursor { at, form, width, .. } = *cursor;
        let (color, mut bounds) = (color(cursor.color), self.cells(at.row, &(at.column..at.column + width)));
        match form {
            Form::Block => {
                window.paint_quad(fill(bounds, color));
                self.row(at.row, &cursor.covered, window, cx);
            }
            Form::Hollow => {
                let Bounds { origin, size: whole } = bounds;
                let line = px(1.);
                let (right, lower) = (origin.x + whole.width - line, origin.y + whole.height - line);
                for side in [
                    Bounds::new(origin, size(whole.width, line)),
                    Bounds::new(point(origin.x, lower), size(whole.width, line)),
                    Bounds::new(origin, size(line, whole.height)),
                    Bounds::new(point(right, origin.y), size(line, whole.height)),
                ] {
                    window.paint_quad(fill(side, color));
                }
            }
            Form::Beam => {
                bounds.size.width = px(2.);
                window.paint_quad(fill(bounds, color));
            }
            Form::Underline => {
                bounds.origin.y += bounds.size.height - px(2.);
                bounds.size.height = px(2.);
                window.paint_quad(fill(bounds, color));
            }
        }
    }

    /// What an input method is composing, on top of what comes after the cursor.
    fn composing(&self, at: Place, text: &str, back: Hsla, window: &mut Window, cx: &mut App) {
        let front = color(theme().terminal.foreground);
        let font = self.font.clone();
        let look = TextRun {
            len: text.len(),
            font: font.clone(),
            color: front,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let text = SharedString::new(text);
        let line = window.text_system().shape_line(text, px(TEXT), &[look], None);
        let columns = (f32::from(line.width) / self.metrics.width).ceil() as usize;
        let columns = at.column..at.column + columns.max(1);
        window.paint_quad(fill(self.cells(at.row, &columns), back));
        let top = self.top_of(at.row) + self.metrics.baseline - f32::from(line.ascent);
        paint_line(&line, point(px(self.left_of(at.column)), px(top)), window, cx);
        self.line(at.row, &columns, false, front, window);
    }
}

/// Input methods only need to know what they are composing. What is on the screen is not theirs to
/// change.
impl EntityInputHandler for TerminalView {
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

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.composing.clear();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.composing.clear();
        // Keys without a meaning here come as characters that can't be seen.
        let text: String = text.chars().filter(|character| !character.is_control()).collect();
        if text.is_empty() {
            cx.notify();
        } else {
            self.write(text, window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _: Option<Range<usize>>,
        text: &str,
        _: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        text.clone_into(&mut self.composing);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        _: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (metrics, cursor) = (self.metrics?, self.frame.as_ref()?.cursor.as_ref()?);
        let (left, top) = self.origin(metrics);
        let place = Rect::new(
            left + cursor.at.column as f32 * metrics.width,
            top + cursor.at.row as f32 * metrics.height,
            metrics.width,
            metrics.height,
        );
        Some(place.at(bounds.origin))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}
