//! Lays out Markdown.

use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

use gpui::{FontWeight, Window, px};
use r3code_core::{
    markdown::{Block, CodeBlock, Grid, Image, List, ListItem, RichText, Table, TableAlignment},
    theme::css::Part,
};

use crate::{
    assets::{Icon, Symbol},
    canvas::{Canvas, CodeLines, CopyButton, Header, Ink, Item, LinkArea, Rect, Scroll},
    files::{file_icon, language_icon},
    images::Loaded,
    text::{Align, Text, Type, wrap_code},
    theme::{Fonts, fade, theme},
};

const LIST_GUTTER: f32 = 20.;
/// Images in replies are at most this wide and high.
pub const MAX_IMAGE: f32 = 480.;

pub struct Layouter<'a> {
    pub window: &'a Window,
    pub fonts: &'a Fonts,
    /// Finds the image that a document refers to, for the most room that it can have.
    pub images: &'a mut dyn FnMut(&str, (f32, f32)) -> Loaded,
    pub setting: Setting,
    /// The number of the next leaf, as `excerpt` counts them.
    pub leaf: u32,
}

/// Where a document stands.
#[derive(Clone, Copy)]
pub struct Setting {
    pub width: f32,
    pub base: Type,
    /// Prompts number lists plainly, however deep they are.
    pub is_prompt: bool,
}

impl Setting {
    pub const fn new(width: f32, base: Type) -> Self {
        Self { width, base, is_prompt: false }
    }
}

#[derive(Clone, Copy)]
struct Place {
    x: f32,
    y: f32,
    width: f32,
}

#[derive(Clone, Copy)]
struct Context {
    base: Type,
    /// How many lists of each kind are around the text.
    bullets: usize,
    numbers: usize,
    align: Align,
}

impl Layouter<'_> {
    /// The canvas is as wide as the text needs it to be.
    pub fn lay_out(&mut self, blocks: &[Arc<Block>]) -> Canvas {
        let mut canvas = Canvas::default();
        let context = Context { base: self.setting.base, bullets: 0, numbers: 0, align: Align::Start };
        canvas.height = self.blocks(blocks, Place { x: 0., y: 0., width: self.setting.width }, context, &mut canvas);
        canvas
    }

    fn next_leaf(&mut self) -> u32 {
        self.leaf += 1;
        self.leaf - 1
    }

    /// Adds blocks and returns their height.
    fn blocks(&mut self, blocks: &[Arc<Block>], at: Place, context: Context, canvas: &mut Canvas) -> f32 {
        let mut height = 0.;
        for (index, block) in blocks.iter().enumerate() {
            if index > 0 {
                height += blocks[index - 1].gap_to(block);
            }
            height += self.block(block, Place { y: at.y + height, ..at }, context, canvas);
        }
        height
    }

    fn block(&mut self, block: &Arc<Block>, at: Place, context: Context, canvas: &mut Canvas) -> f32 {
        match &**block {
            Block::Paragraph(text) => self.text(text, context.base, context.align, at, canvas),
            Block::Heading(level, text) => self.text(text, heading(*level), context.align, at, canvas),
            Block::List(list) => self.list(list, at, context, canvas),
            Block::Quote(blocks) => {
                const EDGE: f32 = 2. + 12.8;
                let inside = Place { x: at.x + EDGE, width: at.width - EDGE, ..at };
                let height = self.blocks(blocks, inside, context, canvas);
                let color = fade(context.base.color, 0.35);
                canvas.push(Item::Quad { rect: Rect::new(at.x, at.y, 2., height), radius: 0., color });
                height
            }
            Block::Code(code) => self.code(block, code, at, canvas),
            Block::Table(table) => self.table(table, at, context, canvas),
            Block::Image(image) => self.image(image, at, context, canvas),
            Block::Rule => {
                self.next_leaf();
                canvas.push(Item::Quad { rect: Rect::new(at.x, at.y, at.width, 1.), radius: 0., color: theme().rule });
                canvas.widen(at.x + at.width);
                1.
            }
            Block::Aligned(align, blocks) => {
                let align = match align {
                    TableAlignment::Center => Align::Center,
                    TableAlignment::Right => Align::End,
                    _ => Align::Start,
                };
                self.blocks(blocks, at, Context { align, ..context }, canvas)
            }
            Block::Row(blocks) => self.row(blocks, at, context, canvas),
            Block::Grid(grid) => self.grid(grid, at, context, canvas),
        }
    }

    fn text(&mut self, text: &RichText, base: Type, align: Align, at: Place, canvas: &mut Canvas) -> f32 {
        let text = Text::new(text, base, self.setting.is_prompt, self.window, self.fonts);
        let lines = text.lines(at.width);
        let leaf = Some(self.next_leaf());
        let is_full = align != Align::Start || text.wraps(&lines);
        canvas.widen(at.x + if is_full { at.width } else { text.widest(&lines) });
        text.place(&lines, (at.x, at.y), at.width, align, leaf, canvas);
        text.height(&lines)
    }

    fn list(&mut self, list: &List, at: Place, context: Context, canvas: &mut Canvas) -> f32 {
        // Bullets stay next to their text.
        let mut context = Context { align: Align::Start, ..context };
        if list.start.is_some() {
            context.numbers += 1;
        } else {
            context.bullets += 1;
        }
        let inside = Place { x: at.x + LIST_GUTTER, width: at.width - LIST_GUTTER, ..at };
        let mut height = 0.;
        for (index, item) in list.items.iter().enumerate() {
            if index > 0 {
                height += list.gap_between(&list.items[index - 1], item);
            }
            let mut place = Place { y: at.y + height, ..inside };
            self.marker(list, index, item, place, context, canvas);
            for (index, block) in item.blocks.iter().enumerate() {
                if index > 0 {
                    place.y += list.gap_in_item(&item.blocks[index - 1], block);
                }
                place.y += self.block(block, place, context, canvas);
            }
            height += (place.y - at.y - height).max(context.base.line_height);
        }
        height
    }

    /// The bullet, number or checkbox in front of an item.
    fn marker(&mut self, list: &List, index: usize, item: &ListItem, at: Place, context: Context, canvas: &mut Canvas) {
        let base = context.base;
        let baseline = at.y + base.extent(self.window, self.fonts).0;
        if let Some(checked) = item.checked {
            checkbox(checked, at.x - LIST_GUTTER, baseline - 11., canvas);
        } else if let Some(start) = list.start {
            let number = start.saturating_add(index as u64);
            let label = match context.numbers {
                _ if self.setting.is_prompt => number.to_string(),
                1 => number.to_string(),
                2 => letters(number),
                _ => roman(number),
            };
            let line = base.shape(&format!("{label}. "), self.window, self.fonts);
            let (width, ascent) = (f32::from(line.width()), f32::from(line.ascent));
            canvas.push(Item::Text { x: at.x - width, y: baseline - ascent, line: line.into() });
        } else {
            let rect = Rect::new(at.x - 15., baseline - 6., 4., 4.);
            canvas.push(match context.bullets {
                1 => Item::Quad { rect, radius: 2., color: base.color },
                2 => Item::Outline { rect, radius: 2., color: base.color },
                _ => Item::Quad { rect, radius: 0., color: base.color },
            });
        }
    }

    fn code(&mut self, block: &Arc<Block>, code: &CodeBlock, at: Place, canvas: &mut Canvas) -> f32 {
        const SIZE: f32 = 13.;
        const LINE: f32 = 17.875;
        const HEADER: f32 = 30.;
        const PADDING: (f32, f32) = (14.4, 12.8);
        const BORDER: f32 = 1.;
        let ink = match &*code.language {
            "" | "text" | "txt" | "plain" | "plaintext" => {
                Ink::Plain(if self.setting.is_prompt { theme().foreground } else { theme().plain_code })
            }
            _ => Ink::Language(block.clone()),
        };
        let inside = at.width - 2. * (PADDING.0 + BORDER);
        let lines = code_lines(&code.code, inside, SIZE, self.window, self.fonts);
        let lines = CodeLines::new(code.code.clone(), ink, SIZE, LINE, lines, inside);
        let body = lines.height() + 2. * PADDING.1;
        let rect = Rect::new(at.x, at.y, at.width, HEADER + body + 2. * BORDER);
        let radius = theme().corner(Part::CodeBlock, 8.);
        canvas.push(Item::Quad { rect, radius, color: theme().code });
        let (x, y) = (at.x + BORDER + PADDING.0, at.y + BORDER + HEADER + PADDING.1);
        canvas.push_code(self.next_leaf(), x, y, lines);
        let mut header = Canvas { width: at.width, height: HEADER, ..Canvas::default() };
        self.code_header(code, &mut header);
        let header = Header {
            x: at.x,
            y: at.y + BORDER,
            lowest: at.y + BORDER + body,
            canvas: header,
            shown: Cell::new(at.y + BORDER),
        };
        canvas.push(Item::Header(header));
        if theme().code_edge.a > 0. {
            canvas.push(Item::Outline { rect, radius, color: theme().code_edge });
        }
        canvas.widen(at.x + at.width);
        rect.height
    }

    fn code_header(&self, code: &CodeBlock, header: &mut Canvas) {
        const BUTTON: f32 = 24.;
        let look =
            Type { size: 11., line_height: 16., weight: FontWeight::NORMAL, color: fade(theme().code_text, 0.72) };
        // The line around the block is on top of this, so that it needs no space of its own.
        header.push(Item::Quad {
            rect: Rect::new(0., 0., header.width, header.height),
            radius: theme().corner(Part::CodeBlock, 8.),
            color: theme().code_header,
        });
        let middle = 6. + BUTTON / 2.;
        let icon = code.title.as_ref().map_or_else(|| language_icon(&code.language), |title| Some(file_icon(title)));
        let label = code.title.as_ref().or(icon.is_none().then_some(&code.language));
        let mut x = 13.;
        if let Some((symbol, color)) = icon {
            header.push(Item::Symbol { rect: Rect::new(x, middle - 7., 14., 14.), symbol, color });
            x += 14. + 6.;
        }
        let is_command = matches!(&*code.language, "sh" | "bash" | "zsh" | "fish" | "shell" | "powershell" | "pwsh")
            && !code.code.trim().is_empty()
            && !code.code.ends_with('\\')
            && !code.code.contains(char::is_control);
        let wrap = (Icon::TextWrap, theme().foreground);
        let mut right = header.width - 7.;
        let button = CopyButton::new(code.code.clone());
        header.push(Item::Copy { rect: Rect::new(right - BUTTON, 6., BUTTON, BUTTON), button, color: theme().muted });
        right -= BUTTON + 2.;
        let buttons = [is_command.then_some((Icon::Play, theme().muted)), Some(wrap)];
        for (icon, color) in buttons.into_iter().flatten() {
            let rect = Rect::new(right - BUTTON, 6., BUTTON, BUTTON);
            if icon == wrap.0 {
                header.push(Item::Quad { rect, radius: theme().corner(Part::Button, 6.), color: theme().accent });
            }
            header.push(Item::Symbol { rect: rect.center(12.), symbol: Symbol::Icon(icon), color });
            right -= BUTTON + 2.;
        }
        if let Some(label) = label {
            let shape = |label: &str| look.shape_code(label, self.window, self.fonts);
            let mut line = shape(label);
            // Every character is as wide as the next one.
            let (count, width) = (label.chars().count() as f32, f32::from(line.width()));
            let fits = ((right - 6. - x) * count / width).floor();
            if fits < count {
                line = shape(&label.chars().take((fits - 1.).max(0.) as usize).chain(['…']).collect::<String>());
            }
            let height = f32::from(line.ascent + line.descent);
            header.push(Item::Text { x, y: middle - height / 2., line: line.into() });
        }
    }

    fn table(&mut self, table: &Table, at: Place, context: Context, canvas: &mut Canvas) -> f32 {
        /// Longer cells wrap.
        const MAX_CELL: f32 = 384.;
        const LINE: f32 = 1.;
        const COPY: f32 = 24.;
        let columns = table.rows.iter().map(Vec::len).max().unwrap_or_default();
        if columns == 0 {
            return 0.;
        }
        let padding =
            |column: usize| (if column == 0 { 0. } else { 12. }, if column + 1 == columns { 5.6 } else { 12. });
        let cells: Vec<Vec<Text>> = table
            .rows
            .iter()
            .enumerate()
            .map(|(row, cells)| {
                let weight = if row == 0 { FontWeight::SEMIBOLD } else { context.base.weight };
                cells
                    .iter()
                    .map(|cell| {
                        Text::new(
                            cell,
                            Type { weight, ..context.base },
                            self.setting.is_prompt,
                            self.window,
                            self.fonts,
                        )
                    })
                    .collect()
            })
            .collect();
        let mut needs = vec![(0f32, 0f32); columns];
        for row in &cells {
            for (column, cell) in row.iter().enumerate() {
                let (before, after) = padding(column);
                let (word, line) = cell.widths();
                let need = &mut needs[column];
                need.0 = need.0.max((word + before + after).min(MAX_CELL));
                need.1 = need.1.max((line + before + after).min(MAX_CELL));
            }
        }
        let widths = column_widths(&needs, at.width);
        let width: f32 = widths.iter().sum();
        let mut picture = Canvas { width, ..Canvas::default() };
        let mut y = 0.;
        for (row, cells) in cells.iter().enumerate() {
            let is_header = row == 0;
            // Neighbouring rows share the line between them.
            let above = if is_header { 8.8 } else { 7.2 + LINE / 2. };
            let below = if is_header { 8.8 } else { 7.2 };
            let mut x = 0.;
            let mut height = context.base.line_height;
            for (column, cell) in cells.iter().enumerate() {
                let (before, after) = padding(column);
                let inner = widths[column] - before - after;
                let lines = cell.pretty_lines(inner, context.base.size);
                let align = match table.alignments.get(column) {
                    Some(TableAlignment::Center) => Align::Center,
                    Some(TableAlignment::Right) => Align::End,
                    _ => Align::Start,
                };
                let leaf = Some(self.next_leaf());
                cell.place(&lines, (x + before, y + above), inner, align, leaf, &mut picture);
                height = height.max(cell.height(&lines));
                x += widths[column];
            }
            y += above + height + below;
            picture.push(Item::Quad {
                rect: Rect::new(0., y, width, LINE),
                radius: 0.,
                color: fade(theme().border, 0.6),
            });
            y += LINE / 2.;
        }
        y += LINE / 2.;
        picture.height = y;
        if width > at.width + 0.5 {
            let rect = Rect::new(at.x, at.y, at.width, y);
            canvas.add_scroll(Scroll { rect, canvas: picture, offset: Rc::new(Cell::new(0.)) });
        } else {
            canvas.append(picture, at.x, at.y);
        }
        let button = Rect::new(at.x + at.width + 4. - COPY, at.y + y + 2., COPY, COPY);
        canvas.push(Item::Symbol { rect: button.center(12.), symbol: Symbol::Icon(Icon::Copy), color: theme().muted });
        canvas.widen(at.x + at.width);
        y + 2. + COPY
    }

    /// Places images next to each other, standing on the same line.
    fn row(&mut self, blocks: &[Arc<Block>], at: Place, context: Context, canvas: &mut Canvas) -> f32 {
        /// The space between two words.
        const GAP: f32 = 4.;
        let alone = Context { align: Align::Start, ..context };
        let mut pictures = blocks.iter().map(|block| {
            let mut picture = Canvas::default();
            picture.height = self.block(block, Place { x: 0., y: 0., width: at.width }, alone, &mut picture);
            picture
        });
        let mut next = pictures.next();
        let mut y = 0.;
        while let Some(first) = next.take() {
            let (mut width, mut height) = (first.width, first.height);
            let mut line = vec![(0., first)];
            for picture in pictures.by_ref() {
                if width + GAP + picture.width > at.width {
                    next = Some(picture);
                    break;
                }
                let x = width + GAP;
                width = x + picture.width;
                height = height.max(picture.height);
                line.push((x, picture));
            }
            let left = match context.align {
                Align::Start => 0.,
                Align::Center => (at.width - width) / 2.,
                Align::End => at.width - width,
            };
            for (x, picture) in line {
                let above = height - picture.height;
                canvas.append(picture, at.x + left + x, at.y + y + above);
            }
            canvas.widen(at.x + left + width);
            y += height;
        }
        y
    }

    /// Places the cells of a table in columns that share the room equally.
    fn grid(&mut self, grid: &Grid, at: Place, context: Context, canvas: &mut Canvas) -> f32 {
        const GAP: f32 = 12.;
        let mut y = 0.;
        for (index, row) in grid.rows.iter().enumerate() {
            let width = (at.width - GAP * (row.len().max(1) - 1) as f32) / row.len().max(1) as f32;
            let weight = if index == 0 { FontWeight::MEDIUM } else { context.base.weight };
            let context = Context { base: Type { weight, ..context.base }, align: Align::Start, ..context };
            let mut height = 0f32;
            for (column, cell) in row.iter().enumerate() {
                let x = at.x + column as f32 * (width + GAP);
                height = height.max(self.blocks(cell, Place { x, y: at.y + y, width }, context, canvas));
            }
            y += height + if index + 1 < grid.rows.len() { GAP } else { 0. };
        }
        canvas.widen(at.x + at.width);
        y
    }

    fn image(&mut self, image: &Image, at: Place, context: Context, canvas: &mut Canvas) -> f32 {
        self.next_leaf();
        let most = at.width.min(MAX_IMAGE);
        let room = (image.width.unwrap_or(MAX_IMAGE), image.height.unwrap_or(MAX_IMAGE));
        let loaded = (self.images)(&image.source, (room.0.min(MAX_IMAGE), room.1.min(MAX_IMAGE)));
        let size = match &loaded {
            Loaded::Ready(picture) => Some(picture.natural),
            _ => image.size.get().map(|size| (size.width, size.height)),
        };
        let (width, height) = image_size(size, (image.width, image.height), most);
        let free = at.width - width;
        let left = match context.align {
            Align::Start => 0.,
            Align::Center => free / 2.,
            Align::End => free,
        };
        let rect = Rect::new(at.x + left, at.y, width, height);
        // Images with a size of their own are logos and the like, which have no edge.
        let has_edge = image.width.is_none() && image.height.is_none();
        let radius = if has_edge { theme().round(8.) } else { 0. };
        match loaded {
            Loaded::Ready(picture) => {
                canvas.push(Item::Picture { rect, radius, picture, source: image.source.clone() });
            }
            Loaded::Pending => {
                canvas.is_waiting = true;
                canvas.push(Item::Quad { rect, radius, color: theme().frame });
            }
            Loaded::Missing => {
                canvas.push(Item::Quad { rect, radius, color: theme().frame });
                self.missing(&image.alt, rect, canvas);
            }
        }
        if has_edge {
            canvas.push(Item::Outline { rect, radius, color: fade(theme().border, 0.4) });
        }
        if let Some(link) = &image.link {
            let area = LinkArea { rect, link: canvas.links.len(), underline: rect.y + rect.height + 1., inside: None };
            canvas.links.push(link.opens().then(|| link.url.clone().into()));
            canvas.areas.push(area);
        }
        canvas.widen(rect.x + rect.width);
        // Images stand on the line that text would, with room for its descenders below.
        rect.height + context.base.extent(self.window, self.fonts).1
    }

    /// Says in the middle of an image's frame that it is not there.
    fn missing(&self, alt: &str, frame: Rect, canvas: &mut Canvas) {
        let look = Type { size: 12., line_height: 16., weight: FontWeight::NORMAL, color: theme().muted };
        const ICON: f32 = 14. + 6.;
        let text = Text::new(&RichText::plain(&missing_image(alt)), look, false, self.window, self.fonts);
        let lines = text.lines((frame.width - 16. - ICON).max(0.));
        let (width, height) = (text.widest(&lines) + ICON, text.height(&lines));
        let (x, y) = (frame.x + (frame.width - width) / 2., frame.y + (frame.height - height) / 2.);
        let symbol = Symbol::Icon(Icon::TriangleAlert);
        canvas.push(Item::Symbol {
            rect: Rect::new(x, y + (height - 14.) / 2., 14., 14.),
            symbol,
            color: theme().muted,
        });
        text.place(&lines, (x + ICON, y), width - ICON, Align::Start, None, canvas);
    }
}

/// How large an image shows, from the size that it has and the one that the text asks for.
fn image_size(natural: Option<(f32, f32)>, asked: (Option<f32>, Option<f32>), most: f32) -> (f32, f32) {
    let (width, height) = match (asked, natural) {
        ((Some(width), Some(height)), _) => (width, height),
        ((Some(width), None), Some(natural)) => (width, width * natural.1 / natural.0),
        ((None, Some(height)), Some(natural)) => (height * natural.0 / natural.1, height),
        ((None, None), Some(natural)) => natural,
        ((width, height), None) => {
            let width = width.or(height.map(|height| height * 16. / 9.)).unwrap_or(most);
            (width, width * 9. / 16.)
        }
    };
    let shown = width.min(most).min(MAX_IMAGE * width / height);
    (shown, shown * height / width)
}

/// What stands in the place of an image that is not there.
pub fn missing_image(alt: &str) -> String {
    if alt.is_empty() { "Image unavailable".to_owned() } else { format!("Image unavailable · {alt}") }
}

/// The parts of the code that each line on the screen shows.
pub fn code_lines(code: &str, width: f32, size: f32, window: &Window, fonts: &Fonts) -> Vec<Range<usize>> {
    let system = window.text_system();
    let font = system.resolve_font(&fonts.code());
    let advance = system.ch_advance(font, px(size)).map_or(size * 0.6, f32::from);
    let base = Type { size, line_height: size, weight: FontWeight::NORMAL, color: theme().foreground };
    wrap_code(code, width, advance, |line| base.shape_code(line, window, fonts))
}

fn heading(level: u8) -> Type {
    let size = match level {
        1 => 20.,
        2 => 18.,
        3 => 16.,
        _ => 14.,
    };
    let color = if level == 6 { theme().muted } else { theme().foreground };
    Type { size, line_height: size * 1.3, weight: FontWeight::SEMIBOLD, color }
}

fn checkbox(checked: bool, x: f32, y: f32, canvas: &mut Canvas) {
    let rect = Rect::new(x, y, 13., 13.);
    let (fill, line) =
        if checked { (theme().checked, theme().checked) } else { (theme().unchecked, theme().checkbox_line) };
    canvas.push(Item::Quad { rect, radius: 2.5, color: fill });
    canvas.push(Item::Outline { rect, radius: 2.5, color: line });
    if checked {
        canvas.push(Item::Symbol { rect: rect.center(11.), symbol: Symbol::Icon(Icon::Check), color: theme().check });
    }
}

/// How browsers divide a table's width among columns that need between `need.0` and `need.1`.
fn column_widths(needs: &[(f32, f32)], available: f32) -> Vec<f32> {
    let least: f32 = needs.iter().map(|need| need.0).sum();
    let most: f32 = needs.iter().map(|need| need.1).sum();
    if most <= available {
        let factor = available / most.max(1.);
        needs.iter().map(|need| need.1 * factor).collect()
    } else if least < available {
        let share = (available - least) / (most - least);
        needs.iter().map(|need| need.0 + (need.1 - need.0) * share).collect()
    } else {
        needs.iter().map(|need| need.0).collect()
    }
}

/// a, b, …, z, aa, ab, …
fn letters(number: u64) -> String {
    let mut letters = Vec::new();
    let mut rest = number;
    while rest > 0 {
        rest -= 1;
        letters.push(char::from(b'a' + (rest % 26) as u8));
        rest /= 26;
    }
    if letters.is_empty() { number.to_string() } else { letters.iter().rev().collect() }
}

/// i, ii, iii, iv, …
fn roman(number: u64) -> String {
    const VALUES: [(u64, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    if !(1..4000).contains(&number) {
        return number.to_string();
    }
    let mut rest = number;
    let mut text = String::new();
    for (value, letters) in VALUES {
        while rest >= value {
            text += letters;
            rest -= value;
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn list_numbers_count_in_letters() {
        let count = |format: fn(u64) -> String, numbers: &[u64]| {
            numbers.iter().map(|number| format(*number)).collect::<Vec<_>>()
        };
        assert_eq!(count(letters, &[1, 2, 26, 27, 52, 53, 703, 0]), ["a", "b", "z", "aa", "az", "ba", "aaa", "0"]);
        assert_eq!(count(roman, &[1, 4, 9, 14, 49, 1999, 0]), ["i", "iv", "ix", "xiv", "xlix", "mcmxcix", "0"]);
    }

    #[test]
    fn images_have_the_size_that_is_asked_for() {
        let logo = Some((1024., 1024.));
        assert_eq!(image_size(logo, (None, None), 700.), (480., 480.));
        assert_eq!(image_size(logo, (Some(128.), Some(128.)), 480.), (128., 128.));
        assert_eq!(image_size(Some((200., 100.)), (Some(80.), None), 480.), (80., 40.));
        assert_eq!(image_size(Some((200., 100.)), (None, Some(20.)), 480.), (40., 20.));
        // Never more than there is room for.
        assert_eq!(image_size(None, (Some(800.), Some(400.)), 300.), (300., 150.));
        assert_eq!(image_size(None, (None, None), 480.), (480., 270.));
    }

    #[test]
    fn columns_share_the_width() {
        // Wide enough: in proportion to what they would like.
        assert_eq!(column_widths(&[(10., 100.), (10., 300.)], 800.), [200., 600.]);
        // Too narrow: what is left goes to the columns that miss the most.
        assert_eq!(column_widths(&[(100., 100.), (100., 500.)], 400.), [100., 300.]);
        // Hopeless: every word still fits.
        assert_eq!(column_widths(&[(300., 400.), (300., 500.)], 400.), [300., 300.]);
    }
}
