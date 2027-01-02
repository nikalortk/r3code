//! Paints the lines of a file's changes. Elements for each of them would take too long.

use std::{iter, ops::Range};

use gpui::{
    App, Bounds, Hsla, Pixels, Point, ShapedLine, SharedString, TextRun, Window, fill, pattern_slash, point, px, size,
};
use r3code_core::{
    highlight::{PLAIN, Token},
    pull_request::diff::{Colors, File, RowKind, Shown},
};

use crate::{
    assets::{Icon, Symbol},
    canvas::{Rect, paint_line, paint_symbol},
    document::code_lines,
    text::{self, Type},
    theme::{Fonts, cover, fade, hex, theme},
};

pub const LINE: f32 = 20.;
const SIZE: f32 = 13.;
/// At the left edge of lines that changed.
const BAR: f32 = 4.;
/// Between the number and the code, and around both.
const SPACE: f32 = 8.;
const TAB: usize = 2;
/// Nobody reads further than this, and setting it would take long.
const LONGEST: usize = 4000;

/// Some lines of a file, set in the font for code.
pub struct Sheet {
    lines: Vec<SheetLine>,
    pub shown: Range<usize>,
    /// Where the code begins in its column.
    gutter: f32,
    /// How wide the longest line is.
    pub widest: f32,
    /// How wide one version of the file is.
    pub column: f32,
}

/// What stands at one height: a row over the whole width, or one of each version of the file.
struct SheetLine {
    sides: Vec<Option<Side>>,
    /// How many lines it takes when the longer side is broken.
    height: usize,
}

struct Side {
    row: usize,
    kind: RowKind,
    number: Option<ShapedLine>,
    /// More than one when it is broken.
    parts: Vec<ShapedLine>,
}

/// Where a pointer is among the lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    pub row: usize,
    /// The column, which is the second one on the right of two.
    side: usize,
    pub is_on_number: bool,
}

/// How the lines stand on the page.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Setting {
    pub width: f32,
    pub wraps: bool,
}

/// Green or red, by what happened to the line.
fn change_color(kind: RowKind) -> Option<Hsla> {
    let (light, dark) = match kind {
        RowKind::Added => (0x0e6944, 0x07c480),
        RowKind::Deleted => (0xb3242c, 0xff2e3f),
        RowKind::Context | RowKind::Gap(_) => return None,
    };
    Some(hex(if theme().is_dark { dark } else { light }))
}

/// Writes tabs as spaces, and moves the ends of the tokens along.
fn expand(line: &str, tokens: &[Token]) -> (String, Vec<Token>) {
    let end = (0..=LONGEST.min(line.len())).rev().find(|&end| line.is_char_boundary(end)).unwrap_or(0);
    let mut text = String::with_capacity(end);
    let mut moved = Vec::with_capacity(tokens.len() + 1);
    let mut tokens = tokens.iter().peekable();
    let mut column = 0;
    for (at, letter) in line[..end].char_indices() {
        while let Some(token) = tokens.next_if(|token| token.end <= at) {
            moved.push(Token { end: text.len(), kind: token.kind });
        }
        if letter == '\t' {
            let width = TAB - column % TAB;
            text.extend(iter::repeat_n(' ', width));
            column += width;
        } else {
            text.push(letter);
            column += 1;
        }
    }
    let kind = tokens.next().map_or(PLAIN, |token| token.kind);
    moved.push(Token { end: text.len(), kind });
    (text, moved)
}

/// Shapes a part of a line in the colors of its tokens.
fn shape(text: &str, part: Range<usize>, tokens: &[Token], window: &Window, fonts: &Fonts) -> ShapedLine {
    let font = fonts.code();
    let mut at = part.start;
    let mut runs = Vec::new();
    for token in &tokens[tokens.partition_point(|token| token.end <= part.start)..] {
        let end = token.end.min(part.end);
        if end <= at {
            break;
        }
        runs.push(TextRun {
            len: end - at,
            font: font.clone(),
            color: theme().syntax(token.kind),
            background_color: None,
            underline: None,
            strikethrough: None,
        });
        at = end;
    }
    window.text_system().shape_line(SharedString::new(&text[part]), px(SIZE), &runs, None)
}

impl Sheet {
    /// Sets some of the lines that `all` lists.
    pub fn new(
        file: &File,
        colors: Option<&Colors>,
        (all, shown): (&[Shown], Range<usize>),
        setting: Setting,
        window: &Window,
        fonts: &Fonts,
    ) -> Self {
        let digit = f32::from(number_look(theme().muted).shape_code("0", window, fonts).width);
        let gutter = BAR + SPACE + digit * file.digits().max(3) as f32 + SPACE;
        let is_split = all[shown.clone()].iter().any(|line| matches!(line, Shown::Halves(..)));
        let column = if is_split { setting.width / 2. } else { setting.width };
        let room = setting.wraps.then_some((column - gutter - SPACE).max(80.));
        let side = |row: usize, is_old: bool| Side::new(file, colors, row, is_old, room, window, fonts);
        let lines = all[shown.clone()].iter().map(|&line| {
            let sides = match line {
                Shown::Whole(row) => vec![Some(side(row, false))],
                Shown::Halves(old, new) => vec![old.map(|row| side(row, true)), new.map(|row| side(row, false))],
            };
            let height = sides.iter().flatten().map(|side| side.parts.len()).max().unwrap_or(1);
            SheetLine { sides, height }
        });
        let lines: Vec<_> = lines.collect();
        let parts = lines.iter().flat_map(|line| &line.sides).flatten().flat_map(|side| &side.parts);
        let widest = gutter + parts.map(|part| f32::from(part.width)).fold(0., f32::max) + SPACE;
        Self { lines, shown, gutter, widest, column }
    }

    pub fn height(&self) -> f32 {
        self.lines.iter().map(|line| line.height).sum::<usize>() as f32 * LINE
    }

    pub fn spot(&self, (x, y): (f32, f32)) -> Option<Spot> {
        let mut bottom = 0.;
        let line = self.lines.iter().find(|line| {
            bottom += line.height as f32 * LINE;
            y < bottom
        })?;
        let side = ((x / self.column).max(0.) as usize).min(line.sides.len() - 1);
        let row = line.sides[side].as_ref()?.row;
        let is_on_number = x - side as f32 * self.column < self.gutter;
        (y >= 0.).then_some(Spot { row, side, is_on_number })
    }

    /// Paints the lines. `moved` is how far the code is scrolled to the side. The row at `marked`
    /// has a button to comment on it.
    pub fn paint(&self, bounds: Bounds<Pixels>, moved: f32, marked: Option<Spot>, window: &mut Window, cx: &mut App) {
        let visible = window.content_mask().bounds;
        let mut top = bounds.top();
        for line in &self.lines {
            let height = px(line.height as f32 * LINE);
            let bottom = top + height;
            if bottom < visible.top() {
                top = bottom;
                continue;
            }
            if top > visible.bottom() {
                break;
            }
            for (index, side) in line.sides.iter().enumerate() {
                let left = px(index as f32 * self.column);
                let corner = point(bounds.left() + left, top);
                // The last one goes up to the edge.
                let width = if index + 1 == line.sides.len() { bounds.size.width - left } else { px(self.column) };
                let place = Bounds::new(corner, size(width, height));
                let Some(side) = side else {
                    window.paint_quad(fill(place, theme().code));
                    window.paint_quad(fill(place, pattern_slash(fade(theme().foreground, 0.08), 1., 5.)));
                    continue;
                };
                self.paint_side(side, place, moved, window, cx);
                if marked.is_some_and(|spot| (spot.row, spot.side) == (side.row, index)) {
                    self.paint_button(corner, window, cx);
                }
            }
            top = bottom;
        }
    }

    fn paint_side(&self, side: &Side, place: Bounds<Pixels>, moved: f32, window: &mut Window, cx: &mut App) {
        let (above, _) = text::extent(&Fonts::get(cx).code(), SIZE, LINE, window);
        let (corner, height) = (place.origin, place.size.height);
        let change = change_color(side.kind);
        let strength = if theme().is_dark { 0.2 } else { 0.12 };
        let back = change.map_or(theme().code, |color| cover(theme().code, fade(color, strength)));
        window.paint_quad(fill(place, back));
        let gutter = px(self.gutter);
        let code = Bounds::new(corner + point(gutter, px(0.)), size(place.size.width - gutter, height));
        window.with_content_mask(Some(gpui::ContentMask { bounds: code }), |window| {
            for (number, part) in side.parts.iter().enumerate() {
                let baseline = px(number as f32 * LINE + above) - part.ascent;
                paint_line(part, code.origin + point(px(-moved), baseline), window, cx);
            }
        });
        if let Some(color) = change {
            window.paint_quad(fill(Bounds::new(corner, size(px(BAR), height)), color));
        }
        if let Some(number) = &side.number {
            let left = px(self.gutter - SPACE) - number.width;
            paint_line(number, corner + point(left, px(above) - number.ascent), window, cx);
        }
    }

    /// The button that begins a comment, on the line's number.
    fn paint_button(&self, corner: Point<Pixels>, window: &mut Window, cx: &mut App) {
        let place = Rect::new(self.gutter - LINE, 0., LINE, LINE);
        let bounds = place.at(corner);
        window.paint_quad(fill(bounds, theme().primary).corner_radii(px(theme().round(4.))));
        let symbol = place.center(14.).at(corner);
        paint_symbol(Symbol::Icon(Icon::Plus), symbol, theme().primary_text, window, cx);
    }
}

fn number_look(color: Hsla) -> Type {
    Type { size: SIZE, line_height: LINE, color, ..Type::body() }
}

impl Side {
    /// `room` is how wide the code can be before it breaks.
    fn new(
        file: &File,
        colors: Option<&Colors>,
        index: usize,
        is_old: bool,
        room: Option<f32>,
        window: &Window,
        fonts: &Fonts,
    ) -> Self {
        let row = &file.rows[index];
        let tokens = colors.and_then(|colors| colors.get(index)).map_or(&[][..], |tokens| tokens);
        let (text, tokens) = expand(file.text(row), tokens);
        let parts = match room {
            Some(room) => code_lines(&text, room, SIZE, window, fonts),
            None => iter::once(0..text.len()).collect(),
        };
        let mut parts: Vec<_> = parts.into_iter().map(|part| shape(&text, part, &tokens, window, fonts)).collect();
        if parts.is_empty() {
            parts.push(shape("", 0..0, &[], window, fonts));
        }
        let line = if is_old { row.line.old } else { row.line.new.or(row.line.old) };
        let color = change_color(row.kind).unwrap_or(fade(theme().muted, 0.8));
        let number = line.map(|number| number_look(color).shape_code(&number.to_string(), window, fonts));
        Self { row: index, kind: row.kind, number, parts }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn token(end: usize, kind: u8) -> Token {
        Token { end, kind }
    }

    #[test]
    fn tabs_reach_to_the_next_column() {
        let (text, tokens) = expand("\ta\tb", &[token(1, 1), token(2, 2), token(4, 3)]);
        assert_eq!(text, "  a b");
        let ends: Vec<_> = tokens.iter().map(|token| (token.end, token.kind)).collect();
        assert_eq!(ends, [(2, 1), (3, 2), (5, 3)]);
    }

    #[test]
    fn endless_lines_are_cut_between_letters() {
        let (text, tokens) = expand(&"ж".repeat(LONGEST), &[]);
        assert_eq!(text.len(), LONGEST);
        assert_eq!(tokens.len(), 1);
        assert_eq!(expand("", &[]).0, "");
    }
}
