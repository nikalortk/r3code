//! What a terminal shows. It reads what the terminal's program writes, and says what to draw.

use std::{cell::RefCell, ops::Range, rc::Rc, time::Instant};

use alacritty_terminal::{
    event::{Event, EventListener, WindowSize},
    grid::{Dimensions, Scroll},
    index::{Column, Line, Point, Side},
    selection::{Selection, SelectionType},
    term::{
        Config, Osc52, Term, TermMode,
        cell::{Cell, Flags},
    },
    vte::ansi::{Color, CursorShape, NamedColor, Processor, Rgb as Parsed},
};

use super::Grid;

/// As many lines as fit in Ghostty's history, with lines of a usual length.
const HISTORY: usize = 10_000;
/// Text that is barely there.
const DIM: f32 = 0.5;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rgb(pub u8, pub u8, pub u8);

impl Rgb {
    pub const fn hex(rgb: u32) -> Self {
        let [_, red, green, blue] = rgb.to_be_bytes();
        Self(red, green, blue)
    }

    fn mix(self, other: Self, amount: f32) -> Self {
        let mix = |from: u8, to: u8| (f32::from(from) + (f32::from(to) - f32::from(from)) * amount).round() as u8;
        Self(mix(self.0, other.0), mix(self.1, other.1), mix(self.2, other.2))
    }
}

/// The colors that programs use by name. They can change them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub foreground: Rgb,
    pub background: Rgb,
    pub cursor: Rgb,
    pub named: [Rgb; 16],
}

impl Palette {
    fn color(&self, index: usize) -> Rgb {
        match index {
            0..16 => self.named[index],
            16..232 => {
                let level = |step: usize| if step == 0 { 0 } else { (55 + 40 * step) as u8 };
                let index = index - 16;
                Rgb(level(index / 36), level(index / 6 % 6), level(index % 6))
            }
            232..256 => {
                let gray = (8 + 10 * (index - 232)) as u8;
                Rgb(gray, gray, gray)
            }
            index if index == NamedColor::Background as usize => self.background,
            index if index == NamedColor::Cursor as usize => self.cursor,
            index if (NamedColor::DimBlack as usize..=NamedColor::DimWhite as usize).contains(&index) => {
                self.named[index - NamedColor::DimBlack as usize].mix(self.background, DIM)
            }
            _ => self.foreground,
        }
    }
}

/// Something that a program wants from outside of its terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Wish {
    /// An answer to what it asked. It reads that as if it had been typed.
    Reply(String),
    Copy(String),
}

/// Keeps what the program asks for until someone has time for it.
#[derive(Clone, Default)]
struct Events(Rc<RefCell<Vec<Event>>>);

impl EventListener for Events {
    fn send_event(&self, event: Event) {
        let matters = matches!(
            event,
            Event::PtyWrite(_) | Event::ClipboardStore(..) | Event::ColorRequest(..) | Event::TextAreaSizeRequest(_)
        );
        if matters {
            self.0.borrow_mut().push(event);
        }
    }
}

impl Dimensions for Grid {
    fn total_lines(&self) -> usize {
        self.screen_lines()
    }

    fn screen_lines(&self) -> usize {
        self.rows.into()
    }

    fn columns(&self) -> usize {
        self.cols.into()
    }
}

/// A place on the screen, counted from its upper left corner.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub column: usize,
    pub row: usize,
}

/// What of the text a selection takes in at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Character,
    Word,
    Line,
}

/// Cells next to each other.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cells {
    pub row: usize,
    pub columns: Range<usize>,
}

/// Text that looks the same all along. Every character of it takes one cell, or all of it takes two.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Run {
    pub columns: Range<usize>,
    pub text: String,
    pub color: Rgb,
    pub is_bold: bool,
    pub is_italic: bool,
}

/// A character that is drawn as a shape, because it has to meet its neighbors.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shape {
    pub columns: Range<usize>,
    pub character: char,
    pub color: Rgb,
}

/// A line through or below some cells.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rule {
    pub columns: Range<usize>,
    pub color: Rgb,
    pub is_through: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    /// Behind the text, where that is not the background.
    pub fills: Vec<(Range<usize>, Rgb)>,
    pub runs: Vec<Run>,
    pub shapes: Vec<Shape>,
    pub rules: Vec<Rule>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Block,
    Beam,
    Underline,
    Hollow,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cursor {
    pub at: Place,
    pub form: Form,
    pub color: Rgb,
    /// How many cells it covers.
    pub width: usize,
    /// What a block covers, in the color that it has there.
    pub covered: Row,
}

/// Everything there is to draw.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Frame {
    pub background: Rgb,
    pub rows: Vec<Row>,
    pub cursor: Option<Cursor>,
    pub selected: Vec<Cells>,
    /// How many lines there are above and below.
    pub above: usize,
    pub below: usize,
}

/// An address on the screen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub url: String,
    pub cells: Vec<Cells>,
}

pub struct Screen {
    term: Term<Events>,
    parser: Processor,
    events: Events,
    grid: Grid,
    palette: Palette,
    /// The size of a character, for programs that draw pictures.
    cell: (u16, u16),
}

impl Screen {
    pub fn new(grid: Grid, palette: Palette) -> Self {
        let events = Events::default();
        Self { term: term(grid, &events), parser: Processor::new(), events, grid, palette, cell: (0, 0) }
    }

    pub fn grid(&self) -> Grid {
        self.grid
    }

    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    /// Whether the program draws on a screen of its own, which has no history.
    pub fn is_alternate(&self) -> bool {
        self.mode().contains(TermMode::ALT_SCREEN)
    }

    /// Whether the program wants to know what the pointer does.
    pub fn wants_pointer(&self) -> bool {
        self.mode().intersects(TermMode::MOUSE_MODE)
    }

    pub fn set_palette(&mut self, palette: Palette) {
        self.palette = palette;
    }

    pub fn set_cell(&mut self, cell: (f32, f32)) {
        self.cell = (cell.0.round() as u16, cell.1.round() as u16);
    }

    /// Lines that are too long now go on in the next one, and the other way round.
    pub fn resize(&mut self, grid: Grid) {
        if self.grid != grid {
            let used = self.used_rows().filter(|_| grid.cols < self.grid.cols);
            if let Some(rows) = used {
                // Without the empty rows at the end, lines that fold don't push others out of sight.
                self.term.resize(Grid { rows, ..self.grid });
                self.term.resize(Grid { rows, ..grid });
            }
            self.grid = grid;
            self.term.resize(grid);
        }
    }

    /// How many rows there is anything on. `None` if some are already out of sight, or if the
    /// program draws the whole screen itself.
    fn used_rows(&self) -> Option<u16> {
        let grid = self.term.grid();
        if self.is_alternate() || grid.history_size() > 0 {
            return None;
        }
        let rows = (0..self.grid.rows).rev();
        let last = rows.into_iter().find(|row| !grid[Line(i32::from(*row))].is_clear()).unwrap_or(0);
        Some(last.max(grid.cursor.point.line.0.max(0) as u16) + 1)
    }

    /// Goes on with what the program wrote.
    pub fn write(&mut self, output: &str) {
        self.parser.advance(&mut self.term, output.as_bytes());
    }

    /// Starts over with what a program wrote before. What it asked for then was answered long ago.
    pub fn replace(&mut self, output: &str) {
        self.term = term(self.grid, &self.events);
        self.parser = Processor::new();
        self.write(output);
        self.events.0.borrow_mut().clear();
    }

    /// Programs can announce that they will write for a while, and that only the end matters. When
    /// to show what there is, in case that the end never comes.
    pub fn held_until(&self) -> Option<Instant> {
        self.parser.sync_timeout().sync_timeout()
    }

    /// Shows what was held back.
    pub fn release(&mut self) {
        self.parser.stop_sync(&mut self.term);
    }

    /// What the program has asked for since the last time.
    pub fn wishes(&mut self) -> Vec<Wish> {
        let events = self.events.0.take();
        let color = |index: usize| {
            let changed = (index < alacritty_terminal::term::color::COUNT).then(|| self.term.colors()[index]).flatten();
            let Rgb(r, g, b) = changed.map_or_else(|| self.palette.color(index), from_parsed);
            Parsed { r, g, b }
        };
        let wish = |event| match event {
            Event::PtyWrite(reply) => Some(Wish::Reply(reply)),
            Event::ClipboardStore(_, text) => Some(Wish::Copy(text)),
            Event::ColorRequest(index, answer) => Some(Wish::Reply(answer(color(index)))),
            Event::TextAreaSizeRequest(answer) => {
                let (cell_width, cell_height) = self.cell;
                let size = WindowSize { num_lines: self.grid.rows, num_cols: self.grid.cols, cell_width, cell_height };
                Some(Wish::Reply(answer(size)))
            }
            _ => None,
        };
        events.into_iter().filter_map(wish).collect()
    }

    /// Moves through the history, up with a negative number.
    pub fn scroll(&mut self, rows: i32) {
        self.term.scroll_display(Scroll::Delta(-rows));
    }

    /// Goes to this many lines above the end.
    pub fn scroll_to(&mut self, below: usize) {
        self.scroll(self.below() as i32 - below as i32);
    }

    pub fn scroll_to_end(&mut self) {
        self.term.scroll_display(Scroll::Bottom);
    }

    fn below(&self) -> usize {
        self.term.grid().display_offset()
    }

    fn point(&self, place: Place) -> Point {
        let (last_column, last_row) = (self.grid.columns() - 1, self.grid.screen_lines() - 1);
        let line = Line(place.row.min(last_row) as i32 - self.below() as i32);
        Point::new(line, Column(place.column.min(last_column)))
    }

    /// Selects from here on. `is_right` is for the right half of the character.
    pub fn select(&mut self, unit: Unit, place: Place, is_right: bool) {
        let kind = match unit {
            Unit::Character => SelectionType::Simple,
            Unit::Word => SelectionType::Semantic,
            Unit::Line => SelectionType::Lines,
        };
        self.term.selection = Some(Selection::new(kind, self.point(place), side(is_right)));
    }

    /// Moves the end of the selection.
    pub fn select_to(&mut self, place: Place, is_right: bool) {
        let point = self.point(place);
        if let Some(selection) = &mut self.term.selection {
            selection.update(point, side(is_right));
        }
    }

    pub fn select_all(&mut self) {
        let (top, bottom) = (self.term.topmost_line(), self.term.bottommost_line());
        let mut selection = Selection::new(SelectionType::Simple, Point::new(top, Column(0)), Side::Left);
        selection.update(Point::new(bottom, self.term.last_column()), Side::Right);
        self.term.selection = Some(selection);
    }

    /// Returns whether anything was selected.
    pub fn deselect(&mut self) -> bool {
        self.term.selection.take().is_some()
    }

    pub fn selected(&self) -> Option<String> {
        self.term.selection_to_string().filter(|text| !text.is_empty())
    }

    fn color(&self, color: Color) -> Rgb {
        let index = match color {
            Color::Spec(rgb) => return from_parsed(rgb),
            Color::Named(name) => name as usize,
            Color::Indexed(index) => index.into(),
        };
        self.term.colors()[index].map_or_else(|| self.palette.color(index), from_parsed)
    }

    /// The colors of a cell's text, and behind it.
    fn colors(&self, cell: &Cell) -> (Rgb, Rgb) {
        let (mut front, mut back) = (self.color(cell.fg), self.color(cell.bg));
        if cell.flags.contains(Flags::INVERSE) {
            (front, back) = (back, front);
        }
        if cell.flags.contains(Flags::DIM) {
            front = front.mix(back, DIM);
        }
        (front, back)
    }

    /// `has_keys` is for the terminal that is being typed into.
    pub fn frame(&self, has_keys: bool) -> Frame {
        let (below, rows) = (self.below(), self.grid.screen_lines());
        let background = self.color(Color::Named(NamedColor::Background));
        let line = |row: usize| &self.term.grid()[Line(row as i32 - below as i32)];
        let draw = |row: usize| {
            let mut drawn = Row::default();
            for column in 0..self.grid.columns() {
                let cell = &line(row)[Column(column)];
                let (front, back) = self.colors(cell);
                drawn.add(cell, column, front, (back != background).then_some(back));
            }
            drawn
        };
        let content = self.term.renderable_content();
        let (point, shape) = (content.cursor.point, content.cursor.shape);
        let at = Place { column: point.column.0, row: (point.line.0 + below as i32).max(0) as usize };
        let form = match shape {
            CursorShape::Hidden => None,
            _ if !has_keys => Some(Form::Hollow),
            CursorShape::Block => Some(Form::Block),
            CursorShape::Beam => Some(Form::Beam),
            CursorShape::Underline => Some(Form::Underline),
            CursorShape::HollowBlock => Some(Form::Hollow),
        };
        let cursor = form.filter(|_| at.row < rows).map(|form| {
            let cell = &self.term.grid()[point];
            let mut covered = Row::default();
            covered.add(cell, at.column, self.colors(cell).1, None);
            let width = if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            Cursor { at, form, color: self.color(Color::Named(NamedColor::Cursor)), width, covered }
        });
        let selected = content.selection.map(|selection| {
            let rows = (0..rows).filter_map(|row| {
                let line = Line(row as i32 - below as i32);
                if line < selection.start.line || line > selection.end.line {
                    return None;
                }
                let start = if line == selection.start.line { selection.start.column.0 } else { 0 };
                let end = if line == selection.end.line { selection.end.column.0 + 1 } else { self.grid.columns() };
                Some(Cells { row, columns: start..end })
            });
            rows.collect()
        });
        Frame {
            background,
            rows: (0..rows).map(draw).collect(),
            cursor,
            selected: selected.unwrap_or_default(),
            above: self.term.history_size() - below,
            below,
        }
    }

    /// The address at a place, which can go on over several rows.
    pub fn link_at(&self, place: Place) -> Option<Link> {
        let grid = self.term.grid();
        let point = self.point(place);
        let wraps = |line: Line| grid[line][self.term.last_column()].flags.contains(Flags::WRAPLINE);
        let (mut first, mut last) = (point.line, point.line);
        while first > self.term.topmost_line() && wraps(first - 1i32) {
            first -= 1i32;
        }
        while last < self.term.bottommost_line() && wraps(last) {
            last += 1i32;
        }
        let points: Vec<Point> = (first.0..=last.0)
            .flat_map(|line| (0..self.grid.columns()).map(move |column| Point::new(Line(line), Column(column))))
            .collect();
        let clicked = points.iter().position(|known| *known == point)?;
        let (url, range) = if let Some(link) = grid[point].hyperlink() {
            let is_part = |point: &&Point| grid[**point].hyperlink().as_ref() == Some(&link);
            let start = clicked - points[..clicked].iter().rev().take_while(is_part).count();
            let end = clicked + points[clicked..].iter().take_while(is_part).count();
            (link.uri().to_owned(), start..end)
        } else {
            let text: Vec<char> = points.iter().map(|point| grid[*point].c).collect();
            let range = address_at(&text, clicked)?;
            (text[range.clone()].iter().collect(), range)
        };
        let below = self.below() as i32;
        let mut cells: Vec<Cells> = Vec::new();
        for point in &points[range] {
            let Ok(row) = usize::try_from(point.line.0 + below) else { continue };
            match cells.last_mut().filter(|cells| cells.row == row) {
                Some(cells) => cells.columns.end = point.column.0 + 1,
                None => cells.push(Cells { row, columns: point.column.0..point.column.0 + 1 }),
            }
        }
        Some(Link { url, cells })
    }

    /// Everything on the screen as text.
    #[cfg(test)]
    fn text(&self) -> Vec<String> {
        let line = |row: u16| {
            let cells = &self.term.grid()[Line(i32::from(row)) - self.below()];
            let text: String = (0..self.grid.columns()).map(|column| cells[Column(column)].c).collect();
            text.trim_end().to_owned()
        };
        (0..self.grid.rows).map(line).collect()
    }
}

fn term(grid: Grid, events: &Events) -> Term<Events> {
    let config = Config { scrolling_history: HISTORY, osc52: Osc52::OnlyCopy, ..Config::default() };
    Term::new(config, &grid, events.clone())
}

fn side(is_right: bool) -> Side {
    if is_right { Side::Right } else { Side::Left }
}

fn from_parsed(Parsed { r, g, b }: Parsed) -> Rgb {
    Rgb(r, g, b)
}

/// The part of a line that is an address and has this place in it.
fn address_at(text: &[char], place: usize) -> Option<Range<usize>> {
    const STARTS: [&str; 2] = ["https://", "http://"];
    let belongs = |character: char| !character.is_whitespace() && !"\0<>\"'`{}|\\^".contains(character);
    if !belongs(*text.get(place)?) {
        return None;
    }
    let word_start = place - text[..place].iter().rev().take_while(|character| belongs(**character)).count();
    let word_end = place + text[place..].iter().take_while(|character| belongs(**character)).count();
    let begins = |at: &usize| {
        let has = |start: &str| start.chars().eq(text[*at..word_end].iter().copied().take(start.len()));
        STARTS.into_iter().any(has)
    };
    let start = (word_start..=place).rev().find(begins)?;
    let mut end = word_end;
    while let Some(last) = text[start..end].last() {
        let count = |character: char| text[start..end].iter().filter(|known| **known == character).count();
        let is_extra = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '*' => true,
            // A closing bracket belongs to the address if it also opens there.
            ')' => count(')') > count('('),
            ']' => count(']') > count('['),
            _ => false,
        };
        if !is_extra {
            break;
        }
        end -= 1;
    }
    (place < end).then_some(start..end)
}

/// Characters that have to meet their neighbors: lines, blocks, and the arrows of prompts. Fonts
/// leave gaps there.
pub fn is_shape(character: char) -> bool {
    matches!(character, '\u{2500}'..='\u{2503}' | '\u{250c}'..='\u{254b}' | '\u{256d}'..='\u{2570}'
        | '\u{2574}'..='\u{2590}' | '\u{2594}'..='\u{259f}' | '\u{e0b0}'..='\u{e0bf}')
}

impl Row {
    fn add(&mut self, cell: &Cell, column: usize, color: Rgb, fill: Option<Rgb>) {
        let columns = column..column + 1;
        if let Some(fill) = fill {
            match self.fills.last_mut().filter(|(known, color)| known.end == column && *color == fill) {
                Some((known, _)) => known.end += 1,
                None => self.fills.push((columns.clone(), fill)),
            }
        }
        if cell.flags.contains(Flags::HIDDEN) {
            return;
        }
        for (flags, is_through) in [(Flags::ALL_UNDERLINES, false), (Flags::STRIKEOUT, true)] {
            if cell.flags.intersects(flags) {
                let same = |rule: &&mut Rule| {
                    rule.columns.end == column && rule.color == color && rule.is_through == is_through
                };
                match self.rules.iter_mut().rev().take(2).find(same) {
                    Some(rule) => rule.columns.end += 1,
                    None => self.rules.push(Rule { columns: columns.clone(), color, is_through }),
                }
            }
        }
        if cell.flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
            return;
        }
        if is_shape(cell.c) {
            // Lines over many cells are one shape.
            let same = |shape: &&mut Shape| {
                shape.columns.end == column
                    && shape.color == color
                    && shape.character == cell.c
                    && "─━█▀▄".contains(cell.c)
            };
            match self.shapes.last_mut().filter(same) {
                Some(shape) => shape.columns.end += 1,
                None => self.shapes.push(Shape { columns, character: cell.c, color }),
            }
            return;
        }
        let character = if cell.c == '\t' || cell.c == '\0' { ' ' } else { cell.c };
        let marks = cell.zerowidth().unwrap_or_default();
        if character == ' ' && marks.is_empty() {
            // Spaces only matter between words.
            return;
        }
        let is_wide = cell.flags.contains(Flags::WIDE_CHAR);
        let (is_bold, is_italic) = (cell.flags.contains(Flags::BOLD), cell.flags.contains(Flags::ITALIC));
        let run = match self.runs.last_mut().filter(|run| {
            let fits = run.columns.end <= column && run.text.chars().next_back().is_some_and(|last| last.is_ascii());
            // What is drawn with another font is on its own, because nobody knows how wide it is.
            !is_wide && character.is_ascii() && fits && is_bold == run.is_bold && is_italic == run.is_italic
                && run.color == color
                // Words that are far apart are cheaper on their own.
                && column - run.columns.end <= 4
        }) {
            Some(run) => {
                run.text.extend(std::iter::repeat_n(' ', column - run.columns.end));
                run.columns.end = column + 1;
                run
            }
            None => {
                let columns = if is_wide { column..column + 2 } else { columns };
                self.runs.push(Run { columns, text: String::new(), color, is_bold, is_italic });
                self.runs.last_mut().expect("it was just added")
            }
        };
        run.text.push(character);
        run.text.extend(marks);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PALETTE: Palette = Palette {
        foreground: Rgb(200, 200, 200),
        background: Rgb(0, 0, 0),
        cursor: Rgb(1, 2, 3),
        named: [Rgb(9, 9, 9); 16],
    };

    fn screen(cols: u16, rows: u16, output: &str) -> Screen {
        let mut screen = Screen::new(Grid { cols, rows }, PALETTE);
        screen.write(output);
        screen
    }

    fn place(column: usize, row: usize) -> Place {
        Place { column, row }
    }

    #[test]
    fn it_shows_what_a_program_writes() {
        let mut screen = screen(10, 3, "one\r\ntwo\r\n\x1b[1;31mthree\x1b[0m");
        assert_eq!(screen.text(), ["one", "two", "three"]);
        let frame = screen.frame(true);
        let run = &frame.rows[2].runs[0];
        assert_eq!((&*run.text, run.columns.clone(), run.color, run.is_bold), ("three", 0..5, Rgb(9, 9, 9), true));
        let cursor = frame.cursor.unwrap();
        assert_eq!((cursor.at, cursor.form), (place(5, 2), Form::Block));
        assert_eq!(screen.frame(false).cursor.unwrap().form, Form::Hollow);
        screen.write("\r\nfour\x1b[?25l");
        assert_eq!(screen.text(), ["two", "three", "four"]);
        let frame = screen.frame(true);
        assert_eq!((frame.above, frame.below, frame.cursor), (1, 0, None));
    }

    #[test]
    fn letters_split_over_two_messages_survive() {
        let mut screen = screen(10, 1, "\x1b[3");
        screen.write("2mé");
        assert_eq!(screen.frame(true).rows[0].runs[0].color, Rgb(9, 9, 9));
    }

    #[test]
    fn the_history_scrolls() {
        let lines: Vec<String> = (0..20).map(|line| line.to_string()).collect();
        let mut screen = screen(10, 4, &lines.join("\r\n"));
        screen.scroll(-3);
        assert_eq!(screen.text(), ["13", "14", "15", "16"]);
        // What is written meanwhile does not move what the user reads.
        screen.write("\r\n20");
        assert_eq!(screen.text(), ["13", "14", "15", "16"]);
        let frame = screen.frame(true);
        assert_eq!((frame.above, frame.below, frame.cursor), (13, 4, None));
        screen.scroll_to(1);
        assert_eq!(screen.text(), ["16", "17", "18", "19"]);
        screen.scroll_to_end();
        assert_eq!(screen.text()[3], "20");
    }

    #[test]
    fn lines_fold_when_it_gets_narrower() {
        let mut screen = screen(10, 3, "abcdefgh");
        screen.resize(Grid { cols: 5, rows: 3 });
        assert_eq!(screen.text()[..2], ["abcde", "fgh"], "there is room for all of it");
        screen.resize(Grid { cols: 10, rows: 3 });
        assert_eq!(screen.text()[0], "abcdefgh");
    }

    #[test]
    fn only_what_does_not_fit_goes_to_the_history() {
        let mut screen = screen(10, 3, "abcdefgh\r\n12345678\r\n$ ");
        screen.resize(Grid { cols: 5, rows: 3 });
        assert_eq!(screen.text(), ["12345", "678", "$"]);
        screen.scroll(-2);
        assert_eq!(screen.text(), ["abcde", "fgh", "12345"]);
        screen.scroll_to_end();
        screen.resize(Grid { cols: 5, rows: 5 });
        assert_eq!(screen.text(), ["abcde", "fgh", "12345", "678", "$"]);
    }

    #[test]
    fn text_can_be_selected() {
        let mut screen = screen(20, 2, "cargo test --all\r\nok");
        assert_eq!(screen.selected(), None);
        screen.select(Unit::Word, place(7, 0), false);
        assert_eq!(screen.selected().as_deref(), Some("test"));
        screen.select(Unit::Character, place(6, 0), false);
        screen.select_to(place(1, 1), true);
        assert_eq!(screen.selected().as_deref(), Some("test --all\nok"));
        let selected = screen.frame(true).selected;
        assert_eq!(selected, [Cells { row: 0, columns: 6..20 }, Cells { row: 1, columns: 0..2 }]);
        screen.select_all();
        assert_eq!(screen.selected().as_deref(), Some("cargo test --all\nok"));
        assert!(screen.deselect() && !screen.deselect());
    }

    #[test]
    fn programs_get_answers() {
        let mut screen = screen(20, 5, "ab\x1b[6n\x1b]11;?\x07\x1b]52;c;aGk=\x07");
        assert_eq!(
            screen.wishes(),
            [
                Wish::Reply("\x1b[1;3R".into()),
                Wish::Reply("\x1b]11;rgb:0000/0000/0000\x07".into()),
                Wish::Copy("hi".into())
            ]
        );
        assert!(screen.wishes().is_empty());
        screen.replace("\x1b[6nagain");
        assert!(screen.wishes().is_empty(), "this was asked before");
        assert_eq!(screen.text()[0], "again");
    }

    #[test]
    fn what_has_to_meet_is_drawn_as_shapes() {
        let screen = screen(20, 1, "a──┐ 漢b\x1b[41m  \x1b[0;4mu\x1b[0m");
        let row = &screen.frame(true).rows[0];
        let shapes: Vec<_> = row.shapes.iter().map(|shape| (shape.character, shape.columns.clone())).collect();
        assert_eq!(shapes, [('─', 1..3), ('┐', 3..4)]);
        let runs: Vec<_> = row.runs.iter().map(|run| (&*run.text, run.columns.clone())).collect();
        assert_eq!(runs, [("a", 0..1), ("漢", 5..7), ("b  u", 7..11)]);
        assert_eq!(row.fills, [(8..10, Rgb(9, 9, 9))]);
        assert_eq!(row.rules[0].columns, 10..11);
    }

    #[test]
    fn what_is_held_back_shows_at_the_end() {
        let mut screen = screen(10, 1, "\x1b[?2026hab");
        assert!(screen.held_until().is_some());
        assert_eq!(screen.text(), [""]);
        screen.release();
        assert_eq!(screen.text(), ["ab"]);
        assert_eq!(screen.held_until(), None);
    }

    #[test]
    fn addresses_are_found() {
        let mut screen = screen(20, 3, "see (http://localhost:3000/a_(b)), ok");
        let link = screen.link_at(place(2, 1)).unwrap();
        assert_eq!(link.url, "http://localhost:3000/a_(b)");
        assert_eq!(link.cells, [Cells { row: 0, columns: 5..20 }, Cells { row: 1, columns: 0..12 }]);
        assert_eq!(screen.link_at(place(1, 0)), None);
        assert_eq!(screen.link_at(place(12, 1)), None);
        screen.replace("\x1b]8;;https://example.com\x07here\x1b]8;;\x07 not");
        assert_eq!(screen.link_at(place(2, 0)).unwrap().url, "https://example.com");
        assert_eq!(screen.link_at(place(6, 0)), None);
    }

    #[test]
    fn colors_come_from_the_palette_unless_programs_change_them() {
        assert_eq!(PALETTE.color(16), Rgb(0, 0, 0));
        assert_eq!(PALETTE.color(196), Rgb(255, 0, 0));
        assert_eq!(PALETTE.color(255), Rgb(238, 238, 238));
        let color = |output: &str| screen(5, 1, output).frame(true).rows[0].runs[0].color;
        assert_eq!(color("\x1b[38;2;1;2;3mx"), Rgb(1, 2, 3));
        assert_eq!(color("\x1b]4;1;#010203\x07\x1b[31mx"), Rgb(1, 2, 3));
        assert_eq!(color("\x1b[2mx"), Rgb(100, 100, 100));
        assert_eq!(color("\x1b[7mx"), PALETTE.background);
    }
}
