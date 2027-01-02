//! Sets styled text in lines, with line breaks where Chrome puts them.

use std::ops::Range;

use gpui::{
    App, Bounds, Font, FontStyle, FontWeight, Hsla, IntoElement, LineLayout, Pixels, ShapedLine, SharedString,
    StrikethroughStyle, Styled, TextRun, Window, canvas, point, px,
};
use r3code_core::markdown::{InlineIcon, RichText, Span, SpanKind};

use crate::{
    assets::{Icon, Mark, Symbol},
    canvas::{Canvas, Item, LinkArea, Passage, Placed, Rect, TextLine},
    files::link_look,
    theme::{Fonts, fade, theme},
};

/// How text looks where it has no style of its own.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Type {
    pub size: f32,
    pub line_height: f32,
    pub weight: FontWeight,
    pub color: Hsla,
}

/// How far apart the lines of replies and prompts are.
pub const BODY_LINE: f32 = 22.75;
/// What a selected line end takes up.
pub const LINE_END: f32 = 4.;

impl Type {
    /// What replies and prompts are set in.
    pub fn body() -> Self {
        let color = fade(theme().foreground, 0.9);
        Self { size: 14., line_height: BODY_LINE, weight: FontWeight::NORMAL, color }
    }

    /// Shapes a short text without styles.
    pub fn shape(&self, text: &str, window: &Window, fonts: &Fonts) -> ShapedLine {
        let run = run(text.len(), fonts.text(self.weight), self.color);
        window.text_system().shape_line(SharedString::new(text), px(self.size), &[run], None)
    }

    /// The same in the font for code.
    pub fn shape_code(&self, text: &str, window: &Window, fonts: &Fonts) -> ShapedLine {
        let run = run(text.len(), fonts.code(), self.color);
        window.text_system().shape_line(SharedString::new(text), px(self.size), &[run], None)
    }

    /// The space that a line takes up above and below its letters' baseline.
    pub fn extent(&self, window: &Window, fonts: &Fonts) -> (f32, f32) {
        extent(&fonts.text(self.weight), self.size, self.line_height, window)
    }

    /// Where the letters begin below the top of a line, and how tall they are at most.
    pub fn letters(&self, window: &Window, fonts: &Fonts) -> (f32, f32) {
        let (ascent, descent) = letters(&fonts.text(self.weight), self.size, window);
        (self.extent(window, fonts).0 - ascent, ascent + descent)
    }
}

/// One line whose letters stand a little further apart than the font sets them, or closer
/// together.
pub struct Spaced {
    line: ShapedLine,
    look: Type,
    spacing: f32,
    /// From the top to the baseline.
    above: f32,
}

impl Spaced {
    pub fn new(text: &str, look: Type, spacing: f32, window: &Window, fonts: &Fonts) -> Self {
        Self { line: look.shape(text, window, fonts), look, spacing, above: look.extent(window, fonts).0 }
    }

    pub fn width(&self) -> f32 {
        let letters: usize = self.line.runs.iter().map(|run| run.glyphs.len()).sum();
        f32::from(self.line.width) + letters as f32 * self.spacing
    }

    pub fn show(self) -> impl IntoElement {
        let size = (self.width(), self.look.line_height);
        let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            let Self { line, look, spacing, above } = &self;
            let start = bounds.origin + point(px(0.), px(*above));
            let letters = line.runs.iter().flat_map(|run| run.glyphs.iter().map(|glyph| (run.font_id, glyph)));
            for (index, (font, glyph)) in letters.enumerate() {
                let origin = start + glyph.position + point(px(index as f32 * spacing), px(0.));
                _ = window.paint_glyph(origin, font, glyph.id, line.font_size, look.color);
            }
        };
        canvas(|_, _, _| (), paint).flex_none().w(px(size.0)).h(px(size.1))
    }
}

/// The place in a part of a line that is closest to a distance from the part's left edge. With
/// `is_before`, the letter at this distance is behind the place.
pub fn place_at(line: &LineLayout, part: Range<usize>, left: f32, is_before: bool) -> usize {
    let left = left + if part.start == 0 { 0. } else { f32::from(line.x_for_index(part.start)) };
    let mut glyphs = line.runs.iter().flat_map(|run| run.glyphs.iter()).peekable();
    while let Some(glyph) = glyphs.next() {
        // Some letters consist of several glyphs.
        while glyphs.next_if(|next| next.index == glyph.index).is_some() {}
        if glyph.index < part.start {
            continue;
        }
        if glyph.index >= part.end {
            break;
        }
        let start = f32::from(glyph.position.x);
        let end = f32::from(glyphs.peek().map_or(line.width, |next| next.position.x));
        if left < if is_before { end } else { (start + end) / 2. } {
            return glyph.index;
        }
    }
    part.end
}

/// How far letters reach up and down from the baseline. Browsers round both to whole pixels.
fn letters(font: &Font, size: f32, window: &Window) -> (f32, f32) {
    let system = window.text_system();
    let font = system.resolve_font(font);
    // Fonts give the descent as a negative number, unlike shaped lines.
    (f32::from(system.ascent(font, px(size))).round(), f32::from(system.descent(font, px(size))).abs().round())
}

/// The space that a line in a font takes up above and below the baseline. Browsers round it too.
pub fn extent(font: &Font, size: f32, line_height: f32, window: &Window) -> (f32, f32) {
    let (ascent, descent) = letters(font, size, window);
    let above = ((line_height - ascent - descent) / 2.).floor() + ascent;
    (above, line_height - above)
}

/// Text that is shaped, but not yet broken into lines.
pub struct Text {
    /// In bytes.
    len: usize,
    segments: Vec<Segment>,
    clusters: Vec<Cluster>,
    /// The addresses of links that lead to the web or to a file.
    links: Vec<Option<SharedString>>,
    /// The space above and below the baseline in lines without code.
    extent: (f32, f32),
    /// The same in lines with code, which stand further apart.
    code_extent: (f32, f32),
    /// Behind code.
    code_back: Hsla,
}

/// Text in one size, without line ends.
struct Segment {
    clusters: Range<usize>,
    /// Where it starts in the text.
    start: usize,
    line: ShapedLine,
    /// Space in front.
    lead: f32,
    look: Look,
    link: Option<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Look {
    Plain,
    /// In a box, which every line has its own of.
    Code,
    /// Behind an icon, which stands `gap` em after the text before it.
    Icon {
        symbol: Symbol,
        color: Hsla,
        gap: f32,
    },
}

/// Characters that stay together, at their place on an endless line.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Cluster {
    start: usize,
    left: f32,
    right: f32,
    /// Space that is needed in front if a line begins here.
    lead: f32,
    /// Space that a box takes up behind this if a line ends here.
    tail: f32,
    /// Whether the box ends here. Where it goes on, browsers let its edge stick out of the line.
    closes: bool,
    kind: Kind,
    /// Whether a line may begin here.
    begins: bool,
}

impl Cluster {
    /// How far a line has to reach to hold this.
    fn reach(&self) -> f32 {
        if self.closes { self.right + self.tail } else { self.right }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Ink,
    /// May stick out at the end of a line.
    Space,
    LineEnd,
}

/// The clusters of each line.
pub type Lines = Vec<Range<usize>>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Align {
    #[default]
    Start,
    Center,
    End,
}

/// The size of code, compared to the text around it.
const CODE: f32 = 0.85;
/// Browsers measure in steps of this many pixels. That decides whether a word still fits when it
/// comes close, and shows in the width of longer code.
const STEP: f32 = 1. / 64.;

fn floor(length: f32) -> f32 {
    (length / STEP).floor() * STEP
}

fn code_size(base: f32) -> f32 {
    floor(base * CODE)
}

const ICON: f32 = 14.;
/// Between an icon and its text, in em.
const ICON_GAP: f32 = 0.2;

impl Text {
    /// `is_prompt` is for text in a bubble.
    pub fn new(rich: &RichText, base: Type, is_prompt: bool, window: &Window, fonts: &Fonts) -> Self {
        let mut shaper = Shaper {
            rich,
            base,
            is_prompt,
            window,
            fonts,
            kerns_spaces: matches!(&*fonts.text, "Liberation Sans" | "Arial" | "Arimo" | "Helvetica"),
            segments: Vec::with_capacity(rich.spans.len()),
            clusters: Vec::with_capacity(rich.text.len()),
            x: 0.,
            element: 0.,
        };
        shaper.shape();
        shaper.mark_line_starts();
        let text = base.extent(window, fonts);
        let code = extent(&fonts.code(), code_size(base.size), base.line_height * CODE, window);
        Self {
            len: rich.text.len(),
            segments: shaper.segments,
            clusters: shaper.clusters,
            links: rich.links.iter().map(|link| link.opens().then(|| link.url.clone().into())).collect(),
            extent: text,
            code_extent: (text.0.max(code.0), text.1.max(code.1)),
            code_back: if is_prompt { fade(theme().message_text, 0.1) } else { theme().inline_code },
        }
    }

    pub fn lines(&self, width: f32) -> Lines {
        break_lines(&self.clusters, width)
    }

    /// Like [`Text::lines`], but tries not to leave a short word alone on the last line. Browsers
    /// don't do that for text with code, whose boxes continue on the next line.
    pub fn pretty_lines(&self, width: f32, size: f32) -> Lines {
        let mut lines = self.lines(width);
        if lines.len() > 1 && !self.clusters.iter().any(|cluster| cluster.tail > 0.) {
            avoid_lone_words(&self.clusters, width, size, &mut lines);
        }
        lines
    }

    /// The widths of the longest word and of the longest line.
    pub fn widths(&self) -> (f32, f32) {
        let mut word = 0f32;
        let mut left = None;
        for cluster in &self.clusters {
            match cluster.kind {
                Kind::LineEnd => left = None,
                Kind::Space => {}
                Kind::Ink => {
                    if cluster.begins || left.is_none() {
                        left = Some(cluster.left - cluster.lead);
                    }
                    word = word.max(cluster.reach() - left.unwrap_or_default());
                }
            }
        }
        (word, self.widest(&self.lines(f32::INFINITY)))
    }

    /// Whether the width was too small for one of the lines.
    pub fn wraps(&self, lines: &Lines) -> bool {
        lines.len() > 1 + self.clusters.iter().filter(|cluster| cluster.kind == Kind::LineEnd).count()
    }

    pub fn widest(&self, lines: &Lines) -> f32 {
        lines.iter().map(|line| self.edges(line)).fold(0., |widest, (left, right)| widest.max(right - left))
    }

    pub fn height(&self, lines: &Lines) -> f32 {
        lines.iter().map(|line| self.line_extent(line)).map(|(above, below)| above + below).sum()
    }

    /// Which of the lines a place in the text is on.
    pub fn line_of(&self, lines: &Lines, place: usize) -> usize {
        let cluster = self.clusters.partition_point(|cluster| cluster.start <= place).saturating_sub(1);
        lines.partition_point(|line| line.start <= cluster).saturating_sub(1)
    }

    /// How far a place in the text is from the left edge of the line. Those before and after the
    /// line are at its ends.
    pub fn left_of(&self, line: &Range<usize>, place: usize) -> f32 {
        let clusters = &self.clusters[line.clone()];
        let count = clusters.partition_point(|cluster| cluster.start <= place);
        let Some(cluster) = count.checked_sub(1).map(|index| clusters[index]) else { return 0. };
        // Letters that are drawn as one have places in between.
        let end = self.clusters.get(line.start + count).map_or(self.len, |next| next.start);
        let share = (place - cluster.start) as f32 / (end - cluster.start) as f32;
        cluster.left + (cluster.right - cluster.left) * share.min(1.) - self.edges(line).0
    }

    /// The place in the text that is closest to this distance from the left edge of the line.
    pub fn place_at(&self, line: &Range<usize>, left: f32) -> usize {
        let clusters = &self.clusters[line.clone()];
        let left = left + self.edges(line).0;
        match clusters.iter().find(|cluster| left < (cluster.left + cluster.right) / 2.) {
            Some(cluster) => cluster.start,
            None if line.end == self.clusters.len() => self.len,
            // What comes after the last character is already on the next line.
            None => clusters.last().map_or(0, |last| last.start),
        }
    }

    fn line_extent(&self, line: &Range<usize>) -> (f32, f32) {
        let has_code = self.clusters[line.clone()].iter().any(|cluster| cluster.tail > 0.);
        if has_code { self.code_extent } else { self.extent }
    }

    fn edges(&self, line: &Range<usize>) -> (f32, f32) {
        edges(&self.clusters[line.clone()])
    }

    /// The bytes in a line, without the line end behind it.
    fn bytes(&self, line: &Range<usize>) -> Range<usize> {
        let at = |index: usize| self.clusters.get(index).map_or(self.len, |cluster| cluster.start);
        at(line.start)..at(line.end)
    }

    /// Adds the lines to a canvas, aligned within `width`. The user can select them if they are a
    /// leaf of a document.
    pub fn place(
        &self,
        lines: &Lines,
        (x, y): (f32, f32),
        width: f32,
        align: Align,
        leaf: Option<u32>,
        canvas: &mut Canvas,
    ) {
        let mut placed = Vec::with_capacity(if leaf.is_some() { lines.len() } else { 0 });
        let mut top = y;
        let first_link = canvas.links.len();
        canvas.links.extend(self.links.iter().cloned());
        let mut current = 0;
        let mut cursor = None;
        for line in lines {
            let (left, right) = self.edges(line);
            let free = (width - (right - left)).max(0.);
            let shift = match align {
                Align::Start => 0.,
                Align::Center => free / 2.,
                Align::End => free,
            };
            let offset = x + shift - left;
            let (above, below) = self.line_extent(line);
            let baseline = top + above;
            // Letters and icons are on top of what marks them as selected, which is on top of boxes.
            let (mut letters, mut pieces) = (Vec::new(), Vec::new());
            while let Some(segment) = self.segments.get(current).filter(|segment| segment.clusters.start < line.end) {
                let end = segment.clusters.end.min(line.end);
                let part = segment.clusters.start.max(line.start)..end;
                let clusters = &self.clusters[part.clone()];
                let shaped = if part == segment.clusters {
                    segment.line.clone()
                } else {
                    let until = if end == segment.clusters.end {
                        segment.line.len()
                    } else {
                        self.clusters[end].start - segment.start
                    };
                    cursor.get_or_insert_with(|| segment.line.cursor()).take_until(until)
                };
                let left = offset + clusters[0].left;
                let width = ink(clusters).map_or(0., |last| last.right - clusters[0].left);
                let size = f32::from(shaped.font_size);
                let (ascent, descent) = (f32::from(shaped.ascent), f32::from(shaped.descent));
                let mut link = Rect::new(left, top, width, above + below);
                match segment.look {
                    Look::Code if width > 0. => {
                        let edge = size * 0.1 + 1.;
                        let (over, under) = (ascent.round() + edge, descent.round() + edge);
                        let rect =
                            Rect::new(left - segment.lead, baseline - over, width + 2. * segment.lead, over + under);
                        canvas.push(Item::Quad { rect, radius: theme().round(4.), color: self.code_back });
                    }
                    Look::Icon { symbol, color, .. } if part.start == segment.clusters.start => {
                        let icon_left = left - size * ICON_GAP - ICON;
                        let rect = Rect::new(icon_left, baseline + ICON * 0.125 - ICON, ICON, ICON);
                        letters.push(Item::Symbol { rect, symbol, color });
                        link = Rect::new(icon_left, top, left + width - icon_left, above + below);
                    }
                    _ => {}
                }
                if let Some(index) = segment.link {
                    let underline = baseline + descent;
                    canvas.areas.push(LinkArea {
                        rect: link,
                        link: first_link + index as usize,
                        underline,
                        inside: None,
                    });
                }
                pieces.push((letters.len(), clusters[0].start));
                letters.push(Item::Text { x: left, y: baseline - ascent, line: shaped.into() });
                if end < segment.clusters.end {
                    // The rest of it is on the next line.
                    break;
                }
                current += 1;
                cursor = None;
            }
            if leaf.is_some() {
                let item = canvas.items.len();
                pieces.iter_mut().for_each(|(piece, _)| *piece += item);
                let rect = Rect::new(x + shift, top, right - left, above + below);
                placed.push(TextLine { rect, range: self.bytes(line), pieces, item });
            }
            canvas.items.append(&mut letters);
            top += above + below;
        }
        if let Some(leaf) = leaf {
            canvas.passages.push(Passage { leaf, text: Placed::Lines(placed), cut: None });
        }
    }
}

/// The left and right edges of a line, without the spaces at its end.
fn edges(clusters: &[Cluster]) -> (f32, f32) {
    let Some(first) = clusters.first() else { return (0., 0.) };
    let left = first.left - first.lead;
    (left, ink(clusters).map_or(left, |last| last.right + last.tail))
}

/// The last cluster that isn't a space.
fn ink(clusters: &[Cluster]) -> Option<&Cluster> {
    clusters.iter().rev().find(|cluster| cluster.kind == Kind::Ink)
}

/// How much closer than usual a capital stands to a space in Arial, and in the fonts made to have
/// its measures. GPUI shapes one word at a time, which leaves this out, and longer lines would break
/// earlier than they do elsewhere.
fn space_kerning(letter: u8, is_after: bool, is_bold: bool) -> f32 {
    let units = match (letter, is_after, is_bold) {
        (b'A', _, false) => 113.,
        (b'A', _, true) | (b'L', false, false) => 76.,
        (b'T', _, false) | (b'Y', _, _) | (b'P', false, _) | (b'L', false, true) => 37.,
        _ => 0.,
    };
    -units / 2048.
}

struct Shaper<'a> {
    rich: &'a RichText,
    base: Type,
    is_prompt: bool,
    window: &'a Window,
    fonts: &'a Fonts,
    kerns_spaces: bool,
    segments: Vec<Segment>,
    clusters: Vec<Cluster>,
    /// The width so far.
    x: f32,
    /// Where the current element's text starts. Each has its width rounded up.
    element: f32,
}

impl Shaper<'_> {
    fn shape(&mut self) {
        let mut start = 0;
        let mut spans = self.rich.spans.as_slice();
        while !spans.is_empty() {
            // Neighbours are shaped together, unless one has a size or an icon of its own.
            let is_plain =
                |span: &&Span| span.style.kind == SpanKind::Text && span.icon.is_none() && span.link.is_none();
            let count = spans.iter().take_while(is_plain).count().max(1);
            let (group, rest) = spans.split_at(count);
            let end = group[count - 1].end;
            let mut look = Look::of(&group[0], self.rich);
            for (index, part) in self.rich.text[start..end].split('\n').enumerate() {
                if index > 0 {
                    self.end_line(start);
                    start += 1;
                }
                let end = start + part.len();
                while start < end {
                    let (next, kerning) = self.kerned_space(start..end, look);
                    self.add(start..next, group, look);
                    self.x += kerning * self.base.size;
                    start = next;
                    // Only the first line has the icon.
                    if look != Look::Code {
                        look = Look::Plain;
                    }
                }
            }
            spans = rest;
        }
    }

    /// Finds the first space that should stand closer to a letter. Returns where the letter and the
    /// space meet, and how much closer in em.
    fn kerned_space(&self, range: Range<usize>, look: Look) -> (usize, f32) {
        if !self.kerns_spaces || look == Look::Code {
            return (range.end, 0.);
        }
        let text = &self.rich.text.as_bytes()[range.clone()];
        let pairs = text.windows(2).enumerate().filter_map(|(index, pair)| {
            let (letter, is_after) = match pair {
                [b' ', letter] => (*letter, true),
                [letter, b' '] => (*letter, false),
                _ => return None,
            };
            if !letter.is_ascii_uppercase() {
                return None;
            }
            let at = range.start + index + 1;
            let span = self.rich.spans.partition_point(|span| span.end <= at);
            let is_bold = self.base.weight >= FontWeight::SEMIBOLD
                || self.rich.spans.get(span).is_some_and(|span| span.style.bold);
            let kerning = space_kerning(letter, is_after, is_bold);
            (kerning != 0.).then_some((at, kerning))
        });
        pairs.into_iter().next().unwrap_or((range.end, 0.))
    }

    fn end_line(&mut self, start: usize) {
        let kind = Kind::LineEnd;
        self.clusters.push(Cluster {
            start,
            left: self.x,
            right: self.x,
            lead: 0.,
            tail: 0.,
            closes: false,
            kind,
            begins: false,
        });
    }

    fn add(&mut self, range: Range<usize>, spans: &[Span], look: Look) {
        let size = if look == Look::Code { code_size(self.base.size) } else { self.base.size };
        let mut runs = Vec::with_capacity(spans.len());
        let mut at = range.start;
        for span in spans.iter().skip_while(|span| span.end <= range.start) {
            let end = span.end.min(range.end);
            runs.push(self.run(end - at, span));
            at = end;
            if at == range.end {
                break;
            }
        }
        let text = SharedString::new(&self.rich.text[range.clone()]);
        let line = self.window.text_system().shape_line(text, px(size), &runs, None);
        let edge = floor(size * 0.35) + 1.;
        let (lead, tail) = match look {
            Look::Plain => (0., 0.),
            Look::Code => (edge, edge),
            Look::Icon { gap, .. } => (floor(size * (gap + ICON_GAP)) + ICON, 0.),
        };
        let mut left = self.x + lead;
        if lead > 0. {
            self.element = left;
        }
        let first = self.clusters.len();
        let mut ends = spans.iter().map(|span| span.end).skip_while(|end| *end <= range.start).peekable();
        for (index, (start, from, to)) in clusters(&line).into_iter().enumerate() {
            let start = range.start + start;
            if ends.next_if(|end| *end <= start).is_some() {
                left = self.end_element(left + from) - from;
            }
            let is_space = matches!(self.rich.text.as_bytes()[start], b' ' | b'\t');
            self.clusters.push(Cluster {
                start,
                left: left + from,
                right: left + to,
                lead: if index == 0 || look == Look::Code { lead } else { 0. },
                tail,
                closes: false,
                kind: if is_space { Kind::Space } else { Kind::Ink },
                begins: false,
            });
        }
        if let Some(last) = self.clusters.last_mut() {
            last.closes = tail > 0.;
        }
        self.x = left + f32::from(line.width());
        if ends.peek() == Some(&range.end) {
            self.x = self.end_element(self.x) + tail;
            self.element = self.x;
        }
        let link = spans[0].link;
        self.segments.push(Segment {
            clusters: first..self.clusters.len(),
            start: range.start,
            line,
            lead,
            look,
            link,
        });
    }

    /// Rounds the width of the element that ends at `x`. Returns where the next one starts.
    fn end_element(&mut self, x: f32) -> f32 {
        // Floats are off by less than this, which must not add a whole step.
        const NOISE: f32 = STEP / 32.;
        self.element += floor(x - self.element - NOISE) + STEP;
        self.element
    }

    fn run(&self, len: usize, span: &Span) -> TextRun {
        let style = span.style;
        let weight = match style.kind {
            _ if style.bold => FontWeight::BOLD,
            SpanKind::File | SpanKind::Attachment if self.base.weight < FontWeight::MEDIUM => FontWeight::MEDIUM,
            _ => self.base.weight,
        };
        let family = if style.kind == SpanKind::Code { self.fonts.code() } else { self.fonts.text(weight) };
        let font = Font { weight, style: if style.italic { FontStyle::Italic } else { FontStyle::Normal }, ..family };
        let color = match style.kind {
            SpanKind::Text => self.base.color,
            SpanKind::Code | SpanKind::Attachment if self.is_prompt => theme().message_text,
            SpanKind::Code | SpanKind::Attachment => theme().foreground,
            SpanKind::Link => theme().link,
            SpanKind::File => match theme().message_file {
                Some(color) if self.is_prompt => color,
                _ => link_look(self.rich.url(span)).2.unwrap_or(self.base.color),
            },
        };
        let strikethrough = style.strike.then(|| StrikethroughStyle { thickness: px(1.), color: None });
        TextRun { strikethrough, ..run(len, font, color) }
    }

    fn mark_line_starts(&mut self) {
        mark_line_starts(&mut self.clusters, &self.rich.text);
        // A file's name never wraps, but lines may end on both sides of it.
        let mut start = 0;
        for span in &self.rich.spans {
            if matches!(span.style.kind, SpanKind::File | SpanKind::Attachment) {
                let at = |byte| self.clusters.partition_point(|cluster| cluster.start < byte);
                let (from, to) = (at(start), at(span.end));
                self.clusters[from..to].iter_mut().for_each(|cluster| cluster.begins = false);
                let before = self.rich.text[..start].chars().next_back();
                let after = self.rich.text[span.end..].chars().next();
                if let Some(cluster) = self.clusters.get_mut(from) {
                    cluster.begins = before.is_some_and(|before| !"([{<\"'\u{201c}\u{2018}".contains(before));
                }
                if let Some(cluster) = self.clusters.get_mut(to) {
                    cluster.begins = after.is_some_and(|after| !")]}>\"'\u{201d}\u{2019}.,:;!?/ ".contains(after));
                }
            }
            start = span.end;
        }
    }
}

pub fn run(len: usize, font: Font, color: Hsla) -> TextRun {
    TextRun { len, font, color, background_color: None, underline: None, strikethrough: None }
}

impl Look {
    fn of(span: &Span, rich: &RichText) -> Self {
        let icon = |symbol, color, gap| Self::Icon { symbol, color, gap };
        match span.icon {
            _ if span.style.kind == SpanKind::Code => Self::Code,
            None => Self::Plain,
            Some(InlineIcon::GitHub) => icon(Symbol::Mark(Mark::GitHub), theme().link, 0.25),
            Some(InlineIcon::Globe) => icon(Symbol::Icon(Icon::Globe), theme().link, 0.25),
            Some(InlineIcon::File) => {
                let (symbol, color, _) = link_look(rich.url(span));
                icon(symbol, color, 0.)
            }
            Some(InlineIcon::Image) if span.style.kind == SpanKind::Link => {
                icon(Symbol::Icon(Icon::Image), theme().link, 0.25)
            }
            Some(InlineIcon::Image) => icon(Symbol::Icon(Icon::Image), theme().muted, 0.),
            Some(InlineIcon::Thread) => icon(Symbol::Icon(Icon::MessagesSquare), theme().muted, 0.),
            Some(InlineIcon::Attachment) => icon(Symbol::Icon(Icon::File), theme().muted, 0.),
        }
    }
}

/// The start of every cluster with its left and right edges, in the order of the text.
fn clusters(line: &ShapedLine) -> Vec<(usize, f32, f32)> {
    let mut clusters: Vec<(usize, f32, f32)> = Vec::with_capacity(line.len());
    for glyph in line.runs.iter().flat_map(|run| run.glyphs.iter()) {
        let x = f32::from(glyph.position.x);
        if let Some(last) = clusters.last_mut() {
            if last.0 == glyph.index {
                continue;
            }
            last.2 = x;
        }
        clusters.push((glyph.index, x, x));
    }
    if let Some(last) = clusters.last_mut() {
        last.2 = line.width().into();
    }
    // Text that is written from right to left comes in the order it is painted.
    if !clusters.is_sorted_by_key(|cluster| cluster.0) {
        clusters.sort_by_key(|cluster| cluster.0);
        let mut x = 0.;
        for (_, left, right) in &mut clusters {
            let width = *right - *left;
            (*left, *right) = (x, x + width);
            x += width;
        }
    }
    clusters
}

/// Breaks code into the lines that fit into `width`, as ranges of its bytes. Most of it needs no
/// shaping, because every character is as wide as `advance`.
pub fn wrap_code(code: &str, width: f32, advance: f32, shape: impl Fn(&str) -> ShapedLine) -> Vec<Range<usize>> {
    let columns = ((width + TOLERANCE) / advance).max(1.) as usize;
    let mut lines = Vec::new();
    let mut start = 0;
    for line in code.split('\n') {
        let end = start + line.len();
        if line.is_ascii() && line.len() <= columns {
            lines.push(start..end);
        } else {
            let positions: Vec<_> = if line.is_ascii() {
                (0..line.len()).map(|column| (column, column as f32 * advance, (column + 1) as f32 * advance)).collect()
            } else {
                clusters(&shape(line))
            };
            let mut clusters: Vec<_> = positions
                .into_iter()
                .map(|(start, left, right)| {
                    let kind = if line.as_bytes()[start] == b' ' { Kind::Space } else { Kind::Ink };
                    Cluster { start, left, right, lead: 0., tail: 0., closes: false, kind, begins: false }
                })
                .collect();
            mark_line_starts(&mut clusters, line);
            let at = |index: usize| start + clusters.get(index).map_or(line.len(), |cluster| cluster.start);
            lines.extend(break_lines(&clusters, width).into_iter().map(|part| at(part.start)..at(part.end)));
        }
        start = end + 1;
    }
    lines
}

fn mark_line_starts(clusters: &mut [Cluster], text: &str) {
    let mut next = 0;
    line_starts(text, |start| {
        next += clusters[next..].iter().take_while(|cluster| cluster.start < start).count();
        if let Some(cluster) = clusters.get_mut(next).filter(|cluster| cluster.start == start) {
            cluster.begins = true;
        }
    });
}

/// Browsers let words stick out by one step. The rest is for floats.
const TOLERANCE: f32 = STEP * 1.1;

fn break_lines(clusters: &[Cluster], width: f32) -> Lines {
    let mut lines = Vec::new();
    let (mut first, mut last_start, mut index) = (0, None, 0);
    while let Some(cluster) = clusters.get(index) {
        if cluster.kind == Kind::LineEnd {
            lines.push(first..index);
            index += 1;
            (first, last_start) = (index, None);
            continue;
        }
        if index > first {
            if cluster.begins {
                last_start = Some(index);
            }
            let left = clusters[first].left - clusters[first].lead;
            if cluster.kind == Kind::Ink && cluster.reach() - left > width + TOLERANCE {
                // A word that is longer than a line breaks anywhere.
                let next = last_start.take().unwrap_or(index);
                lines.push(first..next);
                first = next;
                continue;
            }
        }
        index += 1;
    }
    lines.push(first..clusters.len());
    lines
}

/// Breaks the last lines of a paragraph once more if its last one is a single short word. Follows
/// Chrome's rules for `text-wrap: pretty`.
fn avoid_lone_words(clusters: &[Cluster], width: f32, size: f32, lines: &mut Lines) {
    const MOST_LINES: usize = 4;
    let mut start = 0;
    for end in 1..=lines.len() {
        let next = lines[end - 1].end;
        if end < lines.len() && clusters[next].kind != Kind::LineEnd {
            continue;
        }
        let part = start.max(end.saturating_sub(MOST_LINES))..end;
        if let Some(better) = without_lone_word(clusters, width, size, &lines[part.clone()]) {
            lines[part].clone_from_slice(&better);
        }
        start = end;
    }
}

fn without_lone_word(clusters: &[Cluster], width: f32, size: f32, lines: &[Range<usize>]) -> Option<Lines> {
    const LONE_WORD: f32 = 50_000.;
    let length = |line: Range<usize>| {
        let (left, right) = edges(&clusters[line]);
        right - left
    };
    let [first, .., last] = lines else { return None };
    let begins = |range: Range<usize>| range.filter(|index| clusters[*index].begins);
    if begins(last.start + 1..last.end).next().is_some() || length(last.clone()) >= width / 3. {
        return None;
    }
    let starts: Vec<usize> =
        [first.start].into_iter().chain(begins(first.start + 1..last.end)).chain([last.end]).collect();
    if starts.len() < 5 {
        return None;
    }
    // The least that lines up to each start cost, with the start before and how many lines there are.
    let mut best = vec![(0., 0, 0)];
    for end in 1..starts.len() {
        let is_last = end + 1 == starts.len();
        let mut found = (f32::INFINITY, 0, 0);
        for start in (0..end).rev() {
            let free = width + TOLERANCE - length(starts[start]..starts[end]);
            if free < 0. {
                break;
            }
            let cost = match is_last {
                true if start + 2 == starts.len() => LONE_WORD,
                true => 0.,
                false => free * free,
            };
            if best[start].0 + cost < found.0 {
                found = (best[start].0 + cost, start, best[start].2 + 1);
            }
        }
        // Every line has its price, so that there are not more of them than needed.
        found.0 += 4. * width * size;
        best.push(found);
    }
    if best.last()?.2 != lines.len() {
        return None;
    }
    let mut better = Vec::with_capacity(lines.len());
    let mut end = starts.len() - 1;
    while end > 0 {
        let start = best[end].1;
        better.push(starts[start]..starts[end]);
        end = start;
    }
    better.reverse();
    Some(better)
}

/// Reports where a line may begin after another one ends, in ascending order.
fn line_starts(text: &str, mut report: impl FnMut(usize)) {
    let mut unicode = (!text.is_ascii()).then(|| unicode_linebreak::linebreaks(text).map(|(at, _)| at).peekable());
    let mut before = None;
    let mut last = None;
    for (at, next) in text.char_indices() {
        let may_break = match last {
            None | Some('\n') => false,
            _ if matches!(next, ' ' | '\t' | '\n') => false,
            Some(' ' | '\t') => true,
            Some(last) if last.is_ascii() && next.is_ascii() => breaks_between(before, last, next),
            Some(_) => unicode.as_mut().is_some_and(|breaks| {
                while breaks.next_if(|found| *found < at).is_some() {}
                breaks.peek() == Some(&at)
            }),
        };
        if may_break {
            report(at);
        }
        (before, last) = (last, Some(next));
    }
}

/// Chrome's rules for ASCII, which are stricter than Unicode's.
fn breaks_between(before: Option<char>, last: char, next: char) -> bool {
    match last {
        // A minus stays with its number.
        '-' if next.is_ascii_digit() => before.is_some_and(|before| before.is_ascii_alphanumeric()),
        '-' => !"!$),./:;?]}".contains(next),
        '?' => !"!\"'),./:;?]}".contains(next),
        _ if "!\"#%&)*+,.:;=>\\]|}~".contains(last) => "(<[{".contains(next),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Clusters that are 10 wide each.
    fn monospaced(text: &str) -> Vec<Cluster> {
        let mut clusters: Vec<_> = text
            .char_indices()
            .enumerate()
            .map(|(index, (start, char))| Cluster {
                start,
                left: index as f32 * 10.,
                right: (index + 1) as f32 * 10.,
                lead: 0.,
                tail: 0.,
                closes: false,
                kind: match char {
                    ' ' => Kind::Space,
                    '\n' => Kind::LineEnd,
                    _ => Kind::Ink,
                },
                begins: false,
            })
            .collect();
        line_starts(text, |at| {
            clusters.iter_mut().filter(|cluster| cluster.start == at).for_each(|cluster| cluster.begins = true)
        });
        clusters
    }

    fn wrapped(text: &str, columns: usize) -> Vec<String> {
        let chars: Vec<char> = text.chars().collect();
        break_lines(&monospaced(text), columns as f32 * 10.)
            .into_iter()
            .map(|line| chars[line].iter().collect())
            .collect()
    }

    #[test]
    fn lines_break_between_words() {
        assert_eq!(wrapped("the quick brown fox", 10), ["the quick ", "brown fox"]);
        assert_eq!(wrapped("exactly ten  more", 11), ["exactly ten  ", "more"]);
        assert_eq!(wrapped("", 10), [""]);
        assert_eq!(wrapped("one\n\ntwo", 10), ["one", "", "two"]);
    }

    #[test]
    fn long_words_break_anywhere() {
        assert_eq!(wrapped("a incomprehensibilities b", 10), ["a ", "incomprehe", "nsibilitie", "s b"]);
        assert_eq!(wrapped("wide", 0), ["w", "i", "d", "e"]);
    }

    #[test]
    fn short_words_have_company_on_the_last_line() {
        let pretty = |text: &str, columns: usize| -> Vec<String> {
            let (clusters, width) = (monospaced(text), columns as f32 * 10.);
            let mut lines = break_lines(&clusters, width);
            avoid_lone_words(&clusters, width, 14., &mut lines);
            let chars: Vec<char> = text.chars().collect();
            lines.into_iter().map(|line| chars[line].iter().collect()).collect()
        };
        assert_eq!(pretty("open it and type, but do not submit", 30), ["open it and type, but do ", "not submit"]);
        // Long enough to stand alone.
        assert_eq!(
            pretty("open it and type, but do not submit it", 30),
            ["open it and type, but do not ", "submit it"]
        );
        assert_eq!(
            pretty("open it and type, but do not submitting", 30),
            ["open it and type, but do not ", "submitting"]
        );
        // There is no other way to break these.
        assert_eq!(pretty("incomprehensibilities no", 21), ["incomprehensibilities ", "no"]);
        // Each paragraph by itself.
        assert_eq!(
            pretty("one two three four go\none two three four go", 18),
            ["one two three ", "four go", "one two three ", "four go"]
        );
    }

    #[test]
    fn punctuation_breaks_like_in_chrome() {
        let marked = |text: &str| {
            let mut marked = String::new();
            let mut from = 0;
            line_starts(text, |at| {
                marked += &text[from..at];
                marked.push('|');
                from = at;
            });
            marked + &text[from..]
        };
        assert_eq!(marked("src/main.rs"), "src/main.rs");
        assert_eq!(marked("well-known a-1 -1 --all"), "well-|known |a-|1 |-1 |-|-|all");
        assert_eq!(marked("https://a.b/c?d=e&f"), "https://a.b/c?|d=e&f");
        assert_eq!(marked("f(x) (y),[z]"), "f(x) |(y),|[z]");
        assert_eq!(
            marked("a\u{2014}b c\u{2013}d e\u{2026} f\u{2192}g"),
            "a|\u{2014}|b |c\u{2013}|d |e\u{2026} |f\u{2192}g"
        );
        assert_eq!(marked("\u{65e5}\u{672c}\u{8a9e}"), "\u{65e5}|\u{672c}|\u{8a9e}");
    }

    #[test]
    fn places_in_wrapped_text() {
        let text = |content: &str| {
            let clusters = monospaced(content);
            Text {
                len: content.len(),
                segments: vec![],
                clusters,
                links: vec![],
                extent: (10., 5.),
                code_back: theme().inline_code,
                code_extent: (12., 8.),
            }
        };
        let phrase = text("the quick brown fox");
        let lines = phrase.lines(100.);
        assert_eq!([0, 9, 10, 19].map(|place| phrase.line_of(&lines, place)), [0, 0, 1, 1]);
        assert_eq!([0, 4, 10, 12].map(|place| phrase.left_of(&lines[0], place)), [0., 40., 100., 100.]);
        assert_eq!([3, 10, 13, 19].map(|place| phrase.left_of(&lines[1], place)), [0., 0., 30., 90.]);
        assert_eq!([-5., 44., 46.].map(|left| phrase.place_at(&lines[0], left)), [0, 4, 5]);
        assert_eq!(phrase.place_at(&lines[0], 500.), 9, "what follows the space is on the next line");
        assert_eq!([0., 500.].map(|left| phrase.place_at(&lines[1], left)), [10, 19]);

        let accented = text("a\u{e9}b");
        let line = &accented.lines(100.)[0];
        assert_eq!((accented.left_of(line, 3), accented.place_at(line, 21.)), (20., 3));
        let empty = text("");
        assert_eq!(
            (empty.line_of(&empty.lines(100.), 0), empty.left_of(&(0..0), 0), empty.place_at(&(0..0), 50.)),
            (0, 0., 0)
        );
    }

    #[test]
    fn code_wraps_into_ranges() {
        let code = "short\n    let value = other_value;\n\nabcdefghijklmnopqrstuvwxyz";
        let lines = wrap_code(code, 160., 10., |_| unreachable!("ASCII needs no shaping"));
        let shown: Vec<_> = lines.into_iter().map(|line| &code[line]).collect();
        assert_eq!(shown, ["short", "    let value = ", "other_value;", "", "abcdefghijklmnop", "qrstuvwxyz"]);
    }

    #[test]
    fn boxes_keep_their_edges_on_every_line() {
        let mut clusters = monospaced("code");
        for cluster in &mut clusters {
            (cluster.lead, cluster.tail) = (5., 5.);
        }
        clusters[3].closes = true;
        // All of it takes up 50 with both edges, and two characters 25 without the one behind them.
        let whole = 0..4;
        assert_eq!(break_lines(&clusters, 50.), [whole]);
        assert_eq!(break_lines(&clusters, 49.), [0..3, 3..4]);
        assert_eq!(break_lines(&clusters, 34.), [0..2, 2..4]);
        assert_eq!(break_lines(&clusters, 24.), [0..1, 1..2, 2..3, 3..4]);
    }
}
