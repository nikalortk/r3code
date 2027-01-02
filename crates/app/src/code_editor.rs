//! Shows a file's text with line numbers and the colours of its language, and lets the user change
//! it. Only the lines in view are laid out and painted, however long the file is.

use std::{
    ops::Range,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    App, Bounds, ClipboardItem, Context, DispatchPhase, ElementInputHandler, EntityInputHandler, EventEmitter,
    FocusHandle, InteractiveElement, IntoElement, KeyBinding, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollEvent, ShapedLine, SharedString, Styled, Task,
    UTF16Selection, Window, actions, canvas, div, fill, point, px, size,
};
use r3code_core::{
    draft::{Draft, Edited, Selection, Step},
    files::{
        indent,
        lines::{Lines, Measure, Row},
        tabs::Spread,
    },
    highlight::Colored,
};

use crate::{
    canvas::{Rect, paint_line, paint_selection},
    editor::{BLINK, BLINKS, Copy, Cut, Erase, Move, NewLine, Paste, Redo, SelectAll, Submit, Target, Undo},
    text::{self, Type, run, wrap_code},
    theme::{Fonts, fade, theme},
};

const SIZE: f32 = 13.;
pub const LINE: f32 = 20.;
/// Above the first line and below the last one.
const PADDING: f32 = 8.;
/// On both sides of the line numbers.
const NUMBER_GAP: f32 = 16.;
/// Even short files have room for this many digits.
const LEAST_DIGITS: usize = 3;
/// Of the bars that say how far the text is scrolled.
const BAR: f32 = 6.;
/// How close to the edge the pointer can take hold of them.
const BAR_REACH: f32 = 10.;
const SHORTEST_THUMB: f32 = 24.;
/// Without word wrap, lines still break after this many letters. Nobody reads that far to the
/// right, and laying out more would take too long.
const LONGEST_ROW: f32 = 4096.;
/// Colours wait until the user makes a pause, as working them out again takes a moment.
const COLOR_PAUSE: Duration = Duration::from_millis(80);

actions!(code, [Indent, Outdent, PageUp, PageDown, SelectPageUp, SelectPageDown, Save]);

pub fn bind_keys(cx: &mut App) {
    const CONTEXT: Option<&str> = Some("Code");
    cx.bind_keys([
        KeyBinding::new("tab", Indent, CONTEXT),
        KeyBinding::new("shift-tab", Outdent, CONTEXT),
        KeyBinding::new("pageup", PageUp, CONTEXT),
        KeyBinding::new("pagedown", PageDown, CONTEXT),
        KeyBinding::new("shift-pageup", SelectPageUp, CONTEXT),
        KeyBinding::new("shift-pagedown", SelectPageDown, CONTEXT),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-s" } else { "ctrl-s" }, Save, CONTEXT),
    ]);
}

pub enum CodeEvent {
    /// The user changed the text.
    Changed,
    /// The user does not want to wait until it is saved.
    Save,
    /// The user wants a menu at this place in the window.
    Menu(Point<Pixels>),
    /// The user clicked or typed here.
    Used,
}

enum Drag {
    /// A selection that follows the pointer.
    Select {
        /// More than one click selects words, and even more lines.
        clicks: usize,
        /// What the clicks were on, which stays selected.
        start: Range<usize>,
    },
    /// One of the bars, and where on its thumb the pointer took hold of it.
    Scroll { is_down: bool, hold: f32 },
}

pub struct CodeEditor {
    focus: FocusHandle,
    draft: Draft,
    language: String,
    lines: Lines,
    colored: Colored,
    /// What all lines move in by.
    indent: &'static str,
    /// Lines of files from Windows end with this, too. It comes back when they are saved.
    has_returns: bool,
    is_read_only: bool,
    wraps: bool,
    /// Of a letter. All of them are equally wide.
    advance: f32,
    /// The room that lines had when they were broken.
    room: f32,
    /// How far the text is scrolled to the left and up.
    scroll: (f32, f32),
    /// A line to show in the middle as soon as there is a place for it.
    revealed: Option<Range<usize>>,
    /// Lines that something points at, from 0.
    marked: Option<Range<usize>>,
    /// The distance from the left that the caret keeps while it moves up and down.
    column: Option<f32>,
    drag: Option<Drag>,
    /// Where it is in the window.
    bounds: Bounds<Pixels>,
    has_caret: bool,
    _blink: Option<Task<()>>,
    _coloring: Task<()>,
}

impl EventEmitter<CodeEvent> for CodeEditor {}

impl CodeEditor {
    pub fn new(
        text: &str,
        language: String,
        is_read_only: bool,
        wraps: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe_window_activation(window, |this, window, cx| this.wake(window, cx)).detach();
        let mut editor = Self {
            focus: cx.focus_handle(),
            draft: Draft::default(),
            language,
            lines: Lines::new("", &mut |_| Measure::default()),
            colored: Colored::default(),
            indent: "",
            has_returns: false,
            is_read_only,
            wraps,
            advance: advance(window, cx),
            room: 0.,
            scroll: (0., 0.),
            revealed: None,
            marked: None,
            column: None,
            drag: None,
            bounds: Bounds::default(),
            has_caret: false,
            _blink: None,
            _coloring: Task::ready(()),
        };
        editor.set_text(text, window, cx);
        editor
    }

    /// Shows another text, as someone else has changed the file. There is nothing to undo then.
    pub fn set_text(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        // With two kinds of line ends, the returns stay in the text, or saving would change them.
        let ends = text.matches('\n').count();
        self.has_returns = ends > 0 && text.matches("\r\n").count() == ends;
        let text = if self.has_returns { text.replace("\r\n", "\n") } else { text.to_owned() };
        let selection = self.draft.selection();
        self.draft = Draft::new(text);
        self.draft.select(selection);
        self.indent = indent::unit(self.draft.text());
        self.colored = Colored::default();
        self.colored.change(&(0..0), self.draft.text().len());
        self.break_lines(window, cx);
        self.color(Duration::ZERO, cx);
        cx.notify();
    }

    /// The text as the file has it.
    pub fn text(&self) -> Arc<str> {
        let text = self.draft.text();
        if self.has_returns { text.replace('\n', "\r\n").into() } else { text.into() }
    }

    pub fn set_read_only(&mut self, is_read_only: bool) {
        self.is_read_only = is_read_only;
    }

    pub fn set_wraps(&mut self, wraps: bool, window: &Window, cx: &mut Context<Self>) {
        if self.wraps != wraps {
            self.wraps = wraps;
            self.keep_top(|this| this.break_lines(window, cx));
            self.scroll.0 = 0.;
            cx.notify();
        }
    }

    /// Uses the fonts and colors that there are now.
    pub fn lay_out_again(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.advance = advance(window, cx);
        self.keep_top(|this| this.break_lines(window, cx));
        cx.notify();
    }

    /// Shows some lines, which count from 1, in the middle.
    pub fn reveal(&mut self, lines: Range<u32>, cx: &mut Context<Self>) {
        let last = self.lines.count() - 1;
        let [first, end] = [lines.start, lines.end].map(|line| (line.saturating_sub(1) as usize).min(last + 1));
        let first = first.min(last);
        self.marked = Some(first..end.max(first + 1));
        self.revealed = self.marked.clone();
        self.draft.select(Selection::at(self.lines.start(first)));
        cx.notify();
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.wake(window, cx);
    }

    pub fn has_selection(&self) -> bool {
        !self.draft.selection().is_empty()
    }

    pub fn is_read_only(&self) -> bool {
        self.is_read_only
    }

    /// Shows the caret and lets it blink, until nothing has happened for a while.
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

    /// The room that a line has before it goes on below.
    fn row_width(&self) -> f32 {
        let longest = LONGEST_ROW * self.advance;
        if self.wraps && self.room > 0. { self.room.min(longest) } else { longest }
    }

    fn break_lines(&mut self, window: &Window, cx: &App) {
        let (width, advance) = (self.row_width(), self.advance);
        let fonts = Fonts::get(cx);
        self.lines = Lines::new(self.draft.text(), &mut |line| measure(line, width, advance, window, fonts));
    }

    /// Does something to the rows, and then shows the same line at the top as before.
    fn keep_top(&mut self, change: impl FnOnce(&mut Self)) {
        let (row, rest) = ((self.scroll.1 / LINE) as usize, self.scroll.1 % LINE);
        let place = self.lines.row(row).range.start.min(self.draft.text().len());
        change(self);
        self.scroll.1 = self.lines.row_of(place) as f32 * LINE + rest;
        self.limit_scroll();
    }

    /// Works out the colours in the background. Until then, they move along with the text.
    fn color(&mut self, pause: Duration, cx: &mut Context<Self>) {
        let language = self.language.clone();
        self._coloring = cx.spawn(async move |this, cx| {
            // A change in the meantime starts this over.
            cx.background_executor().timer(pause).await;
            let Ok(text) = this.update(cx, |this, _| this.draft.text().to_owned()) else { return };
            let colored = cx.background_executor().spawn(async move { Colored::of_file(&language, &text) }).await;
            _ = this.update(cx, |this, cx| {
                this.colored = colored;
                cx.notify();
            });
        });
    }

    fn changed(&mut self, edited: &Edited, window: &Window, cx: &mut Context<Self>) {
        let (width, advance) = (self.row_width(), self.advance);
        let mut lines = std::mem::replace(&mut self.lines, Lines::new("", &mut |_| Measure::default()));
        let fonts = Fonts::get(cx);
        let mut measure = |line: &str| measure(line, width, advance, window, fonts);
        lines.change(self.draft.text(), &edited.removed, edited.added, &mut measure);
        self.lines = lines;
        self.colored.change(&edited.removed, edited.added);
        self.marked = None;
        self.color(COLOR_PAUSE, cx);
        window.notify_text_input_changed(&self.focus);
        cx.emit(CodeEvent::Changed);
        self.moved(window, cx);
    }

    fn moved(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.emit(CodeEvent::Used);
        self.column = None;
        self.show_caret(window, cx);
    }

    fn write(&mut self, range: Range<usize>, text: &str, window: &Window, cx: &mut Context<Self>) {
        if self.is_read_only || (range.is_empty() && text.is_empty()) {
            return;
        }
        self.draft.replace(range.clone(), text, Instant::now());
        self.changed(&Edited { removed: range, added: text.len() }, window, cx);
    }

    /// What the line numbers take up.
    fn gutter(&self) -> f32 {
        let digits = (self.lines.count().ilog10() as usize + 1).max(LEAST_DIGITS);
        digits as f32 * self.advance + 2. * NUMBER_GAP
    }

    /// The room for text.
    fn view(&self) -> (f32, f32) {
        let size = self.bounds.size;
        ((f32::from(size.width) - self.gutter() - BAR - 6.).max(self.advance), size.height.into())
    }

    fn text_height(&self) -> f32 {
        self.lines.rows() as f32 * LINE + 2. * PADDING
    }

    /// How far it can be scrolled to the left and up.
    fn furthest(&self) -> (f32, f32) {
        let (width, height) = self.view();
        let sideways = if self.wraps { 0. } else { self.lines.width() + 2. * self.advance - width };
        (sideways.max(0.), (self.text_height() - height).max(0.))
    }

    fn limit_scroll(&mut self) {
        let (left, top) = self.furthest();
        self.scroll = (self.scroll.0.clamp(0., left), self.scroll.1.clamp(0., top));
    }

    /// Scrolls to the line with the caret.
    fn show_caret(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (left, top) = self.position(self.draft.selection().head, window, cx);
        let (width, height) = self.view();
        if height > LINE {
            self.scroll.1 = self.scroll.1.clamp(top + LINE + PADDING - height, (top - PADDING).max(0.));
        }
        if !self.wraps {
            // Some of what is next to it shows, too.
            let margin = (4. * self.advance).min(width / 4.);
            self.scroll.0 = self.scroll.0.clamp(left + margin - width, (left - margin).max(0.));
        }
        self.limit_scroll();
        window.notify_text_selection_changed(&self.focus);
        self.wake(window, cx);
    }

    /// A row's text with spaces for its tabs. What of a line is above a row moves no tabs in it.
    fn spread(&self, row: &Row) -> Spread<'_> {
        Spread::new(&self.draft.text()[row.range.clone()])
    }

    fn shape(&self, spread: &Spread, window: &Window, cx: &App) -> ShapedLine {
        look().shape_code(&spread.text, window, Fonts::get(cx))
    }

    /// Where a place in the text is, from the left end of its row, and from the top of everything.
    fn position(&self, place: usize, window: &Window, cx: &App) -> (f32, f32) {
        let index = self.lines.row_of(place);
        let row = self.lines.row(index);
        let spread = self.spread(&row);
        let shown = spread.shown(place.min(row.range.end) - row.range.start);
        let left = if spread.text.is_ascii() {
            shown as f32 * self.advance
        } else {
            f32::from(self.shape(&spread, window, cx).x_for_index(shown))
        };
        // Spaces at the end of a row can stick out.
        let left = if self.wraps { left.min(self.room) } else { left };
        (left, PADDING + index as f32 * LINE)
    }

    /// The place in the text that is closest to a position.
    fn place_at(&self, (left, top): (f32, f32), window: &Window, cx: &App) -> usize {
        let index = ((top - PADDING) / LINE).floor();
        if index < 0. {
            return 0;
        }
        if index as usize >= self.lines.rows() {
            return self.draft.text().len();
        }
        let row = self.lines.row(index as usize);
        let spread = self.spread(&row);
        let shaped = self.shape(&spread, window, cx);
        let shown = text::place_at(&shaped, 0..shaped.len(), left, false);
        let place = row.range.start + spread.place(shown);
        // The end of a row that goes on below is the beginning of the next one.
        if place == row.range.end && !row.is_last {
            self.draft.before(place, Step::Character).max(row.range.start)
        } else {
            place
        }
    }

    fn place_below(&self, pointer: Point<Pixels>, window: &Window, cx: &App) -> usize {
        let origin = self.origin();
        self.place_at((f32::from(pointer.x - origin.x), f32::from(pointer.y - origin.y)), window, cx)
    }

    /// Where the text begins in the window.
    fn origin(&self) -> Point<Pixels> {
        self.bounds.origin + point(px(self.gutter() - self.scroll.0), px(-self.scroll.1))
    }

    fn find(&mut self, target: Target, window: &Window, cx: &App) -> usize {
        let head = self.draft.selection().head;
        let (left, top) = self.position(head, window, cx);
        // Rows are found by their middle.
        let middle = top + LINE / 2.;
        match target {
            Target::Back(step) => self.draft.before(head, step),
            Target::Forth(step) => self.draft.after(head, step),
            Target::LineStart => {
                // First to where the text begins, and from there to the edge.
                let row = self.lines.row(self.lines.row_of(head));
                let text = &self.draft.text()[row.range.clone()];
                let start = row.range.start + text.len() - text.trim_start_matches([' ', '\t']).len();
                if head == start || !row.is_first { row.range.start } else { start }
            }
            Target::LineEnd => self.place_at((f32::INFINITY, middle), window, cx),
            Target::Up | Target::Down => {
                let column = *self.column.get_or_insert(left);
                let line = if target == Target::Up { middle - LINE } else { middle + LINE };
                self.place_at((column, line), window, cx)
            }
        }
    }

    fn on_move(&mut self, &Move { to, selects }: &Move, window: &mut Window, cx: &mut Context<Self>) {
        let selection = self.draft.selection();
        let head = match to {
            // The caret first goes to the end of what is selected.
            Target::Back(Step::Character) if !selects && !selection.is_empty() => selection.range().start,
            Target::Forth(Step::Character) if !selects && !selection.is_empty() => selection.range().end,
            _ => self.find(to, window, cx),
        };
        self.go(head, selects, matches!(to, Target::Up | Target::Down), window, cx);
    }

    /// `keeps_column` is for steps up and down, which remember how far to the right they began.
    fn go(&mut self, head: usize, selects: bool, keeps_column: bool, window: &Window, cx: &mut Context<Self>) {
        let anchor = if selects { self.draft.selection().anchor } else { head };
        self.draft.unmark();
        self.draft.select(Selection { anchor, head });
        if keeps_column {
            self.show_caret(window, cx);
        } else {
            self.moved(window, cx);
        }
    }

    fn page(&mut self, is_down: bool, selects: bool, window: &Window, cx: &mut Context<Self>) {
        let (left, top) = self.position(self.draft.selection().head, window, cx);
        let column = *self.column.get_or_insert(left);
        let page = ((self.view().1 / LINE).floor() - 1.).max(1.) * LINE;
        let distance = if is_down { page } else { -page };
        self.scroll.1 += distance;
        let place = self.place_at((column, (top + LINE / 2. + distance).max(PADDING)), window, cx);
        self.go(place, selects, true, window, cx);
    }

    fn on_erase(&mut self, &Erase { to }: &Erase, window: &mut Window, cx: &mut Context<Self>) {
        let mut selection = self.draft.selection();
        if selection.is_empty() {
            selection.anchor = self.find(to, window, cx);
            self.column = None;
        }
        self.write(selection.range(), "", window, cx);
    }

    fn new_line(&mut self, window: &Window, cx: &mut Context<Self>) {
        let range = self.draft.selection().range();
        let line = format!("\n{}", indent::of_next_line(&self.draft.text()[..range.start]));
        self.write(range, &line, window, cx);
    }

    /// Moves the selected lines in, or the text behind the caret.
    fn on_indent(&mut self, _: &Indent, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.draft.selection().range();
        if self.draft.selected().contains('\n') {
            self.move_lines(indent::more, window, cx);
            return;
        }
        let mut space = self.indent.to_owned();
        if space != "\t" {
            // Up to the next column that the other lines could be at.
            let before = &self.draft.text()[self.draft.line_at(range.start).start..range.start];
            space.truncate(space.len() - before.chars().count() % space.len());
        }
        self.write(range, &space, window, cx);
    }

    fn on_outdent(&mut self, _: &Outdent, window: &mut Window, cx: &mut Context<Self>) {
        self.move_lines(indent::less, window, cx);
    }

    fn move_lines(&mut self, change: fn(&str, &str) -> String, window: &Window, cx: &mut Context<Self>) {
        let selection = self.draft.selection();
        let range = indent::lines(self.draft.text(), &selection.range());
        let before = &self.draft.text()[range.clone()];
        let changed = change(before, self.indent);
        if self.is_read_only || changed == before {
            return;
        }
        let after = if selection.is_empty() {
            // The caret stays at its letter.
            let behind = range.end - selection.head;
            Selection::at((range.start + changed.len()).saturating_sub(behind).max(range.start))
        } else {
            Selection { anchor: range.start, head: range.start + changed.len() }
        };
        self.write(range, &changed, window, cx);
        self.draft.select(after);
        self.show_caret(window, cx);
    }

    pub fn on_select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.select(Selection { anchor: 0, head: self.draft.text().len() });
        window.notify_text_selection_changed(&self.focus);
        self.column = None;
        cx.emit(CodeEvent::Used);
        self.wake(window, cx);
    }

    fn on_undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edited) = self.draft.undo() {
            self.changed(&edited, window, cx);
        }
    }

    fn on_redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(edited) = self.draft.redo() {
            self.changed(&edited, window, cx);
        }
    }

    pub fn on_copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let selected = self.draft.selected();
        if !selected.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(selected.into()));
        }
    }

    pub fn on_cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        self.on_copy(&Copy, window, cx);
        self.write(self.draft.selection().range(), "", window, cx);
    }

    pub fn on_paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.write(self.draft.selection().range(), &text.replace("\r\n", "\n"), window, cx);
        }
    }

    /// The bars, each as a place for its thumb in the field and the length that it moves in.
    fn thumb(&self, is_down: bool) -> Option<Rect> {
        let (width, height) = (f32::from(self.bounds.size.width), f32::from(self.bounds.size.height));
        let (left, top) = self.furthest();
        if is_down {
            let length = (height * height / self.text_height()).max(SHORTEST_THUMB);
            let start = (height - length) * self.scroll.1 / top;
            (top > 0.).then(|| Rect::new(width - BAR - 1., start, BAR, length))
        } else {
            let (gutter, room) = (self.gutter(), self.view().0);
            let length = (room * room / (left + room)).max(SHORTEST_THUMB);
            let start = (room - length) * self.scroll.0 / left;
            (left > 0.).then(|| Rect::new(gutter + start, height - BAR - 1., length, BAR))
        }
    }

    fn on_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let inside = event.position - self.bounds.origin;
        let pointer = (f32::from(inside.x), f32::from(inside.y));
        for is_down in [true, false] {
            let Some(thumb) = self.thumb(is_down) else { continue };
            let size = self.bounds.size;
            let edge = if is_down { f32::from(size.width) - pointer.0 } else { f32::from(size.height) - pointer.1 };
            let is_on_bar = edge <= BAR_REACH;
            if is_on_bar {
                let (at, start, length) =
                    if is_down { (pointer.1, thumb.y, thumb.height) } else { (pointer.0, thumb.x, thumb.width) };
                let is_on_thumb = (start..start + length).contains(&at);
                self.drag = Some(Drag::Scroll { is_down, hold: if is_on_thumb { at - start } else { length / 2. } });
                self.drag_to(event.position, window, cx);
                return;
            }
        }
        let place = self.place_below(event.position, window, cx);
        self.draft.unmark();
        self.marked = None;
        // A click on a line's number selects the line.
        let clicks = if pointer.0 < self.gutter() - NUMBER_GAP / 2. { 3 } else { event.click_count };
        let start = if event.modifiers.shift {
            let anchor = self.draft.selection().anchor;
            anchor..anchor
        } else {
            self.part_at(place, clicks)
        };
        self.drag = Some(Drag::Select { clicks, start });
        self.drag_to(event.position, window, cx);
    }

    fn on_right_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (place, selected) = (self.place_below(event.position, window, cx), self.draft.selection().range());
        if selected.is_empty() || !(selected.start..=selected.end).contains(&place) {
            self.draft.unmark();
            self.draft.select(Selection::at(place));
            self.moved(window, cx);
        }
        cx.emit(CodeEvent::Menu(event.position));
    }

    /// What a number of clicks on a place selects.
    fn part_at(&self, place: usize, clicks: usize) -> Range<usize> {
        match clicks {
            0 | 1 => place..place,
            2 => self.draft.word_at(place),
            _ => {
                let line = self.draft.line_at(place);
                line.start..(line.end + 1).min(self.draft.text().len())
            }
        }
    }

    fn drag_to(&mut self, pointer: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        match &self.drag {
            Some(Drag::Select { clicks, start }) => {
                let part = self.part_at(self.place_below(pointer, window, cx), *clicks);
                self.draft.select(if part.start < start.start {
                    Selection { anchor: start.end, head: part.start }
                } else {
                    Selection { anchor: start.start, head: part.end.max(start.end) }
                });
                // More than one click should not move the view to the end of what it selects.
                if *clicks > 1 && self.bounds.contains(&pointer) {
                    cx.emit(CodeEvent::Used);
                    self.column = None;
                    self.wake(window, cx);
                } else {
                    self.moved(window, cx);
                }
            }
            &Some(Drag::Scroll { is_down, hold }) => {
                let (Some(thumb), (left, top)) = (self.thumb(is_down), self.furthest()) else { return };
                let inside = pointer - self.bounds.origin;
                if is_down {
                    let way = f32::from(self.bounds.size.height) - thumb.height;
                    self.scroll.1 = (f32::from(inside.y) - hold) / way.max(1.) * top;
                } else {
                    let way = self.view().0 - thumb.width;
                    self.scroll.0 = (f32::from(inside.x) - self.gutter() - hold) / way.max(1.) * left;
                }
                self.limit_scroll();
                cx.notify();
            }
            None => {}
        }
    }

    fn on_release(&mut self, cx: &mut Context<Self>) {
        let drag = self.drag.take();
        // Where there is a second clipboard, it holds what was selected last.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if matches!(drag, Some(Drag::Select { .. })) && self.has_selection() {
            cx.write_to_primary(ClipboardItem::new_string(self.draft.selected().into()));
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        drop(drag);
        cx.notify();
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn on_middle_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
            let place = self.place_below(event.position, window, cx);
            self.write(place..place, &text.replace("\r\n", "\n"), window, cx);
        }
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(LINE));
        let (mut x, mut y) = (f32::from(delta.x), f32::from(delta.y));
        if event.modifiers.shift && x == 0. {
            (x, y) = (y, 0.);
        }
        let before = self.scroll;
        self.scroll = (before.0 - x, before.1 - y);
        self.limit_scroll();
        cx.stop_propagation();
        if self.scroll != before {
            cx.notify();
        }
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.bounds = bounds;
        let room = self.view().0;
        if self.room != room {
            self.room = room;
            if self.wraps {
                self.keep_top(|this| this.break_lines(window, cx));
            }
        }
        if let Some(lines) = self.revealed.take() {
            let height = self.view().1;
            let (from, to) = (self.lines.first_row(lines.start), self.lines.first_row(lines.end - 1) + 1);
            let middle = PADDING + (from + to) as f32 * LINE / 2.;
            // The first line shows, even if not all of them fit.
            self.scroll = (0., (middle - height / 2.).min(PADDING + from as f32 * LINE));
        }
        self.limit_scroll();
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx);
        let origin = self.origin();
        let height = f32::from(bounds.size.height);
        let first = ((self.scroll.1 - PADDING) / LINE).floor().max(0.) as usize;
        let last = (((self.scroll.1 - PADDING + height) / LINE).ceil().max(0.) as usize).min(self.lines.rows());
        let text_area = Bounds::new(
            point(bounds.left() + px(self.gutter() - NUMBER_GAP / 2.), bounds.top()),
            size(bounds.size.width - px(self.gutter() - NUMBER_GAP / 2.), bounds.size.height),
        );
        let mask = gpui::ContentMask { bounds: text_area };
        for index in first..last {
            let row = self.lines.row(index);
            let top = origin.y + px(PADDING + index as f32 * LINE);
            if self.marked.as_ref().is_some_and(|marked| marked.contains(&row.line)) {
                let stripe = Bounds::new(point(bounds.left(), top), size(bounds.size.width, px(LINE)));
                window.paint_quad(fill(stripe, fade(theme().link, 0.14)));
            }
            if row.is_first {
                self.paint_number(row.line, top, window, cx);
            }
            window.with_content_mask(Some(mask), |window| {
                self.paint_row(&row, point(origin.x, top), window, cx);
            });
        }
        window.with_content_mask(Some(mask), |window| self.paint_caret(origin, window, cx));
        for thumb in [true, false].into_iter().filter_map(|is_down| self.thumb(is_down)) {
            let corner = px(theme().circle(BAR - 2.));
            window.paint_quad(fill(thumb.at(bounds.origin), theme().scroll_thumb).corner_radii(corner));
        }
        if self.drag.is_some() {
            self.follow_pointer(window, cx);
        }
    }

    fn paint_number(&self, line: usize, top: Pixels, window: &mut Window, cx: &mut App) {
        let head = self.lines.line_of(self.draft.selection().head);
        let is_current = head == line && self.focus.is_focused(window);
        let color = if is_current { theme().foreground } else { fade(theme().muted, 0.7) };
        let number = Type { color, ..look() }.shape_code(&(line + 1).to_string(), window, Fonts::get(cx));
        let left = self.bounds.left() + px(self.gutter() - NUMBER_GAP) - number.width();
        let above = look_extent(window, cx);
        paint_line(&number, point(left, top + px(above) - number.ascent), window, cx);
    }

    fn paint_row(&self, row: &Row, corner: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let selected = self.draft.selection().range();
        let spread = self.spread(row);
        let font = Fonts::get(cx).code();
        let mut runs = Vec::new();
        let mut at = 0;
        for token in self.colored.within(row.range.clone()) {
            let end = spread.shown(token.end - row.range.start);
            runs.push(run(end - at, font.clone(), theme().syntax(token.kind)));
            at = end;
        }
        let text = SharedString::new(&*spread.text);
        let shaped = window.text_system().shape_line(text, px(SIZE), &runs, None);
        let (from, to) = (selected.start.max(row.range.start), selected.end.min(row.range.end));
        // A selected line end shows, too.
        let ends = row.is_last && selected.start <= row.range.end && selected.end > row.range.end;
        if from < to || ends {
            let part = spread.range(&(from - row.range.start..to.max(from) - row.range.start));
            let (left, right) = (shaped.x_for_index(part.start), shaped.x_for_index(part.end));
            let width = right - left + px(if ends { text::LINE_END } else { 0. });
            paint_selection(Bounds::new(corner + point(left, px(0.)), size(width, px(LINE))), window);
        }
        if !spread.text.is_empty() {
            let above = look_extent(window, cx);
            paint_line(&shaped, corner + point(px(0.), px(above) - shaped.ascent), window, cx);
        }
    }

    fn paint_caret(&self, origin: Point<Pixels>, window: &mut Window, cx: &App) {
        if let Some(marked) = self.draft.marked() {
            let ((left, top), (right, _)) =
                (self.position(marked.start, window, cx), self.position(marked.end, window, cx));
            let corner = origin + point(px(left), px(top + LINE - 3.));
            window.paint_quad(fill(Bounds::new(corner, size(px((right - left).max(0.)), px(1.))), theme().foreground));
        }
        let selection = self.draft.selection();
        if self.has_caret && self.focus.is_focused(window) && selection.is_empty() {
            let (left, top) = self.position(selection.head, window, cx);
            let corner = origin + point(px(left), px(top + 2.));
            window.paint_quad(fill(Bounds::new(corner, size(px(1.), px(LINE - 4.))), theme().foreground));
        }
    }

    /// Goes on with a drag when the pointer has left the field.
    fn follow_pointer(&self, window: &mut Window, cx: &Context<Self>) {
        let editor = cx.weak_entity();
        window.on_mouse_event({
            let editor = editor.clone();
            move |event: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && event.dragging() {
                    _ = editor.update(cx, |editor, cx| editor.drag_to(event.position, window, cx));
                }
            }
        });
        window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                _ = editor.update(cx, |editor, cx| editor.on_release(cx));
            }
        });
    }

    /// Input methods replace what they are composing, or else what is selected.
    fn range_to_replace(&self, range: Option<Range<usize>>) -> Range<usize> {
        match range {
            Some(range) => self.draft.from_utf16(&range),
            None => self.draft.marked().unwrap_or_else(|| self.draft.selection().range()),
        }
    }
}

fn look() -> Type {
    Type { size: SIZE, line_height: LINE, color: theme().foreground, ..Type::body() }
}

/// From the top of a row to the baseline of its letters.
fn look_extent(window: &Window, cx: &App) -> f32 {
    text::extent(&Fonts::get(cx).code(), SIZE, LINE, window).0
}

fn advance(window: &Window, cx: &App) -> f32 {
    let system = window.text_system();
    let font = system.resolve_font(&Fonts::get(cx).code());
    system.ch_advance(font, px(SIZE)).map_or(SIZE * 0.6, f32::from)
}

/// Finds out where a line breaks. Most of them fit, which needs no look at their letters.
fn measure(line: &str, width: f32, advance: f32, window: &Window, fonts: &Fonts) -> Measure {
    let spread = Spread::new(line);
    let is_ascii = spread.text.is_ascii();
    // Some letters take up two columns.
    let widest = if is_ascii { spread.text.len() } else { 2 * spread.text.chars().count() } as f32 * advance;
    if widest <= width {
        return Measure { breaks: Box::default(), width: widest };
    }
    let rows = wrap_code(&spread.text, width, advance, |line| look().shape_code(line, window, fonts));
    // Two rows never begin at the same place, not even inside of a tab.
    let mut breaks: Vec<usize> = rows.iter().skip(1).map(|row| spread.place(row.start)).collect();
    breaks.dedup();
    breaks.retain(|place| *place > 0 && *place < line.len());
    Measure { breaks: breaks.into(), width: width.min(widest) }
}

impl Render for CodeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = cx.entity();
        let paint = move |bounds, (), window: &mut Window, cx: &mut App| {
            editor.update(cx, |editor, cx| editor.paint(bounds, window, cx))
        };
        let field = div()
            .id("code")
            .key_context("Prompt Code")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .cursor_text()
            .on_action(cx.listener(Self::on_move))
            .on_action(cx.listener(Self::on_erase))
            .on_action(cx.listener(|this, _: &NewLine, window, cx| this.new_line(window, cx)))
            .on_action(cx.listener(|this, _: &Submit, window, cx| this.new_line(window, cx)))
            .on_action(cx.listener(Self::on_indent))
            .on_action(cx.listener(Self::on_outdent))
            .on_action(cx.listener(|this, _: &PageUp, window, cx| this.page(false, false, window, cx)))
            .on_action(cx.listener(|this, _: &PageDown, window, cx| this.page(true, false, window, cx)))
            .on_action(cx.listener(|this, _: &SelectPageUp, window, cx| this.page(false, true, window, cx)))
            .on_action(cx.listener(|this, _: &SelectPageDown, window, cx| this.page(true, true, window, cx)))
            .on_action(cx.listener(|_, _: &Save, _, cx| cx.emit(CodeEvent::Save)))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_press))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(canvas(|_, _, _| (), paint).size_full());
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let field = field.on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_click));
        field
    }
}

impl EntityInputHandler for CodeEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.draft.from_utf16(&range);
        *adjusted = Some(self.draft.to_utf16(&range));
        Some(self.draft.text()[range].to_owned())
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        let selection = self.draft.selection();
        Some(UTF16Selection {
            range: self.draft.to_utf16(&selection.range()),
            reversed: selection.head < selection.anchor,
        })
    }

    fn set_selected_text_range(&mut self, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.draft.from_utf16(&range);
        self.draft.select(Selection { anchor: range.start, head: range.end });
        self.moved(window, cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let text = 0..self.draft.text().len();
        Some(self.draft.to_utf16(&text).end)
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.draft.marked().map(|marked| self.draft.to_utf16(&marked))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.draft.unmark();
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // Some keys without a meaning here come as characters that can't be seen.
        if text.chars().all(|char| char.is_control() && char != '\n') && !text.is_empty() {
            return;
        }
        self.write(self.range_to_replace(range), text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_read_only {
            return;
        }
        let range = self.range_to_replace(range);
        let start = self.draft.to_utf16(&range).start;
        self.draft.replace_and_mark(range.clone(), text, Instant::now());
        if let Some(selected) = selected {
            let range = self.draft.from_utf16(&(start + selected.start..start + selected.end));
            self.draft.select(Selection { anchor: range.start, head: range.end });
        }
        if !range.is_empty() || !text.is_empty() {
            self.changed(&Edited { removed: range, added: text.len() }, window, cx);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.draft.from_utf16(&range);
        let (left, top) = self.position(range.start, window, cx);
        let (right, bottom) = self.position(range.end, window, cx);
        let width = if top == bottom { right - left } else { 0. };
        Some(Bounds::new(self.origin() + point(px(left), px(top)), size(px(width), px(LINE))))
    }

    fn character_index_for_point(
        &mut self,
        pointer: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<usize> {
        let place = self.place_below(pointer, window, cx);
        Some(self.draft.to_utf16(&(place..place)).start)
    }
}
