//! Parts of a document that the user selects, and the Markdown they are copied as.

use std::{ops::Range, sync::Arc};

use crate::{
    draft::{line_at, word_at},
    file_link::FileRef,
    markdown::{Block, Grid, List, RichText, Span, SpanKind, Style, Table, TableAlignment},
};

/// A place in a document. Everything in it that has no parts of its own counts as a leaf, from top
/// to bottom: paragraphs, headings, code blocks, the cells of tables, images and rules.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Spot {
    pub leaf: u32,
    /// In bytes. It can be behind the end of the text, which then counts as the end.
    pub offset: usize,
}

impl Spot {
    pub const START: Self = Self::new(0, 0);
    pub const END: Self = Self::new(u32::MAX, usize::MAX);

    pub const fn new(leaf: u32, offset: usize) -> Self {
        Self { leaf, offset }
    }
}

/// What of a leaf's text is between two places, or nothing if that part is empty.
pub fn part_of(leaf: u32, len: usize, range: &Range<Spot>) -> Option<Range<usize>> {
    if leaf < range.start.leaf || leaf > range.end.leaf {
        return None;
    }
    let start = if leaf == range.start.leaf { range.start.offset.min(len) } else { 0 };
    let end = if leaf == range.end.leaf { range.end.offset.min(len) } else { len };
    (start < end).then_some(start..end)
}

/// The text of a leaf.
enum Leaf<'a> {
    Rich(&'a RichText),
    Code(&'a str),
}

/// The text of a leaf, unless it has none.
fn find(blocks: &[Arc<Block>], leaf: u32) -> Option<Leaf<'_>> {
    fn search<'a>(blocks: &'a [Arc<Block>], left: &mut u32) -> Option<Leaf<'a>> {
        for block in blocks {
            let found = match &**block {
                Block::List(list) => list.items.iter().find_map(|item| search(&item.blocks, left)),
                Block::Quote(blocks) | Block::Aligned(_, blocks) | Block::Row(blocks) => search(blocks, left),
                Block::Grid(grid) => grid.rows.iter().flatten().find_map(|cell| search(cell, left)),
                Block::Table(table) => table.rows.iter().flatten().find(|_| counted(left)).map(Leaf::Rich),
                Block::Paragraph(text) | Block::Heading(_, text) => counted(left).then_some(Leaf::Rich(text)),
                Block::Code(code) => counted(left).then_some(Leaf::Code(&code.code)),
                Block::Image(_) | Block::Rule => {
                    counted(left);
                    None
                }
            };
            if found.is_some() {
                return found;
            }
        }
        None
    }
    /// Whether this leaf is the one.
    fn counted(left: &mut u32) -> bool {
        let is_it = *left == 0;
        *left = left.wrapping_sub(1);
        is_it
    }
    search(blocks, &mut { leaf })
}

/// The word at a place. Code and the names of files count as one.
pub fn word_in(blocks: &[Arc<Block>], spot: Spot) -> Range<Spot> {
    let range = match find(blocks, spot.leaf) {
        Some(Leaf::Rich(text)) => {
            let place = text.text.floor_char_boundary(spot.offset);
            let index = text.spans.partition_point(|span| span.end <= place);
            match text.spans.get(index) {
                Some(span) if !matches!(span.style.kind, SpanKind::Text | SpanKind::Link) => {
                    index.checked_sub(1).map_or(0, |before| text.spans[before].end)..span.end
                }
                _ => word_at(&text.text, place),
            }
        }
        Some(Leaf::Code(code)) => word_at(code, code.floor_char_boundary(spot.offset)),
        None => return spot..spot,
    };
    Spot::new(spot.leaf, range.start)..Spot::new(spot.leaf, range.end)
}

/// The line at a place, up to the next line end that the text has.
pub fn line_in(blocks: &[Arc<Block>], spot: Spot) -> Range<Spot> {
    let text = match find(blocks, spot.leaf) {
        Some(Leaf::Rich(text)) => &*text.text,
        Some(Leaf::Code(code)) => code,
        None => return spot..spot,
    };
    let range = line_at(text, text.floor_char_boundary(spot.offset));
    Spot::new(spot.leaf, range.start)..Spot::new(spot.leaf, range.end)
}

/// Writes what is between two places as Markdown. Code blocks are written as they show, without
/// their fences. With `is_alone`, a part of a single leaf has no marks for the block it is from,
/// and a part of a single style none at all.
pub fn excerpt(blocks: &[Arc<Block>], range: &Range<Spot>, is_alone: bool) -> String {
    let mut writer = Writer { range, leaf: 0, touched: 0, last: None };
    let text = writer.blocks(blocks, "\n\n").unwrap_or_default();
    match writer.last {
        Some(last) if is_alone && writer.touched == 1 => last,
        _ => text,
    }
}

struct Writer<'a> {
    range: &'a Range<Spot>,
    /// The next one.
    leaf: u32,
    /// How many leaves have text in the range.
    touched: usize,
    /// The text of the last one of them, without marks for its block.
    last: Option<String>,
}

impl Writer<'_> {
    fn next_leaf(&mut self) -> u32 {
        self.leaf += 1;
        self.leaf - 1
    }

    /// Whether the next leaf, which has no text, is in the range.
    fn covers(&mut self) -> bool {
        let place = Spot::new(self.next_leaf(), 0);
        let is_covered = self.range.start < place && place < self.range.end || *self.range == (Spot::START..Spot::END);
        self.touched += usize::from(is_covered);
        self.last = self.last.take().filter(|_| !is_covered);
        is_covered
    }

    fn blocks(&mut self, blocks: &[Arc<Block>], between: &str) -> Option<String> {
        let written: Vec<String> = blocks.iter().filter_map(|block| self.block(block)).collect();
        (!written.is_empty()).then(|| written.join(between))
    }

    fn block(&mut self, block: &Block) -> Option<String> {
        match block {
            Block::Paragraph(text) => self.text(text),
            Block::Heading(level, text) => {
                let text = self.text(text)?;
                Some(format!("{} {}", "#".repeat((*level).into()), text.trim().replace('\n', " ")))
            }
            Block::List(list) => self.list(list),
            Block::Quote(blocks) => {
                let text = self.blocks(blocks, "\n\n")?;
                let lines = text.split('\n').map(|line| if line.is_empty() { ">".into() } else { format!("> {line}") });
                Some(lines.collect::<Vec<_>>().join("\n"))
            }
            Block::Code(code) => {
                let part = part_of(self.next_leaf(), code.code.len(), self.range)?;
                let text = slice(&code.code, part).to_owned();
                self.touched += 1;
                self.last = Some(text.clone());
                Some(text)
            }
            Block::Table(table) => self.table(table),
            Block::Image(image) => self.covers().then(|| {
                let written = format!("![{}]({})", image.alt, address(&image.source));
                match &image.link {
                    Some(link) => format!("[{written}]({})", address(&link.url)),
                    None => written,
                }
            }),
            Block::Rule => self.covers().then(|| "---".to_owned()),
            Block::Aligned(_, blocks) => self.blocks(blocks, "\n\n"),
            Block::Row(blocks) => self.blocks(blocks, " "),
            Block::Grid(grid) => self.grid(grid),
        }
    }

    fn text(&mut self, text: &RichText) -> Option<String> {
        let part = part_of(self.next_leaf(), text.text.len(), self.range)?;
        let written = rich(text, part.clone());
        self.touched += 1;
        let first = text.spans.partition_point(|span| span.end <= part.start);
        let is_one_style = text.spans.get(first).is_some_and(|span| part.end <= span.end);
        // A whole link keeps its address.
        let is_plain = is_one_style && (text.spans[first].link.is_none() || !is_whole(text, first, &part));
        self.last = Some(if is_plain { slice(&text.text, part).to_owned() } else { written.clone() });
        Some(written)
    }

    fn list(&mut self, list: &List) -> Option<String> {
        let mut items = Vec::new();
        for (index, item) in list.items.iter().enumerate() {
            let Some(text) = self.blocks(&item.blocks, if list.loose { "\n\n" } else { "\n" }) else { continue };
            let bullet = list.start.map_or("- ".into(), |start| format!("{}. ", start.saturating_add(index as u64)));
            let indent = format!("\n{}", " ".repeat(bullet.len()));
            let task = item.checked.map_or("", |checked| if checked { "[x] " } else { "[ ] " });
            let mut lines = text.split('\n');
            let mut written = format!("{bullet}{task}{}", lines.next().unwrap_or_default());
            for line in lines {
                written += if line.is_empty() { "\n" } else { &indent };
                written += line;
            }
            items.push(written);
        }
        (!items.is_empty()).then(|| items.join("\n"))
    }

    /// The rows with something in the range. What is outside of it leaves its cell empty.
    fn table(&mut self, table: &Table) -> Option<String> {
        let columns = table.rows.iter().map(Vec::len).max()?;
        let mut lines = Vec::new();
        for row in &table.rows {
            let mut cells: Vec<Option<String>> = row.iter().map(|cell| self.text(cell)).collect();
            if cells.iter().all(Option::is_none) {
                continue;
            }
            cells.resize(columns, None);
            let cells = cells.into_iter().map(|cell| cell.unwrap_or_default().replace('|', "\\|").replace('\n', " "));
            lines.push(format!("| {} |", cells.collect::<Vec<_>>().join(" | ")));
            if lines.len() == 1 {
                let marks = (0..columns).map(|column| match table.alignments.get(column) {
                    Some(TableAlignment::Left) => ":---",
                    Some(TableAlignment::Center) => ":---:",
                    Some(TableAlignment::Right) => "---:",
                    _ => "---",
                });
                lines.push(format!("| {} |", marks.collect::<Vec<_>>().join(" | ")));
            }
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }

    fn grid(&mut self, grid: &Grid) -> Option<String> {
        let columns = grid.rows.iter().map(Vec::len).max()?;
        let mut lines = Vec::new();
        for row in &grid.rows {
            let mut cells: Vec<Option<String>> = row.iter().map(|cell| self.blocks(cell, " ")).collect();
            if cells.iter().all(Option::is_none) {
                continue;
            }
            cells.resize(columns, None);
            let cells = cells.into_iter().map(|cell| cell.unwrap_or_default().replace('|', "\\|").replace('\n', " "));
            lines.push(format!("| {} |", cells.collect::<Vec<_>>().join(" | ")));
            if lines.len() == 1 {
                lines.push(format!("|{}", " --- |".repeat(columns)));
            }
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

/// A part of a text, whose ends may have moved into a character while the text was replaced.
pub fn slice(text: &str, part: Range<usize>) -> &str {
    &text[text.floor_char_boundary(part.start)..text.floor_char_boundary(part.end)]
}

fn start_of(text: &RichText, span: usize) -> usize {
    span.checked_sub(1).map_or(0, |before| text.spans[before].end)
}

fn is_whole(text: &RichText, span: usize, part: &Range<usize>) -> bool {
    part.start <= start_of(text, span) && text.spans[span].end <= part.end
}

/// An address that could not stand in a link by itself is put in brackets.
fn address(url: &str) -> String {
    if url.contains([' ', '(', ')']) { format!("<{url}>") } else { url.to_owned() }
}

/// Writes a part of a text with marks for its styles.
fn rich(text: &RichText, part: Range<usize>) -> String {
    let mut out = Marked::default();
    let mut index = text.spans.partition_point(|span| span.end <= part.start);
    while let Some(span) = text.spans.get(index).filter(|_| start_of(text, index) < part.end) {
        let first = index;
        index += 1;
        let Some(link) = span.link else {
            out.push(slice(&text.text, start_of(text, first).max(part.start)..span.end.min(part.end)), span.style);
            continue;
        };
        while text.spans.get(index).is_some_and(|next| next.link == Some(link)) {
            index += 1;
        }
        let whole = start_of(text, first)..start_of(text, index);
        let shown = whole.start.max(part.start)..whole.end.min(part.end);
        let label = slice(&text.text, shown.clone());
        let url = &*text.links[link as usize].url;
        if span.style.kind == SpanKind::File {
            // Only a part of a name leads nowhere.
            match shown == whole {
                true if FileRef::in_code(url).is_some() => out.push_as_is(&code(url)),
                true => out.push_as_is(&format!("[{label}]({})", address(url))),
                false => out.push(label, Style::default()),
            }
        } else if url == label || url.strip_prefix("https://") == Some(label) {
            out.push_as_is(label);
        } else {
            let label = spans(text, first..index, shown);
            out.push_as_is(&format!("[{label}]({})", address(url)));
        }
    }
    out.finish()
}

fn spans(text: &RichText, spans: Range<usize>, part: Range<usize>) -> String {
    let mut out = Marked::default();
    for index in spans {
        let Span { end, style, .. } = text.spans[index];
        let shown = start_of(text, index).max(part.start)..end.min(part.end);
        if shown.start < shown.end {
            out.push(slice(&text.text, shown), style);
        }
    }
    out.finish()
}

fn code(code: &str) -> String {
    let longest = code.split(|c| c != '`').map(str::len).max().unwrap_or_default();
    let fence = "`".repeat(longest + 1);
    let is_padded = code.starts_with(' ') && code.ends_with(' ') && !code.trim().is_empty();
    let space = if is_padded || code.starts_with('`') || code.ends_with('`') { " " } else { "" };
    format!("{fence}{space}{code}{space}{fence}")
}

/// Text with marks around what is bold, italic or struck out.
#[derive(Default)]
struct Marked {
    out: String,
    /// Marks that are still to be closed.
    open: Vec<&'static str>,
    /// Marks only count next to letters, so space at the end waits for what follows.
    space: String,
}

impl Marked {
    fn push(&mut self, text: &str, style: Style) {
        let content = if style.kind == SpanKind::Code { text } else { text.trim() };
        if content.is_empty() {
            self.space += text;
            return;
        }
        let start = if style.kind == SpanKind::Code { 0 } else { text.len() - text.trim_start().len() };
        let marks = [(style.bold, "**"), (style.strike, "~~"), (style.italic, "*")];
        let wanted: Vec<_> = marks.into_iter().filter(|(is_on, _)| *is_on).map(|(_, mark)| mark).collect();
        let kept = self.open.iter().zip(&wanted).take_while(|(open, wanted)| open == wanted).count();
        self.close(kept);
        self.out += &std::mem::take(&mut self.space);
        self.out += &text[..start];
        for mark in &wanted[kept..] {
            self.out += mark;
            self.open.push(mark);
        }
        self.out += &if style.kind == SpanKind::Code { code(content) } else { content.to_owned() };
        self.space = text[start + content.len()..].to_owned();
    }

    fn push_as_is(&mut self, text: &str) {
        self.close(0);
        self.out += &std::mem::take(&mut self.space);
        self.out += text;
    }

    fn close(&mut self, kept: usize) {
        for mark in self.open.drain(kept..).rev() {
            self.out += mark;
        }
    }

    fn finish(mut self) -> String {
        self.close(0);
        self.out + &self.space
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::markdown::{Document, Flavor};

    fn blocks(text: &str) -> Vec<Arc<Block>> {
        Document::parse(&text.into(), Flavor::Reply, None).blocks
    }

    fn all(text: &str) -> String {
        excerpt(&blocks(text), &(Spot::START..Spot::END), false)
    }

    fn part(text: &str, from: (u32, usize), to: (u32, usize)) -> String {
        excerpt(&blocks(text), &(Spot::new(from.0, from.1)..Spot::new(to.0, to.1)), true)
    }

    #[test]
    fn whole_documents_stay_the_same() {
        for text in [
            "# Title\n\nSome **bold *and italic*** text with `code`, ~~not this~~ and [a link](https://a.b/c).",
            "- one\n- two\n  - deeper\n  - [x] done\n- three",
            "3. three\n4. four",
            "> quoted\n>\n> more",
            "| a | b |\n| --- | ---: |\n| 1 | `2` |",
            "![A picture](shots/one.png)",
            "[![A picture](shots/one.png)](https://a.b/c)",
            "See https://a.b/c and `src/main.rs:12`.",
            "Above\n\n---\n\nBelow",
            "``a ` b``",
        ] {
            assert_eq!(all(text), text);
        }
    }

    #[test]
    fn code_blocks_lose_their_fences() {
        assert_eq!(all("Run:\n\n```sh\nmake\n\nmake test\n```\n\nDone."), "Run:\n\nmake\n\nmake test\n\nDone.");
        assert_eq!(all("1. Run:\n   ```sh\n   a\n\n   b\n   ```"), "1. Run:\n   a\n\n   b");
        assert_eq!(part("```sh\nmake test\n```", (0, 5), (0, 99)), "test");
    }

    #[test]
    fn parts_have_only_the_marks_they_need() {
        let text = "# Title\n\nSome **bold words** here\n\n- first\n- second";
        assert_eq!(part(text, (0, 0), (0, 5)), "Title");
        // Inside of one style there are no marks.
        assert_eq!(part(text, (1, 5), (1, 15)), "bold words");
        assert_eq!(part(text, (1, 0), (1, 9)), "Some **bold**");
        assert_eq!(part(text, (1, 9), (1, 20)), " **words** here");
        assert_eq!(part(text, (0, 2), (1, 4)), "# tle\n\nSome");
        assert_eq!(part(text, (2, 3), (3, 3)), "- st\n- sec");
        // Nothing of the title and the last item is selected.
        assert_eq!(part(text, (0, 5), (3, 0)), "Some **bold words** here\n\n- first");
        assert_eq!(part(text, (1, 3), (1, 3)), "");
    }

    #[test]
    fn parts_of_links_and_tables() {
        let link = "See [the docs](https://a.b/c) now";
        assert_eq!(part(link, (0, 4), (0, 12)), "[the docs](https://a.b/c)");
        assert_eq!(part(link, (0, 4), (0, 7)), "the");
        let table = "| a | b |\n| --- | --- |\n| 1 | 2 |\n| 3 | 4 |";
        assert_eq!(part(table, (3, 0), (4, 1)), "|  | 2 |\n| --- | --- |\n| 3 |  |");
        assert_eq!(part(table, (3, 0), (3, 1)), "2");
    }

    #[test]
    fn images_count_when_they_are_in_between() {
        let text = "One\n\n![x](a%20b.png)\n\nTwo";
        assert_eq!(part(text, (0, 0), (2, 3)), "One\n\n![x](<a b.png>)\n\nTwo");
        assert_eq!(part(text, (0, 0), (1, 0)), "One");
    }

    #[test]
    fn clicks_select_words_and_lines() {
        let blocks = blocks("Call `do_it(now)` twice\n\n```sh\ncd a-b\nmake all\n```");
        let word = |leaf, offset| {
            let range = word_in(&blocks, Spot::new(leaf, offset));
            (range.start.offset, range.end.offset)
        };
        assert_eq!((word(0, 1), word(0, 4), word(0, 8), word(0, 20)), ((0, 4), (4, 5), (5, 15), (16, 21)));
        assert_eq!((word(1, 0), word(1, 9)), ((0, 2), (7, 11)));
        let line = |leaf, offset| {
            let range = line_in(&blocks, Spot::new(leaf, offset));
            (range.start.offset, range.end.offset)
        };
        assert_eq!((line(0, 7), line(1, 8), line(1, 999)), ((0, 21), (7, 15), (7, 15)));
        assert_eq!(line_in(&blocks, Spot::new(7, 1)), Spot::new(7, 1)..Spot::new(7, 1));
    }
}
