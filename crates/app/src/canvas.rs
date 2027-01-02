//! A document with everything in it at its place, ready to be painted.
//!
//! Elements for all the lines, boxes and icons of a thread would have to be laid out again for
//! every frame. A canvas is laid out once and then only painted.

use std::{
    cell::Cell,
    ops::Range,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    App, AppContext, Bounds, ClipboardItem, ContentMask, CursorStyle, DispatchPhase, Element, ElementId,
    GlobalElementId, Hitbox, HitboxBehavior, Hsla, InspectorElementId, IsZero, LayoutId, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, ScrollEvent, ShapedLine, SharedString, Style, TextAlign, TextRun,
    TransformationMatrix, Window, fill, point, px, quad, size, transparent_black,
};
use r3code_core::{
    excerpt::{Spot, part_of},
    highlight::{Colored, PLAIN},
    markdown::Block,
};

use crate::{
    assets::{Icon, Symbol},
    images::Picture,
    links::{self, OnLink},
    selectable::Selectable,
    text,
    theme::{Fonts, theme},
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self { x, y, width, height }
    }

    fn moved(self, x: f32, y: f32) -> Self {
        Self { x: self.x + x, y: self.y + y, ..self }
    }

    pub fn contains(self, (x, y): (f32, f32)) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    /// How far away a position is, up or down at first, and then to the side.
    pub fn distance(self, (x, y): (f32, f32)) -> (f32, f32) {
        let outside = |at: f32, start: f32, length: f32| (start - at).max(at - start - length).max(0.);
        (outside(y, self.y, self.height), outside(x, self.x, self.width))
    }

    /// The smallest box with both in it.
    fn around(self, other: Self) -> Self {
        let (x, y) = (self.x.min(other.x), self.y.min(other.y));
        let right = (self.x + self.width).max(other.x + other.width);
        let bottom = (self.y + self.height).max(other.y + other.height);
        Self::new(x, y, right - x, bottom - y)
    }

    /// A square in the middle.
    pub fn center(self, side: f32) -> Self {
        Self::new(self.x + (self.width - side) / 2., self.y + (self.height - side) / 2., side, side)
    }

    pub fn at(self, origin: Point<Pixels>) -> Bounds<Pixels> {
        Bounds::new(origin + point(px(self.x), px(self.y)), size(px(self.width), px(self.height)))
    }
}

pub enum Item {
    /// `y` is the top of the line's tallest letters. A line is far larger than the other items.
    Text {
        x: f32,
        y: f32,
        line: Box<ShapedLine>,
    },
    Quad {
        rect: Rect,
        radius: f32,
        color: Hsla,
    },
    /// The outline of a box, one pixel wide.
    Outline {
        rect: Rect,
        radius: f32,
        color: Hsla,
    },
    Symbol {
        rect: Rect,
        symbol: Symbol,
        color: Hsla,
    },
    Picture {
        rect: Rect,
        radius: f32,
        picture: Picture,
        /// Where the document says that it is.
        source: Arc<str>,
    },
    Code {
        x: f32,
        y: f32,
        code: CodeLines,
    },
    /// A button of `BUTTON` pixels that puts text on the clipboard.
    Copy {
        rect: Rect,
        button: CopyButton,
        color: Hsla,
    },
    Header(Header),
    Scroll(Scroll),
}

impl Item {
    fn moved(mut self, dx: f32, dy: f32) -> Self {
        match &mut self {
            Self::Text { x, y, .. } | Self::Code { x, y, .. } => {
                *x += dx;
                *y += dy;
            }
            Self::Quad { rect, .. }
            | Self::Outline { rect, .. }
            | Self::Symbol { rect, .. }
            | Self::Picture { rect, .. }
            | Self::Copy { rect, .. } => {
                *rect = rect.moved(dx, dy);
            }
            Self::Header(header) => {
                header.x += dx;
                header.y += dy;
                header.lowest += dy;
            }
            Self::Scroll(scroll) => scroll.rect = scroll.rect.moved(dx, dy),
        }
        self
    }

    /// Where code is.
    fn code_rect(&self) -> Rect {
        match self {
            Self::Code { x, y, code } => Rect::new(*x, *y, code.width, code.height()),
            _ => Rect::default(),
        }
    }

    /// The top and bottom edges.
    fn extent(&self) -> (f32, f32) {
        match self {
            Self::Text { y, line, .. } => (*y, y + f32::from(line.ascent + line.descent)),
            Self::Quad { rect, .. }
            | Self::Outline { rect, .. }
            | Self::Symbol { rect, .. }
            | Self::Picture { rect, .. }
            | Self::Copy { rect, .. } => (rect.y, rect.y + rect.height),
            Self::Code { y, code, .. } => (*y, y + code.height()),
            Self::Header(header) => (header.y, header.lowest + header.canvas.height),
            Self::Scroll(scroll) => (scroll.rect.y, scroll.rect.y + scroll.rect.height),
        }
    }
}

/// Stays in view for as long as what is below it.
pub struct Header {
    pub x: f32,
    pub y: f32,
    /// How far down it may move.
    pub lowest: f32,
    pub canvas: Canvas,
    /// Where it was painted last, which is where its buttons are.
    pub shown: Cell<f32>,
}

/// What a copy button copies, and when it last did.
#[derive(Clone)]
pub struct CopyButton {
    pub text: Arc<str>,
    copied: Rc<Cell<Option<Instant>>>,
}

impl CopyButton {
    /// The button shows a check for this long after it copied.
    const COPIED: Duration = Duration::from_secs(2);

    pub fn new(text: Arc<str>) -> Self {
        Self { text, copied: Rc::default() }
    }

    fn has_copied(&self) -> bool {
        self.copied.get().is_some_and(|at| at.elapsed() < Self::COPIED)
    }
}

/// The same button, not one with the same text.
impl PartialEq for CopyButton {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.copied, &other.copied)
    }
}

/// Something wide that scrolls sideways.
pub struct Scroll {
    pub rect: Rect,
    pub canvas: Canvas,
    pub offset: Rc<Cell<f32>>,
}

/// A piece of a link on one line.
pub struct LinkArea {
    pub rect: Rect,
    /// Which of the canvas's links it belongs to.
    pub link: usize,
    /// The bottom edge of the letters, where the line under them goes.
    pub underline: f32,
    /// The item it scrolls with. Its place is that inside of the item.
    pub inside: Option<usize>,
}

/// A text that can be selected, by the leaf of the document that it is.
pub struct Passage {
    pub leaf: u32,
    pub text: Placed,
    /// The text goes on from here, but only "…" shows.
    pub cut: Option<usize>,
}

/// Where a passage's text is.
pub enum Placed {
    Lines(Vec<TextLine>),
    /// The item with the code.
    Code(usize),
}

/// A line of text, from its first to its last letter.
pub struct TextLine {
    pub rect: Rect,
    /// The part of the text on it.
    pub range: Range<usize>,
    /// Its items, and where in the text each of them starts.
    pub pieces: Vec<(usize, usize)>,
    /// What marks the line as selected is painted before this item.
    pub item: usize,
}

/// Something selected.
enum Mark {
    Line(Rect),
    Code(Range<usize>),
}

#[derive(Default)]
pub struct Canvas {
    pub width: f32,
    pub height: f32,
    pub items: Vec<Item>,
    pub areas: Vec<LinkArea>,
    /// The addresses that open in the browser.
    pub links: Vec<Option<SharedString>>,
    /// Whether an image is still to come, whose size will change the layout.
    pub is_waiting: bool,
    /// What can be selected, except for that inside of items that scroll.
    pub passages: Vec<Passage>,
    /// Where the button went down on something that opens with a click.
    pub pressed: Cell<Option<Point<Pixels>>>,
}

impl Canvas {
    pub fn push(&mut self, item: Item) {
        self.items.push(item);
    }

    /// Makes sure that the canvas reaches up to `right`.
    pub fn widen(&mut self, right: f32) {
        self.width = self.width.max(right);
    }

    /// Adds everything in another canvas, which has no parts that scroll.
    pub fn append(&mut self, other: Self, x: f32, y: f32) {
        let first_link = self.links.len();
        self.links.extend(other.links);
        self.areas.extend(other.areas.into_iter().map(|area| LinkArea {
            rect: area.rect.moved(x, y),
            link: first_link + area.link,
            underline: area.underline + y,
            ..area
        }));
        let first_item = self.items.len();
        self.passages.extend(other.passages.into_iter().map(|mut passage| {
            match &mut passage.text {
                Placed::Code(item) => *item += first_item,
                Placed::Lines(lines) => {
                    for line in lines {
                        line.rect = line.rect.moved(x, y);
                        line.item += first_item;
                        line.pieces.iter_mut().for_each(|(item, _)| *item += first_item);
                    }
                }
            }
            passage
        }));
        self.items.extend(other.items.into_iter().map(|item| item.moved(x, y)));
        self.is_waiting |= other.is_waiting;
    }

    pub fn add_scroll(&mut self, mut scroll: Scroll) {
        let first_link = self.links.len();
        self.links.append(&mut scroll.canvas.links);
        let inside = Some(self.items.len());
        let areas = scroll.canvas.areas.drain(..);
        self.areas.extend(areas.map(|area| LinkArea { link: first_link + area.link, inside, ..area }));
        self.items.push(Item::Scroll(scroll));
    }

    /// Adds code that can be selected.
    pub fn push_code(&mut self, leaf: u32, x: f32, y: f32, code: CodeLines) {
        self.passages.push(Passage { leaf, text: Placed::Code(self.items.len()), cut: None });
        self.push(Item::Code { x, y, code });
    }

    /// Where a place in a line is.
    fn left_of(&self, line: &TextLine, place: usize) -> f32 {
        let piece = line.pieces.iter().rfind(|(_, start)| *start <= place).filter(|_| place > line.range.start);
        let left = piece.and_then(|(item, start)| match &self.items[*item] {
            Item::Text { x, line, .. } => Some(x + f32::from(line.x_for_index(place - start))),
            _ => None,
        });
        // Spaces at the end of a line stick out.
        left.unwrap_or(line.rect.x).min(line.rect.x + line.rect.width)
    }

    /// The place in a line that is closest to a distance from the left, or the one before it.
    fn place_in(&self, line: &TextLine, left: f32, is_before: bool) -> usize {
        let mut found = line.range.start;
        for (item, start) in &line.pieces {
            let Item::Text { x, line: shaped, .. } = &self.items[*item] else { continue };
            if left < *x && *start > line.range.start {
                break;
            }
            found = start + text::place_at(shaped, 0..shaped.len(), left - x, is_before);
        }
        // What comes after the last space is already on the next line.
        found.clamp(line.range.start, line.range.end)
    }

    /// The place in the text that is closest to a position, and how far away it is. With
    /// `is_before`, the letter at the position is behind the place.
    pub fn spot_at(
        &self,
        (x, y): (f32, f32),
        is_before: bool,
        window: &Window,
        fonts: &Fonts,
    ) -> Option<((f32, f32), Spot)> {
        let mut best: Option<((f32, f32), Spot)> = None;
        let mut offer = |distance: (f32, f32), spot: &dyn Fn() -> Spot| {
            if best.is_none_or(|(least, _)| distance < least) {
                best = Some((distance, spot()));
            }
        };
        for passage in &self.passages {
            let spot = |place: usize| {
                let is_cut = passage.cut.is_some_and(|cut| place > cut);
                Spot::new(passage.leaf, if is_cut { usize::MAX } else { place })
            };
            match &passage.text {
                Placed::Lines(lines) => {
                    for line in lines {
                        offer(line.rect.distance((x, y)), &|| spot(self.place_in(line, x, is_before)));
                    }
                }
                Placed::Code(item) => {
                    if let Item::Code { x: left, y: top, code } = &self.items[*item] {
                        let place = || spot(code.place_at((x - left, y - top), is_before, window, fonts));
                        offer(self.items[*item].code_rect().distance((x, y)), &place);
                    }
                }
            }
        }
        for item in &self.items {
            let Item::Scroll(Scroll { rect, canvas, offset }) = item else { continue };
            let inside = (x.clamp(rect.x, rect.x + rect.width) - rect.x + offset.get(), y - rect.y);
            if let Some((distance, spot)) = canvas.spot_at(inside, is_before, window, fonts) {
                let beside = rect.distance((x, y)).1;
                offer((distance.0, distance.1 + beside), &|| spot);
            }
        }
        best
    }

    /// Where the texts are.
    pub fn text_rects(&self) -> impl Iterator<Item = Rect> {
        let own = self.passages.iter().map(|passage| match &passage.text {
            Placed::Lines(lines) => {
                let mut rect = lines.first().map_or(Rect::default(), |line| line.rect);
                lines.iter().for_each(|line| rect = rect.around(line.rect));
                rect
            }
            Placed::Code(item) => self.items[*item].code_rect(),
        });
        own.chain(self.items.iter().filter_map(|item| match item {
            Item::Scroll(scroll) => Some(scroll.rect),
            _ => None,
        }))
    }

    /// What shows that a part of the text is selected, by the items it is painted before.
    fn marks(&self, selected: &Range<Spot>) -> Vec<(usize, Mark)> {
        let mut marks = Vec::new();
        for Passage { leaf, text, .. } in &self.passages {
            let len = match text {
                Placed::Lines(lines) => lines.last().map_or(0, |line| line.range.end),
                Placed::Code(item) => match &self.items[*item] {
                    Item::Code { code, .. } => code.code.len(),
                    _ => 0,
                },
            };
            let goes_on = selected.end > Spot::new(*leaf, len);
            let Some(part) = part_of(*leaf, len, selected) else { continue };
            match text {
                // The end of the last line is one more place to select.
                Placed::Code(item) => marks.push((*item, Mark::Code(part.start..part.end + usize::from(goes_on)))),
                Placed::Lines(lines) => {
                    for (index, line) in lines.iter().enumerate() {
                        let next = lines.get(index + 1);
                        let (from, to) = (part.start.max(line.range.start), part.end.min(line.range.end));
                        if from > to || part.end <= line.range.start && index > 0 {
                            continue;
                        }
                        let ends = match next {
                            Some(next) => next.range.start > line.range.end && part.end > line.range.end,
                            None => goes_on && part.end == len,
                        };
                        let left = self.left_of(line, from);
                        let right =
                            if to == line.range.end { line.rect.x + line.rect.width } else { self.left_of(line, to) };
                        let width = right - left + if ends { text::LINE_END } else { 0. };
                        if width > 0. {
                            marks.push((line.item, Mark::Line(Rect { x: left, width, ..line.rect })));
                        }
                    }
                }
            }
        }
        marks
    }

    /// Paints what is inside of the window's content mask. Links that the pointer is on are
    /// underlined.
    pub fn paint(
        &self,
        origin: Point<Pixels>,
        hovered: Option<&Target>,
        selected: Option<&Range<Spot>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let mask = window.content_mask().bounds;
        let (top, bottom) = (f32::from(mask.top() - origin.y), f32::from(mask.bottom() - origin.y));
        let mut marks = selected.map(|selected| self.marks(selected)).unwrap_or_default().into_iter().peekable();
        for (index, item) in self.items.iter().enumerate() {
            let mut marked = None;
            while let Some((_, mark)) = marks.next_if(|(before, _)| *before <= index) {
                match mark {
                    Mark::Line(rect) => paint_selection(rect.at(origin), window),
                    Mark::Code(range) => marked = Some(range),
                }
            }
            let extent = item.extent();
            if extent.1 < top || extent.0 > bottom {
                continue;
            }
            match item {
                Item::Text { x, y, line } => paint_line(line, origin + point(px(*x), px(*y)), window, cx),
                Item::Quad { rect, radius, color } => {
                    window.paint_quad(fill(rect.at(origin), *color).corner_radii(px(*radius)))
                }
                Item::Outline { rect, radius, color } => window.paint_quad(quad(
                    rect.at(origin),
                    px(*radius),
                    transparent_black(),
                    px(1.),
                    *color,
                    gpui::BorderStyle::Solid,
                )),
                Item::Symbol { rect, symbol, color } => paint_symbol(*symbol, rect.at(origin), *color, window, cx),
                Item::Picture { rect, radius, picture, .. } => {
                    let bounds = rect.at(origin);
                    _ = window.paint_image(bounds, bounds, px(*radius).into(), picture.image.clone(), 0, false);
                }
                Item::Code { x, y, code } => {
                    code.paint(origin + point(px(*x), px(*y)), top - y..bottom - y, marked, window, cx)
                }
                Item::Copy { rect, button, color } => {
                    if hovered.is_some_and(|hovered| *hovered == Target::Copy(button.clone())) {
                        let radius = theme().corner(r3code_core::theme::css::Part::Button, 6.);
                        window.paint_quad(fill(rect.at(origin), theme().accent).corner_radii(px(radius)));
                    }
                    let icon = if button.has_copied() { Icon::Check } else { Icon::Copy };
                    paint_symbol(Symbol::Icon(icon), rect.center(12.).at(origin), *color, window, cx);
                }
                Item::Header(header) => {
                    /// Rows fade out this far below the edge.
                    const FADE: f32 = 24.;
                    let y = (top + FADE).clamp(header.y, header.lowest.max(header.y));
                    header.shown.set(y);
                    let hovered = hovered.filter(|hovered| matches!(hovered, Target::Copy(_)));
                    header.canvas.paint(origin + point(px(header.x), px(y)), hovered, None, window, cx);
                }
                Item::Scroll(scroll) => {
                    let bounds = scroll.rect.at(origin);
                    window.with_content_mask(Some(ContentMask { bounds }), |window| {
                        let origin = bounds.origin - point(px(scroll.offset.get()), px(0.));
                        scroll.canvas.paint(origin, None, selected, window, cx);
                    });
                }
            }
        }
        for (_, mark) in marks {
            if let Mark::Line(rect) = mark {
                paint_selection(rect.at(origin), window);
            }
        }
        if let Some(&Target::Link(hovered)) = hovered {
            for area in self.areas.iter().filter(|area| area.link == hovered) {
                let start = point(px(area.rect.x), px(area.underline));
                match self.scroll_around(area) {
                    None => paint_dots(origin + start, area.rect.width, window),
                    Some(scroll) => {
                        let bounds = scroll.rect.at(origin);
                        window.with_content_mask(Some(ContentMask { bounds }), |window| {
                            paint_dots(
                                bounds.origin + start - point(px(scroll.offset.get()), px(0.)),
                                area.rect.width,
                                window,
                            );
                        });
                    }
                }
            }
        }
    }

    fn scroll_around(&self, area: &LinkArea) -> Option<&Scroll> {
        match &self.items[area.inside?] {
            Item::Scroll(scroll) => Some(scroll),
            _ => None,
        }
    }

    fn link_at(&self, position: Point<Pixels>) -> Option<usize> {
        let position = (f32::from(position.x), f32::from(position.y));
        let area = self.areas.iter().find(|area| match self.scroll_around(area) {
            None => area.rect.contains(position),
            Some(Scroll { rect, offset, .. }) => {
                rect.contains(position) && area.rect.contains((position.0 - rect.x + offset.get(), position.1 - rect.y))
            }
        })?;
        self.links[area.link].is_some().then_some(area.link)
    }

    /// The address that a click there opens.
    pub fn url_at(&self, position: Point<Pixels>) -> Option<&SharedString> {
        self.links[self.link_at(position)?].as_ref()
    }

    /// Copy buttons are on top of everything else.
    fn copy_at(&self, (x, y): (f32, f32)) -> Option<&CopyButton> {
        self.items.iter().rev().find_map(|item| match item {
            Item::Copy { rect, button, .. } if rect.contains((x, y)) => Some(button),
            Item::Header(header) => header.canvas.copy_at((x - header.x, y - header.shown.get())),
            _ => None,
        })
    }

    fn has_copy(&self) -> bool {
        self.items.iter().any(|item| match item {
            Item::Copy { .. } => true,
            Item::Header(header) => header.canvas.has_copy(),
            _ => false,
        })
    }

    fn picture_at(&self, position: Point<Pixels>) -> Option<&Arc<str>> {
        let position = (f32::from(position.x), f32::from(position.y));
        self.items.iter().find_map(|item| match item {
            Item::Picture { rect, source, .. } if rect.contains(position) => Some(source),
            _ => None,
        })
    }
}

/// What a click would open or do.
#[derive(Clone, PartialEq)]
pub enum Target {
    Link(usize),
    Picture(Arc<str>),
    Copy(CopyButton),
}

/// `origin` is the top left corner of the letters' box.
pub fn paint_line(line: &ShapedLine, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    // The only failures are glyphs that can't be drawn, and there is nothing to do about those.
    _ = line.paint(origin, line.ascent + line.descent, TextAlign::Left, None, window, cx);
}

pub fn paint_symbol(symbol: Symbol, bounds: Bounds<Pixels>, color: Hsla, window: &mut Window, cx: &App) {
    _ = window.paint_svg(bounds, symbol.path().into(), None, TransformationMatrix::unit(), color, cx);
}

/// The color behind text that is selected.
pub fn paint_selection(bounds: Bounds<Pixels>, window: &mut Window) {
    window.paint_quad(fill(bounds, theme().selection));
}

/// The dotted line beneath a link.
fn paint_dots(origin: Point<Pixels>, width: f32, window: &mut Window) {
    const PITCH: f32 = 4.;
    const DOT: f32 = 1.5;
    let count = (width / PITCH).round().max(1.) as usize;
    for index in 0..count {
        let dot = origin + point(px(index as f32 * PITCH + (PITCH - DOT) / 2.), px(-DOT));
        window.paint_quad(fill(Bounds::new(dot, size(px(DOT), px(DOT))), theme().link).corner_radii(px(DOT / 2.)));
    }
}

/// Lines in the font for code. Only the visible ones are shaped.
pub struct CodeLines {
    pub code: Arc<str>,
    pub ink: Ink,
    pub size: f32,
    pub line_height: f32,
    /// The part of the code in each line on the screen.
    pub lines: Vec<Range<usize>>,
    pub is_coloring: Cell<bool>,
    /// The room that the lines have.
    pub width: f32,
}

/// The colors of code.
pub enum Ink {
    Plain(Hsla),
    /// Pieces that end at these bytes.
    Pieces(Vec<(usize, Hsla)>),
    /// Those of its language. They may come later than the layout. Always a code block.
    Language(Arc<Block>),
}

impl CodeLines {
    pub fn new(code: Arc<str>, ink: Ink, size: f32, line_height: f32, lines: Vec<Range<usize>>, width: f32) -> Self {
        Self { code, ink, size, line_height, lines, is_coloring: Cell::new(false), width }
    }

    /// The place in the code that is closest to a position, or the one before it.
    fn place_at(&self, (x, y): (f32, f32), is_before: bool, window: &Window, fonts: &Fonts) -> usize {
        let index = ((y / self.line_height).max(0.) as usize).min(self.lines.len().saturating_sub(1));
        let Some(line) = self.lines.get(index) else { return 0 };
        let look = text::Type { size: self.size, ..text::Type::body() };
        let shaped = look.shape_code(&self.code[line.clone()], window, fonts);
        line.start + text::place_at(&shaped, 0..shaped.len(), x, is_before)
    }

    pub fn height(&self) -> f32 {
        self.lines.len() as f32 * self.line_height
    }

    fn paint(
        &self,
        origin: Point<Pixels>,
        visible: Range<f32>,
        selected: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut App,
    ) {
        // The part of a line that is selected, and whether that goes on behind its end.
        let selected_in = |index: usize| {
            let (selected, line) = (selected.as_ref()?, &self.lines[index]);
            let (from, to) = (selected.start.max(line.start), selected.end.min(line.end));
            let is_broken = self.lines.get(index + 1).is_some_and(|next| next.start == line.end);
            let ends = !is_broken && selected.start <= line.end && selected.end > line.end;
            (from < to || ends).then_some((from - line.start..to.max(from) - line.start, ends))
        };
        let mark = |index: usize, left: Pixels, right: Pixels, ends: bool, window: &mut Window| {
            let corner = origin + point(left, px(index as f32 * self.line_height));
            let width = right - left + px(if ends { text::LINE_END } else { 0. });
            paint_selection(Bounds::new(corner, size(width, px(self.line_height))), window);
        };
        let colored = match &self.ink {
            Ink::Language(block) => self.colored(block, window, cx),
            _ => None,
        };
        let font = Fonts::get(cx).code();
        let (above, _) = text::extent(&font, self.size, self.line_height, window);
        let first = (visible.start / self.line_height).floor().max(0.) as usize;
        let last = ((visible.end / self.line_height).ceil().max(0.) as usize).min(self.lines.len());
        let mut runs = Vec::new();
        for (index, line) in self.lines.iter().enumerate().take(last).skip(first) {
            if line.is_empty() {
                if let Some((_, ends)) = selected_in(index) {
                    mark(index, px(0.), px(0.), ends, window);
                }
                continue;
            }
            runs.clear();
            let mut at = line.start;
            // Returns whether there is more to the line.
            let mut add = |end: usize, color: Hsla| {
                let end = end.min(line.end);
                runs.push(TextRun {
                    len: end - at,
                    font: font.clone(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                });
                at = end;
                at < line.end
            };
            let is_covered = match (&self.ink, colored) {
                (Ink::Plain(color), _) => !add(line.end, *color),
                (Ink::Pieces(pieces), _) => {
                    let first = pieces.partition_point(|(end, _)| *end <= line.start);
                    pieces[first..].iter().any(|(end, color)| !add(*end, *color))
                }
                (Ink::Language(_), Some(colored)) => {
                    let first = colored.tokens.partition_point(|token| token.end <= line.start);
                    colored.tokens[first..].iter().any(|token| !add(token.end, theme().syntax(token.kind)))
                }
                (Ink::Language(_), None) => false,
            };
            if !is_covered {
                add(line.end, theme().syntax(PLAIN));
            }
            let text = SharedString::new(&self.code[line.clone()]);
            let shaped = window.text_system().shape_line(text, px(self.size), &runs, None);
            if let Some((part, ends)) = selected_in(index) {
                mark(index, shaped.x_for_index(part.start), shaped.x_for_index(part.end), ends, window);
            }
            let baseline = index as f32 * self.line_height + above;
            paint_line(&shaped, origin + point(px(0.), px(baseline) - shaped.ascent), window, cx);
        }
    }

    fn colored<'a>(&self, block: &'a Arc<Block>, window: &Window, cx: &mut App) -> Option<&'a Arc<Colored>> {
        let Block::Code(code) = &**block else { return None };
        // The rest of a block that already shows its colors is quick to do.
        if code.highlight.get().is_none() && code.highlight.is_continued() {
            code.highlight.compute(&code.language, &code.code);
        }
        let colored = code.highlight.get();
        if colored.is_none() {
            self.color(block, window, cx);
        }
        colored
    }

    /// Works out the colors in the background and paints again once they are there.
    fn color(&self, block: &Arc<Block>, window: &Window, cx: &mut App) {
        if self.is_coloring.replace(true) {
            return;
        }
        let block = block.clone();
        let view = window.current_view();
        let done = cx.background_spawn(async move {
            if let Block::Code(code) = &*block {
                code.highlight.compute(&code.language, &code.code);
            }
        });
        cx.spawn(async move |cx| {
            done.await;
            cx.update(|cx| cx.notify(view));
        })
        .detach();
    }
}

/// Shows a canvas, and makes its links and scrolling parts work.
pub struct CanvasElement {
    canvas: Rc<Canvas>,
    on_link: OnLink,
    on_picture: Option<OnPicture>,
    selectable: Option<Selectable>,
}

/// How far the pointer may move during a click.
const CLICK: f64 = 4.;

/// Gets the source of the picture that was clicked.
type OnPicture = Rc<dyn Fn(&str, &mut Window, &mut App)>;

impl CanvasElement {
    pub fn new(canvas: Rc<Canvas>) -> Self {
        Self { canvas, on_link: Rc::new(links::open), on_picture: None, selectable: None }
    }

    /// Lets the user select the text.
    pub fn selectable(self, selectable: Selectable) -> Self {
        Self { selectable: Some(selectable), ..self }
    }

    /// Does something else with links than usual.
    pub fn on_link(self, on_link: OnLink) -> Self {
        Self { on_link, ..self }
    }

    /// Pictures can be clicked with this.
    pub fn on_picture(self, open: impl Fn(&str, &mut Window, &mut App) + 'static) -> Self {
        Self { on_picture: Some(Rc::new(open)), ..self }
    }
}

impl Element for CanvasElement {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let size = size(px(self.canvas.width).into(), px(self.canvas.height).into());
        let style = Style { size, flex_shrink: 0., ..Style::default() };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        _: &mut App,
    ) -> Option<Hitbox> {
        if let Some(selectable) = &mut self.selectable {
            selectable.prepaint(self.canvas.text_rects().map(|rect| rect.at(bounds.origin)), window);
        }
        let is_live = self.canvas.areas.iter().any(|area| self.canvas.links[area.link].is_some())
            || self.canvas.items.iter().any(|item| match item {
                Item::Scroll(_) => true,
                Item::Picture { .. } => self.on_picture.is_some(),
                _ => false,
            })
            || self.canvas.has_copy();
        is_live.then(|| window.insert_hitbox(bounds, HitboxBehavior::Normal))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        hitbox: &mut Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let selected = self.selectable.as_ref().and_then(|selectable| selectable.selected.as_ref());
        if let Some(selectable) = &self.selectable {
            selectable.paint_canvas(&self.canvas, bounds, window);
        }
        let Some(hitbox) = hitbox else {
            self.canvas.paint(bounds.origin, None, selected, window, cx);
            return;
        };
        let origin = bounds.origin;
        let opens_pictures = self.on_picture.is_some();
        let target_at = move |canvas: &Canvas, position: Point<Pixels>| {
            let picture = || canvas.picture_at(position - origin).filter(|_| opens_pictures).cloned();
            let inside = position - origin;
            let copy = canvas.copy_at((f32::from(inside.x), f32::from(inside.y))).cloned().map(Target::Copy);
            copy.or_else(|| canvas.link_at(inside).map(Target::Link)).or_else(|| picture().map(Target::Picture))
        };
        let target_below = move |canvas: &Canvas, hitbox: &Hitbox, window: &Window| {
            hitbox.is_hovered(window).then(|| target_at(canvas, window.mouse_position())).flatten()
        };
        let hovered = target_below(&self.canvas, hitbox, window);
        self.canvas.paint(origin, hovered.as_ref(), selected, window, cx);
        if hovered.is_some() {
            window.set_cursor_style(CursorStyle::PointingHand, hitbox);
        }
        let view = window.current_view();
        window.on_mouse_event({
            let (canvas, hitbox, hovered) = (self.canvas.clone(), hitbox.clone(), hovered.clone());
            move |_: &MouseMoveEvent, phase, window, cx| {
                if phase == DispatchPhase::Bubble && target_below(&canvas, &hitbox, window) != hovered {
                    cx.notify(view);
                }
            }
        });
        if hovered.is_some() {
            let (canvas, hovered) = (self.canvas.clone(), hovered.clone());
            window.on_mouse_event(move |event: &MouseDownEvent, phase, _, cx| {
                let is_button = matches!(hovered, Some(Target::Copy(_)));
                // More clicks select what a link says.
                if phase == DispatchPhase::Bubble
                    && event.button == MouseButton::Left
                    && (event.click_count == 1 || is_button)
                    && target_at(&canvas, event.position) == hovered
                {
                    canvas.pressed.set(Some(event.position));
                    if is_button {
                        // What is selected stays selected.
                        cx.stop_propagation();
                    }
                }
            });
        }
        // Only a click opens something. When the pointer moves away meanwhile, it selects text.
        let (canvas, on_link, on_picture) = (self.canvas.clone(), self.on_link.clone(), self.on_picture.clone());
        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble || event.button != MouseButton::Left {
                return;
            }
            let Some(pressed) = canvas.pressed.take() else { return };
            let target = target_at(&canvas, pressed);
            let has_moved = (event.position - pressed).magnitude() > CLICK;
            if has_moved || target_at(&canvas, event.position) != target {
                return;
            }
            match (target, &on_picture) {
                (Some(Target::Link(link)), _) => {
                    canvas.links[link].iter().for_each(|url| on_link(url, window, cx));
                }
                (Some(Target::Picture(source)), Some(open)) => open(&source, window, cx),
                (Some(Target::Copy(button)), _) => {
                    cx.write_to_clipboard(ClipboardItem::new_string(button.text.to_string()));
                    button.copied.set(Some(Instant::now()));
                    cx.notify(view);
                    cx.spawn(async move |cx| {
                        cx.background_executor().timer(CopyButton::COPIED).await;
                        cx.update(|cx| cx.notify(view));
                    })
                    .detach();
                }
                _ => {}
            }
        });
        for (index, item) in self.canvas.items.iter().enumerate() {
            let Item::Scroll(scroll) = item else { continue };
            debug_assert!(scroll.canvas.width > scroll.rect.width, "item {index} fits");
            let (offset, hitbox, area) = (scroll.offset.clone(), hitbox.clone(), scroll.rect.at(origin));
            let furthest = scroll.canvas.width - scroll.rect.width;
            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                // The list around it would otherwise be asked first.
                if phase != DispatchPhase::Capture
                    || !area.contains(&event.position)
                    || !hitbox.should_handle_scroll(window)
                {
                    return;
                }
                let delta = event.delta.pixel_delta(px(20.));
                let sideways = if event.modifiers.shift && delta.x.is_zero() { delta.y } else { delta.x };
                let moved = (offset.get() - f32::from(sideways)).clamp(0., furthest);
                if moved != offset.get() {
                    offset.set(moved);
                    cx.notify(view);
                    cx.stop_propagation();
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_buttons_move_with_their_header() {
        let button = CopyButton::new("clamp(12, 0, 10);".into());
        let color = Hsla::default();
        let mut inside = Canvas::default();
        inside.push(Item::Copy { rect: Rect::new(100., 6., 24., 24.), button: button.clone(), color });
        let mut canvas = Canvas::default();
        let header = Header { x: 10., y: 0., lowest: 200., canvas: inside, shown: Cell::new(0.) };
        canvas.push(Item::Header(header));
        assert!(canvas.has_copy());
        assert!(canvas.copy_at((120., 10.)) == Some(&button));
        assert!(canvas.copy_at((105., 10.)).is_none());
        // The header stays in view while the code below it scrolls by.
        let Item::Header(header) = &canvas.items[0] else { unreachable!() };
        header.shown.set(150.);
        assert!(canvas.copy_at((120., 10.)).is_none());
        assert!(canvas.copy_at((120., 160.)) == Some(&button));
        assert!(button != CopyButton::new(button.text.clone()));
    }
}
