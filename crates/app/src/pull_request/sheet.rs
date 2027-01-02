//! Paints the lines of a file's changes. Elements for each of them would take too long.

use std::{iter, ops::Range};

use gpui::{App, Bounds, Hsla, Pixels, Point, ShapedLine, SharedString, TextRun, Window, fill, point, px, size};
use r3code_core::{
    highlight::{PLAIN, Token},
    pull_request::diff::{Colors, File, RowKind},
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
    pub rows: Range<usize>,
    /// Where the code begins.
    gutter: f32,
    /// How wide the longest line is.
    pub widest: f32,
}

struct SheetLine {
    kind: RowKind,
    number: Option<ShapedLine>,
    /// More than one when it is broken.
    parts: Vec<ShapedLine>,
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
    /// Sets some lines. With `wrap`, they are broken where they are wider than that.
    pub fn new(
        file: &File,
        colors: Option<&Colors>,
        rows: Range<usize>,
        wrap: Option<f32>,
        window: &Window,
        fonts: &Fonts,
    ) -> Self {
        let look = Type { size: SIZE, line_height: LINE, color: theme().muted, ..Type::body() };
        let digit = f32::from(look.shape_code("0", window, fonts).width);
        let gutter = BAR + SPACE + digit * file.digits().max(3) as f32 + SPACE;
        let lines = file.rows[rows.clone()].iter().enumerate().map(|(index, row)| {
            let tokens = colors.and_then(|colors| colors.get(rows.start + index)).map_or(&[][..], |tokens| tokens);
            let (text, tokens) = expand(file.text(row), tokens);
            let parts = match wrap {
                Some(width) => code_lines(&text, (width - gutter - SPACE).max(80.), SIZE, window, fonts),
                None => iter::once(0..text.len()).collect(),
            };
            let mut parts: Vec<_> = parts.into_iter().map(|part| shape(&text, part, &tokens, window, fonts)).collect();
            if parts.is_empty() {
                parts.push(shape("", 0..0, &[], window, fonts));
            }
            let number = row.line.new.or(row.line.old).map(|number| {
                let look = Type { color: change_color(row.kind).unwrap_or(fade(theme().muted, 0.8)), ..look };
                look.shape_code(&number.to_string(), window, fonts)
            });
            SheetLine { kind: row.kind, number, parts }
        });
        let lines: Vec<_> = lines.collect();
        let widths = lines.iter().flat_map(|line| &line.parts).map(|part| f32::from(part.width));
        let widest = gutter + widths.fold(0., f32::max) + SPACE;
        Self { lines, rows, gutter, widest }
    }

    pub fn height(&self) -> f32 {
        self.lines.iter().map(|line| line.parts.len()).sum::<usize>() as f32 * LINE
    }

    /// The row at a position, and whether that is on its number.
    pub fn row_at(&self, (x, y): (f32, f32)) -> Option<(usize, bool)> {
        let mut bottom = 0.;
        let index = self.lines.iter().position(|line| {
            bottom += line.parts.len() as f32 * LINE;
            y < bottom
        })?;
        (y >= 0.).then_some((self.rows.start + index, x < self.gutter))
    }

    /// Paints the lines. `moved` is how far the code is scrolled to the side. The row in `marked`
    /// has a button to comment on it.
    pub fn paint(&self, bounds: Bounds<Pixels>, moved: f32, marked: Option<usize>, window: &mut Window, cx: &mut App) {
        let visible = window.content_mask().bounds;
        let (above, _) = text::extent(&Fonts::get(cx).code(), SIZE, LINE, window);
        let width = bounds.size.width;
        let mut top = bounds.top();
        for (index, line) in self.lines.iter().enumerate() {
            let height = px(line.parts.len() as f32 * LINE);
            let bottom = top + height;
            if bottom < visible.top() {
                top = bottom;
                continue;
            }
            if top > visible.bottom() {
                break;
            }
            let corner = point(bounds.left(), top);
            let change = change_color(line.kind);
            let strength = if theme().is_dark { 0.2 } else { 0.12 };
            let back = change.map_or(theme().code, |color| cover(theme().code, fade(color, strength)));
            window.paint_quad(fill(Bounds::new(corner, size(width, height)), back));
            let code = Bounds::new(corner + point(px(self.gutter), px(0.)), size(width - px(self.gutter), height));
            window.with_content_mask(Some(gpui::ContentMask { bounds: code }), |window| {
                for (number, part) in line.parts.iter().enumerate() {
                    let baseline = px(number as f32 * LINE + above) - part.ascent;
                    paint_line(part, code.origin + point(px(-moved), baseline), window, cx);
                }
            });
            if let Some(color) = change {
                window.paint_quad(fill(Bounds::new(corner, size(px(BAR), height)), color));
            }
            if let Some(number) = &line.number {
                let left = px(self.gutter - SPACE) - number.width;
                paint_line(number, corner + point(left, px(above) - number.ascent), window, cx);
            }
            if marked == Some(self.rows.start + index) {
                self.paint_button(corner, window, cx);
            }
            top = bottom;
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
