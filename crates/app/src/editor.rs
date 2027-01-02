//! The field that prompts are written in. It grows with the text up to a limit, and then scrolls.
//! Searches use it too, with a single line.

use std::{
    ops::Range,
    path::PathBuf,
    time::{Duration, Instant},
};

use gpui::{
    Action, App, Bounds, ClipboardEntry, ClipboardItem, Context, DispatchPhase, ElementInputHandler,
    EntityInputHandler, EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyBinding, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, Render, ScrollEvent, Styled, Task,
    UTF16Selection, Window, actions, canvas, div, fill, point, px, size,
};
use r3code_core::{
    draft::{Draft, Selection, Step},
    markdown::RichText,
};

use crate::{
    canvas::Canvas,
    text::{self, Align, Lines, Text, Type},
    theme::{Fonts, theme},
};

/// Text that scrolls still shows this far outside of its place.
pub const EDGE: f32 = 4.;
const LOWEST: f32 = 46.;
const HIGHEST: f32 = 200.;

const LINE: f32 = text::BODY_LINE;

/// How long the caret shows before it goes away for as long.
pub const BLINK: Duration = Duration::from_millis(500);
/// It stays after this many changes, which must be an even number. Nothing has to be drawn then.
pub const BLINKS: usize = 30;

/// Everything that text is written in has this, and with it the keys.
const CONTEXT: Option<&str> = Some("Prompt");

actions!(prompt, [Copy, Cut, Paste, Undo, Redo, SelectAll, NewLine, Submit, SubmitNote]);

/// Moves the caret, and with it the end of the selection.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = prompt, no_json)]
pub struct Move {
    pub to: Target,
    pub selects: bool,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = prompt, no_json)]
pub struct Erase {
    pub to: Target,
}

#[derive(Clone, Copy, PartialEq)]
pub enum Target {
    Back(Step),
    Forth(Step),
    Up,
    Down,
    LineStart,
    LineEnd,
}

fn text_look(size: f32) -> Type {
    Type { size, color: theme().foreground, ..Type::body() }
}

type Keys<const N: usize> = [(&'static str, &'static str, Target); N];

/// Keys that move the caret, with those that also select.
const MOVES: Keys<6> = [
    ("left", "shift-left", Target::Back(Step::Character)),
    ("right", "shift-right", Target::Forth(Step::Character)),
    ("up", "shift-up", Target::Up),
    ("down", "shift-down", Target::Down),
    ("home", "shift-home", Target::LineStart),
    ("end", "shift-end", Target::LineEnd),
];
#[cfg(target_os = "macos")]
const SYSTEM_MOVES: Keys<6> = [
    ("alt-left", "alt-shift-left", Target::Back(Step::Word)),
    ("alt-right", "alt-shift-right", Target::Forth(Step::Word)),
    ("cmd-left", "cmd-shift-left", Target::LineStart),
    ("cmd-right", "cmd-shift-right", Target::LineEnd),
    ("cmd-up", "cmd-shift-up", Target::Back(Step::All)),
    ("cmd-down", "cmd-shift-down", Target::Forth(Step::All)),
];
#[cfg(not(target_os = "macos"))]
const SYSTEM_MOVES: Keys<4> = [
    ("ctrl-left", "ctrl-shift-left", Target::Back(Step::Word)),
    ("ctrl-right", "ctrl-shift-right", Target::Forth(Step::Word)),
    ("ctrl-home", "ctrl-shift-home", Target::Back(Step::All)),
    ("ctrl-end", "ctrl-shift-end", Target::Forth(Step::All)),
];

pub fn bind_keys(cx: &mut App) {
    let moves = MOVES.into_iter().chain(SYSTEM_MOVES).flat_map(|(moves, selects, to)| {
        [
            KeyBinding::new(moves, Move { to, selects: false }, CONTEXT),
            KeyBinding::new(selects, Move { to, selects: true }, CONTEXT),
        ]
    });
    cx.bind_keys(moves);
    let erase = |keys, to| KeyBinding::new(keys, Erase { to }, CONTEXT);
    cx.bind_keys([
        KeyBinding::new("enter", Submit, CONTEXT),
        KeyBinding::new("shift-enter", NewLine, CONTEXT),
        KeyBinding::new(if cfg!(target_os = "macos") { "cmd-enter" } else { "ctrl-enter" }, SubmitNote, CONTEXT),
        erase("backspace", Target::Back(Step::Character)),
        erase("shift-backspace", Target::Back(Step::Character)),
        erase("delete", Target::Forth(Step::Character)),
    ]);
    #[cfg(target_os = "macos")]
    cx.bind_keys([
        erase("alt-backspace", Target::Back(Step::Word)),
        erase("alt-delete", Target::Forth(Step::Word)),
        erase("cmd-backspace", Target::LineStart),
        KeyBinding::new("cmd-a", SelectAll, CONTEXT),
        KeyBinding::new("cmd-c", Copy, CONTEXT),
        KeyBinding::new("cmd-x", Cut, CONTEXT),
        KeyBinding::new("cmd-v", Paste, CONTEXT),
        KeyBinding::new("cmd-z", Undo, CONTEXT),
        KeyBinding::new("cmd-shift-z", Redo, CONTEXT),
    ]);
    #[cfg(not(target_os = "macos"))]
    cx.bind_keys([
        erase("ctrl-backspace", Target::Back(Step::Word)),
        erase("ctrl-delete", Target::Forth(Step::Word)),
        KeyBinding::new("ctrl-a", SelectAll, CONTEXT),
        KeyBinding::new("ctrl-c", Copy, CONTEXT),
        KeyBinding::new("ctrl-insert", Copy, CONTEXT),
        KeyBinding::new("ctrl-x", Cut, CONTEXT),
        KeyBinding::new("shift-delete", Cut, CONTEXT),
        KeyBinding::new("ctrl-v", Paste, CONTEXT),
        KeyBinding::new("shift-insert", Paste, CONTEXT),
        KeyBinding::new("ctrl-z", Undo, CONTEXT),
        KeyBinding::new("ctrl-shift-z", Redo, CONTEXT),
        KeyBinding::new("ctrl-y", Redo, CONTEXT),
    ]);
}

pub enum EditorEvent {
    /// The user wants a menu at this place in the window.
    Menu(Point<Pixels>),
    /// The user wants to send what is written.
    Submit,
    /// Something was pasted that is no text.
    Files(Vec<Pasted>),
    /// The caret has moved, or the text has changed.
    Used,
}

#[derive(Clone)]
pub enum Pasted {
    Path(PathBuf),
    Image(gpui::Image),
}

/// Text up to a line end, laid out.
struct Paragraph {
    /// Where it begins in the draft.
    start: usize,
    source: Box<str>,
    text: Text,
    width: f32,
    lines: Lines,
    canvas: Canvas,
}

impl Paragraph {
    fn new(source: &str, size: f32, width: f32, window: &Window, fonts: &Fonts) -> Self {
        let text = Text::new(&RichText::plain(source), text_look(size), false, window, fonts);
        let lines = text.lines(width);
        let mut canvas = Canvas::default();
        text.place(&lines, (0., 0.), width, Align::Start, None, &mut canvas);
        Self { start: 0, source: source.into(), text, width, lines, canvas }
    }

    fn height(&self) -> f32 {
        self.lines.len() as f32 * LINE
    }

    /// How far a place is from the left edge of its line. Spaces at the end of a line can stick
    /// out, but the caret stays inside.
    fn left_of(&self, line: usize, place: usize) -> f32 {
        self.text.left_of(&self.lines[line], place).min(self.width)
    }

    /// What of a line is selected, from its left edge.
    fn selected(&self, line: usize, selection: &Range<usize>) -> Option<(f32, f32)> {
        let end = self.start + self.source.len();
        if selection.start > end || selection.end < self.start {
            return None;
        }
        let left = |place: usize| self.left_of(line, place.saturating_sub(self.start));
        let (from, mut to) = (left(selection.start), left(selection.end));
        if line + 1 == self.lines.len() && selection.end > end {
            to += text::LINE_END;
        }
        (to > from).then_some((from, to))
    }
}

/// A selection that follows the pointer.
struct Drag {
    /// More than one click selects words, and even more lines.
    clicks: usize,
    /// What the clicks were on, which stays selected.
    start: Range<usize>,
}

pub struct Editor {
    focus: FocusHandle,
    draft: Draft,
    /// Of the letters.
    size: f32,
    /// The width that lines have for themselves.
    width: f32,
    paragraphs: Vec<Paragraph>,
    /// How far the text is scrolled up.
    scroll: f32,
    /// How far a single line is moved to the left, so that the caret shows.
    slide: f32,
    /// The distance from the left that the caret keeps while it moves up and down.
    column: Option<f32>,
    drag: Option<Drag>,
    /// Where the field is in the window.
    bounds: Bounds<Pixels>,
    has_caret: bool,
    _blink: Option<Task<()>>,
    /// Whether there is only one line. Keys that need more go to whatever is around the field.
    is_line: bool,
    /// Whether Enter begins a new line, as in comments, which are longer than most prompts.
    is_note: bool,
    /// While a prompt is on its way, its text stays as it is.
    is_locked: bool,
}

impl EventEmitter<EditorEvent> for Editor {}

impl Editor {
    /// A field for one short line, such as a search.
    pub fn line(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::line_of_size(Type::body().size, window, cx)
    }

    /// The same with smaller or larger letters.
    pub fn line_of_size(size: f32, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(window, cx);
        editor.is_line = true;
        editor.size = size;
        // What does not fit moves out of the field instead of going to the next line.
        editor.set_width(f32::from(i16::MAX), window, cx);
        editor
    }

    /// A field for one short line that is already there, such as a title. All of it is selected.
    pub fn line_with(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::line(window, cx);
        editor.draft = Draft::new(text.replace('\n', " "));
        // With the caret in front, a long line shows its beginning.
        editor.draft.select(Selection { anchor: editor.draft.text().len(), head: 0 });
        editor.lay_out(window, cx);
        editor
    }

    /// A field for a comment, with what is already written in it. Enter begins a new line there.
    pub fn note(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut editor = Self::new(window, cx);
        editor.is_note = true;
        editor.draft = Draft::new(text.to_owned());
        editor.draft.select(Selection::at(text.len()));
        editor.lay_out(window, cx);
        editor
    }

    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |this, window, cx| this.wake(window, cx)).detach();
        let mut editor = Self {
            focus: cx.focus_handle(),
            draft: Draft::default(),
            size: Type::body().size,
            width: 0.,
            paragraphs: Vec::new(),
            scroll: 0.,
            slide: 0.,
            column: None,
            drag: None,
            bounds: Bounds::default(),
            has_caret: false,
            _blink: None,
            is_line: false,
            is_note: false,
            is_locked: false,
        };
        editor.lay_out(window, cx);
        editor
    }

    pub fn draft(&self) -> &Draft {
        &self.draft
    }

    pub fn set_locked(&mut self, is_locked: bool) {
        self.is_locked = is_locked;
    }

    pub fn set_width(&mut self, width: f32, window: &Window, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            self.paragraphs.clear();
            self.lay_out(window, cx);
            self.show_caret(window, cx);
        }
    }

    /// Uses the fonts and colors that there are now.
    pub fn lay_out_again(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.paragraphs.clear();
        self.lay_out(window, cx);
        self.show_caret(window, cx);
        cx.notify();
    }

    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.wake(window, cx);
    }

    /// What the text takes up in the composer.
    pub fn height(&self) -> f32 {
        self.text_height().clamp(LOWEST, HIGHEST)
    }

    fn text_height(&self) -> f32 {
        self.paragraphs.iter().map(Paragraph::height).sum()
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

    /// Lays out the paragraphs that are not the same as before.
    fn lay_out(&mut self, window: &Window, cx: &App) {
        let fonts = Fonts::get(cx);
        let sources: Vec<&str> = self.draft.text().split('\n').collect();
        let mut known = std::mem::take(&mut self.paragraphs);
        let same = |(paragraph, source): &(&Paragraph, &&str)| *paragraph.source == ***source;
        let before = known.iter().zip(&sources).take_while(same).count();
        let most = known.len().min(sources.len()) - before;
        let after = known.iter().rev().zip(sources.iter().rev()).take(most).take_while(same).count();
        let last = known.split_off(known.len() - after);
        known.truncate(before);
        let changed = &sources[before..sources.len() - after];
        known.extend(changed.iter().map(|source| Paragraph::new(source, self.size, self.width, window, fonts)));
        known.extend(last);
        let mut start = 0;
        for paragraph in &mut known {
            paragraph.start = start;
            start += paragraph.source.len() + 1;
        }
        self.paragraphs = known;
    }

    fn changed(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.lay_out(window, cx);
        window.notify_text_input_changed(&self.focus);
        self.moved(window, cx);
    }

    fn moved(&mut self, window: &Window, cx: &mut Context<Self>) {
        cx.emit(EditorEvent::Used);
        self.column = None;
        self.show_caret(window, cx);
    }

    /// Scrolls to the line with the caret.
    fn show_caret(&mut self, window: &Window, cx: &mut Context<Self>) {
        let (_, top) = self.position(self.draft.selection().head);
        let height = self.height();
        self.scroll = self.scroll.clamp(top + LINE - height, top).min(self.text_height() - height).max(0.);
        window.notify_text_selection_changed(&self.focus);
        self.wake(window, cx);
    }

    fn write(&mut self, range: Range<usize>, text: &str, window: &Window, cx: &mut Context<Self>) {
        if self.is_locked {
            return;
        }
        let line = self.is_line.then(|| text.replace('\n', " "));
        let text = line.as_deref().unwrap_or(text);
        self.draft.replace(range, text, Instant::now());
        self.changed(window, cx);
    }

    /// Puts something else in the field. The user can undo that.
    pub fn set_text(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        self.write(0..self.draft.text().len(), text, window, cx);
    }

    /// Adds something behind everything that is written, with a space before it if it needs one.
    pub fn append(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        let (before, end) = (self.draft.text(), self.draft.text().len());
        let gap = if before.is_empty() || before.ends_with(char::is_whitespace) { "" } else { " " };
        self.write(end..end, &format!("{gap}{text}"), window, cx);
    }

    /// Begins with another text, as a new field would. What was there before can't come back.
    pub fn start_over(&mut self, text: &str, window: &Window, cx: &mut Context<Self>) {
        self.draft = Draft::new(text.to_owned());
        self.draft.select(Selection::at(text.len()));
        self.changed(window, cx);
    }

    /// Where a place in the text is, as the left end and top of its line's part before it.
    fn position(&self, place: usize) -> (f32, f32) {
        let index = self.paragraphs.partition_point(|paragraph| paragraph.start <= place).saturating_sub(1);
        let above: f32 = self.paragraphs[..index].iter().map(Paragraph::height).sum();
        let paragraph = &self.paragraphs[index];
        let place = place - paragraph.start;
        let line = paragraph.text.line_of(&paragraph.lines, place);
        (paragraph.left_of(line, place), above + line as f32 * LINE)
    }

    /// The place in the text that is closest to a position.
    fn place_at(&self, (left, mut top): (f32, f32)) -> usize {
        if top < 0. {
            return 0;
        }
        for Paragraph { start, text, lines, .. } in &self.paragraphs {
            if let Some(line) = lines.get((top / LINE) as usize) {
                return start + text.place_at(line, left);
            }
            top -= lines.len() as f32 * LINE;
        }
        self.draft.text().len()
    }

    fn place_below(&self, pointer: Point<Pixels>) -> usize {
        let origin = self.origin();
        self.place_at((f32::from(pointer.x - origin.x), f32::from(pointer.y - origin.y)))
    }

    /// Where the text begins in the window.
    fn origin(&self) -> Point<Pixels> {
        self.bounds.origin + point(px(EDGE - self.slide), px(EDGE - self.scroll))
    }

    fn find(&mut self, target: Target) -> usize {
        let head = self.draft.selection().head;
        let (left, top) = self.position(head);
        // Lines are found by their middle.
        let middle = top + LINE / 2.;
        match target {
            Target::Back(step) => self.draft.before(head, step),
            Target::Forth(step) => self.draft.after(head, step),
            Target::LineStart => self.place_at((0., middle)),
            Target::LineEnd => self.place_at((f32::INFINITY, middle)),
            Target::Up | Target::Down => {
                let column = *self.column.get_or_insert(left);
                self.place_at((column, if target == Target::Up { middle - LINE } else { middle + LINE }))
            }
        }
    }

    fn on_move(&mut self, &Move { to, selects }: &Move, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_line && matches!(to, Target::Up | Target::Down) {
            cx.propagate();
            return;
        }
        let selection = self.draft.selection();
        let head = match to {
            // The caret first goes to the end of what is selected.
            Target::Back(Step::Character) if !selects && !selection.is_empty() => selection.range().start,
            Target::Forth(Step::Character) if !selects && !selection.is_empty() => selection.range().end,
            _ => self.find(to),
        };
        self.draft.unmark();
        self.draft.select(Selection { anchor: if selects { selection.anchor } else { head }, head });
        if matches!(to, Target::Up | Target::Down) {
            self.show_caret(window, cx);
        } else {
            self.moved(window, cx);
        }
    }

    fn on_erase(&mut self, &Erase { to }: &Erase, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_line && self.draft.text().is_empty() {
            cx.propagate();
            return;
        }
        let mut selection = self.draft.selection();
        if selection.is_empty() {
            selection.anchor = self.find(to);
        }
        self.write(selection.range(), "", window, cx);
    }

    fn on_new_line(&mut self, _: &NewLine, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_line {
            cx.propagate();
            return;
        }
        self.write(self.draft.selection().range(), "\n", window, cx);
    }

    fn on_submit(&mut self, _: &Submit, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_line {
            cx.propagate();
        } else if self.is_note {
            self.on_new_line(&NewLine, window, cx);
        } else {
            cx.emit(EditorEvent::Submit);
        }
    }

    fn on_submit_note(&mut self, _: &SubmitNote, _: &mut Window, cx: &mut Context<Self>) {
        if self.is_note {
            cx.emit(EditorEvent::Submit);
        } else {
            cx.propagate();
        }
    }

    /// Selects nothing, because something else is selected now.
    pub fn deselect(&mut self, window: &Window, cx: &mut Context<Self>) {
        let selection = self.draft.selection();
        if !selection.is_empty() {
            self.draft.select(Selection::at(selection.head));
            window.notify_text_selection_changed(&self.focus);
            cx.notify();
        }
    }

    pub fn on_select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.draft.select(Selection { anchor: 0, head: self.draft.text().len() });
        window.notify_text_selection_changed(&self.focus);
        self.column = None;
        self.wake(window, cx);
    }

    fn on_undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_locked && self.draft.undo().is_some() {
            self.changed(window, cx);
        }
    }

    fn on_redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_locked && self.draft.redo().is_some() {
            self.changed(window, cx);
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
        let Some(item) = cx.read_from_clipboard() else { return };
        if !self.is_line {
            let files = pasted(&item);
            if !files.is_empty() {
                cx.emit(EditorEvent::Files(files));
                return;
            }
        }
        if let Some(text) = item.text() {
            self.write(self.draft.selection().range(), &text.replace("\r\n", "\n"), window, cx);
        }
    }

    fn on_press(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place_below(event.position);
        self.draft.unmark();
        let start = if event.modifiers.shift {
            let anchor = self.draft.selection().anchor;
            anchor..anchor
        } else {
            self.part_at(place, event.click_count)
        };
        self.drag = Some(Drag { clicks: event.click_count, start });
        self.drag_to(place, window, cx);
    }

    /// Asks for a menu. What is selected stays so if the pointer is on it.
    fn on_right_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (place, selected) = (self.place_below(event.position), self.draft.selection().range());
        if selected.is_empty() || !(selected.start..=selected.end).contains(&place) {
            self.draft.unmark();
            self.draft.select(Selection::at(place));
            self.moved(window, cx);
        }
        cx.emit(EditorEvent::Menu(event.position));
    }

    /// What a number of clicks on a place selects.
    fn part_at(&self, place: usize, clicks: usize) -> Range<usize> {
        match clicks {
            0 | 1 => place..place,
            2 => self.draft.word_at(place),
            _ => self.draft.line_at(place),
        }
    }

    fn drag_to(&mut self, place: usize, window: &Window, cx: &mut Context<Self>) {
        let Some(Drag { clicks, start }) = &self.drag else { return };
        let part = self.part_at(place, *clicks);
        self.draft.select(if part.start < start.start {
            Selection { anchor: start.end, head: part.start }
        } else {
            Selection { anchor: start.start, head: part.end.max(start.end) }
        });
        self.moved(window, cx);
    }

    fn on_release(&mut self, cx: &mut Context<Self>) {
        self.drag = None;
        // Where there is a second clipboard, it holds what was selected last.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if !self.draft.selection().is_empty() {
            cx.write_to_primary(ClipboardItem::new_string(self.draft.selected().into()));
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = cx;
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    fn on_middle_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_primary().and_then(|item| item.text()) {
            let place = self.place_below(event.position);
            self.write(place..place, &text.replace("\r\n", "\n"), window, cx);
        }
    }

    fn on_wheel(&mut self, event: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let furthest = self.text_height() - self.height();
        if furthest > 0. {
            self.scroll = (self.scroll - f32::from(event.delta.pixel_delta(px(20.)).y)).clamp(0., furthest);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.bounds = bounds;
        if self.is_line {
            let room = f32::from(bounds.size.width) - 2. * EDGE;
            let (caret, _) = self.position(self.draft.selection().head);
            let (end, _) = self.position(self.draft.text().len());
            self.slide = slid(self.slide, caret, end, room);
        }
        window.handle_input(&self.focus, ElementInputHandler::new(bounds, cx.entity()), cx);
        let origin = self.origin();
        let (from, to) = (f32::from(bounds.top() - origin.y), f32::from(bounds.bottom() - origin.y));
        let selection = self.draft.selection();
        let range = selection.range();
        let mut top = 0.;
        for paragraph in &self.paragraphs {
            let height = paragraph.height();
            if top + height >= from && top <= to {
                for line in (0..paragraph.lines.len()).filter(|_| !range.is_empty()) {
                    if let Some((left, right)) = paragraph.selected(line, &range) {
                        let corner = origin + point(px(left), px(top + line as f32 * LINE));
                        window
                            .paint_quad(fill(Bounds::new(corner, size(px(right - left), px(LINE))), theme().selection));
                    }
                }
                paragraph.canvas.paint(origin + point(px(0.), px(top)), None, None, window, cx);
            }
            top += height;
        }
        if let Some(marked) = self.draft.marked() {
            let ((left, top), (right, _)) = (self.position(marked.start), self.position(marked.end));
            let corner = origin + point(px(left), px(top + LINE - 4.));
            window.paint_quad(fill(Bounds::new(corner, size(px((right - left).max(0.)), px(1.))), theme().foreground));
        }
        if self.has_caret && self.focus.is_focused(window) && selection.is_empty() {
            let (left, top) = self.position(selection.head);
            let (above, height) = text_look(self.size).letters(window, Fonts::get(cx));
            let corner = origin + point(px(left), px(top + above));
            window.paint_quad(fill(Bounds::new(corner, size(px(1.), px(height))), theme().foreground));
        }
        if self.drag.is_some() {
            // Also when the pointer has left the field.
            let editor = cx.entity().downgrade();
            window.on_mouse_event({
                let editor = editor.clone();
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && event.dragging() {
                        _ = editor
                            .update(cx, |editor, cx| editor.drag_to(editor.place_below(event.position), window, cx));
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                    _ = editor.update(cx, |editor, cx| editor.on_release(cx));
                }
            });
        }
    }
}

impl Render for Editor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let editor = cx.entity();
        let paint = move |bounds, (), window: &mut Window, cx: &mut App| {
            editor.update(cx, |editor, cx| editor.paint(bounds, window, cx))
        };
        let field = div()
            .id("prompt")
            .key_context("Prompt")
            .track_focus(&self.focus)
            .size_full()
            .overflow_hidden()
            .cursor_text()
            .on_action(cx.listener(Self::on_move))
            .on_action(cx.listener(Self::on_erase))
            .on_action(cx.listener(Self::on_new_line))
            .on_action(cx.listener(Self::on_select_all))
            .on_action(cx.listener(Self::on_undo))
            .on_action(cx.listener(Self::on_redo))
            .on_action(cx.listener(Self::on_copy))
            .on_action(cx.listener(Self::on_cut))
            .on_action(cx.listener(Self::on_paste))
            .on_action(cx.listener(Self::on_submit))
            .on_action(cx.listener(Self::on_submit_note))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_press))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_right_click))
            .on_scroll(cx.listener(Self::on_wheel))
            .child(canvas(|_, _, _| (), paint).size_full());
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        let field = field.on_mouse_down(MouseButton::Middle, cx.listener(Self::on_middle_click));
        field
    }
}

/// How far to move a line to the left, so that the caret shows and no room is wasted.
fn slid(slide: f32, caret: f32, end: f32, room: f32) -> f32 {
    // The caret needs some space behind the text, too.
    const CARET: f32 = 1.;
    let room = (room - CARET).max(0.);
    slide.clamp(caret - room, caret).min(end - room).max(0.)
}

/// The files in the clipboard. Copied files can also come as text that names them. Any other text
/// is what the user wants, even if there is a picture of it.
fn pasted(item: &ClipboardItem) -> Vec<Pasted> {
    let text = item.text().unwrap_or_default();
    if !text.trim().is_empty() {
        return named_files(&text).into_iter().map(Pasted::Path).collect();
    }
    let files = item.entries().iter().flat_map(|entry| match entry {
        ClipboardEntry::Image(image) => vec![Pasted::Image(image.clone())],
        ClipboardEntry::ExternalPaths(paths) => paths.paths().iter().cloned().map(Pasted::Path).collect(),
        ClipboardEntry::String(_) => Vec::new(),
    });
    files.collect()
}

/// The files that a text consists of, or none if there is anything else in it.
fn named_files(text: &str) -> Vec<PathBuf> {
    let lines = text.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#'));
    lines.map(|line| line.strip_prefix("file://").and_then(unescaped)).collect::<Option<_>>().unwrap_or_default()
}

/// Undoes the escapes of a URL. `None` when it is about a file on another computer.
fn unescaped(path: &str) -> Option<PathBuf> {
    let path = path.strip_prefix("localhost").unwrap_or(path);
    if !path.starts_with('/') {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let escape = after.get(..2).filter(|_| *first == b'%').and_then(|digits| std::str::from_utf8(digits).ok());
        match escape.and_then(|digits| u8::from_str_radix(digits, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).ok().map(PathBuf::from)
}

impl EntityInputHandler for Editor {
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
        let range = self.range_to_replace(range);
        self.write(range, text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_locked {
            return;
        }
        let range = self.range_to_replace(range);
        let start = self.draft.to_utf16(&range).start;
        self.draft.replace_and_mark(range, text, Instant::now());
        if let Some(selected) = selected {
            let range = self.draft.from_utf16(&(start + selected.start..start + selected.end));
            self.draft.select(Selection { anchor: range.start, head: range.end });
        }
        self.changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.draft.from_utf16(&range);
        let (left, top) = self.position(range.start);
        let (right, bottom) = self.position(range.end);
        let width = if top == bottom { right - left } else { 0. };
        Some(Bounds::new(self.origin() + point(px(left), px(top)), size(px(width), px(LINE))))
    }

    fn character_index_for_point(
        &mut self,
        pointer: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        let place = self.place_below(pointer);
        Some(self.draft.to_utf16(&(place..place)).start)
    }
}

impl Editor {
    /// Input methods replace what they are composing, or else what is selected.
    fn range_to_replace(&self, range: Option<Range<usize>>) -> Range<usize> {
        match range {
            Some(range) => self.draft.from_utf16(&range),
            None => self.draft.marked().unwrap_or_else(|| self.draft.selection().range()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_line_moves_with_the_caret() {
        assert_eq!(slid(0., 50., 80., 101.), 0., "all of it fits");
        assert_eq!(slid(0., 0., 300., 101.), 0.);
        assert_eq!(slid(0., 300., 300., 101.), 200.);
        assert_eq!(slid(200., 250., 300., 101.), 200., "the caret moves first");
        assert_eq!(slid(200., 150., 300., 101.), 150.);
        assert_eq!(slid(200., 220., 220., 101.), 120., "the text got shorter");
        assert_eq!(slid(0., 30., 30., 0.), 30.);
    }

    #[test]
    fn copied_files_are_recognized() {
        let files = |text: &str| -> Vec<String> {
            named_files(text).into_iter().map(|path| path.to_string_lossy().into_owned()).collect()
        };
        assert_eq!(files("file:///a/b.png\r\nfile://localhost/c%20d%C3%A9.txt\r\n"), ["/a/b.png", "/c dé.txt"]);
        assert_eq!(files("file:///100%.txt"), ["/100%.txt"]);
        // Text that only mentions a file stays text.
        for text in ["", "/a/b.png", "see file:///a/b.png", "file:///a\nand more", "file://other/a"] {
            assert!(files(text).is_empty(), "{text}");
        }
    }
}
