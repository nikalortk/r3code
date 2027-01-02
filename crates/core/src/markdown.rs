//! Markdown as the timeline shows it: blocks of styled text, ready to lay out.

use std::{
    borrow::Cow,
    iter::Peekable,
    ops::Range,
    sync::{Arc, OnceLock},
};

use pulldown_cmark::{Alignment, CodeBlockKind, Event, Options, Parser, Tag, TagEnd};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::{
    file_link::{FileRef, decode, folders},
    forge::Forge,
    highlight::Highlight,
    html::{Attributes, Step, Steps},
    model::Dimensions,
};

/// Whose text it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flavor {
    Reply,
    /// Keeps its line breaks.
    Thought,
    /// Keeps what its author typed: line breaks, and HTML as text.
    Prompt,
}

/// What GitHub adds to Markdown.
const EXTENSIONS: Options =
    Options::ENABLE_TABLES.union(Options::ENABLE_STRIKETHROUGH).union(Options::ENABLE_TASKLISTS);
/// Previews don't read more bytes than this.
const LONGEST_PREVIEW: usize = 1500;

#[derive(Debug)]
pub struct Document {
    pub blocks: Vec<Arc<Block>>,
    source: Arc<str>,
    flavor: Flavor,
    /// Where the last two blocks start, in the source and in `blocks`. Text added to the end can
    /// only change these: a line that is not complete may still join the block before it.
    open: [(usize, usize); 2],
    has_definitions: bool,
    files: FxHashSet<Box<str>>,
    folders: Folders,
}

type Folders = FxHashMap<Box<str>, Box<str>>;

#[derive(Debug)]
pub enum Block {
    Paragraph(RichText),
    Heading(u8, RichText),
    List(List),
    Quote(Vec<Arc<Block>>),
    Code(CodeBlock),
    Table(Table),
    Image(Image),
    Rule,
    /// Blocks that HTML put on one side or in the middle.
    Aligned(Alignment, Vec<Arc<Block>>),
    /// Images on the same line, as far as there is room.
    Row(Vec<Arc<Block>>),
    /// A table with images in it. Its columns are as wide as each other.
    Grid(Grid),
}

#[derive(Debug)]
pub struct Grid {
    /// What the cells of each row show. The first row is the header.
    pub rows: Vec<Vec<Vec<Arc<Block>>>>,
}

#[derive(Debug)]
pub struct List {
    /// The first number of an ordered list.
    pub start: Option<u64>,
    /// Items with blank lines between them keep a paragraph's distance.
    pub loose: bool,
    pub items: Vec<ListItem>,
}

#[derive(Debug)]
pub struct ListItem {
    pub checked: Option<bool>,
    pub blocks: Vec<Arc<Block>>,
}

#[derive(Debug)]
pub struct CodeBlock {
    pub language: Arc<str>,
    /// The name of the file that the code is from.
    pub title: Option<Arc<str>>,
    pub code: Arc<str>,
    pub highlight: Highlight,
}

impl CodeBlock {
    pub fn new(language: &str, code: &str) -> Self {
        let language = if language.is_empty() { "text".into() } else { language.to_ascii_lowercase().into() };
        Self { language, title: None, code: expand_tabs(code).into(), highlight: Highlight::default() }
    }
}

/// Finds a file's name behind the language of a code block, as in `ts title="a.ts"` or `ts src/a.ts`.
fn code_title(info: &str) -> Option<&str> {
    let attribute = ["title=", "filename=", "file="].iter().find_map(|name| {
        let start = info
            .to_ascii_lowercase()
            .match_indices(name)
            .map(|(at, _)| at)
            .find(|at| info[..*at].ends_with([' ', '\t', '{']))?;
        let value = &info[start + name.len()..];
        let value = match value.chars().next()? {
            quote @ ('"' | '\'') => value[1..].split(quote).next()?,
            _ => value.split([' ', '\t', '}']).next()?,
        };
        Some(value).filter(|value| !value.trim().is_empty())
    });
    let is_file = |word: &&str| {
        word.rsplit_once('.').is_some_and(|(name, extension)| {
            let is_name = |character: char| character.is_alphanumeric() || "_@./+$-[]()~".contains(character);
            let is_extension = !extension.is_empty() && extension.bytes().all(|byte| byte.is_ascii_alphanumeric());
            is_extension && name.chars().all(is_name) && !name.starts_with(['-', '+', '$'])
        })
    };
    attribute.or_else(|| info.split_whitespace().skip(1).find(is_file))
}

/// Puts spaces in place of tabs, up to the next column that is a multiple of four.
pub fn expand_tabs(text: &str) -> Cow<'_, str> {
    const STOP: usize = 4;
    if !text.contains('\t') {
        return text.into();
    }
    let mut expanded = String::with_capacity(text.len() + text.len() / 8);
    let mut column = 0;
    for character in text.chars() {
        match character {
            '\t' => {
                let count = STOP - column % STOP;
                expanded.extend(std::iter::repeat_n(' ', count));
                column += count;
            }
            '\n' => {
                expanded.push('\n');
                column = 0;
            }
            character => {
                expanded.push(character);
                column += 1;
            }
        }
    }
    expanded.into()
}

#[derive(Debug)]
pub struct Table {
    pub alignments: Vec<Alignment>,
    /// The first row is the header.
    pub rows: Vec<Vec<RichText>>,
    pub source: Arc<str>,
}

pub use pulldown_cmark::Alignment as TableAlignment;

/// All images in some blocks, from top to bottom.
pub fn images(blocks: &[Arc<Block>]) -> Vec<&Image> {
    fn collect<'a>(blocks: &'a [Arc<Block>], found: &mut Vec<&'a Image>) {
        for block in blocks {
            match &**block {
                Block::Image(image) => found.push(image),
                Block::Quote(blocks) | Block::Aligned(_, blocks) | Block::Row(blocks) => collect(blocks, found),
                Block::Grid(grid) => grid.rows.iter().flatten().for_each(|cell| collect(cell, found)),
                Block::List(list) => list.items.iter().for_each(|item| collect(&item.blocks, found)),
                _ => {}
            }
        }
    }
    let mut found = Vec::new();
    collect(blocks, &mut found);
    found
}

/// An image that stands by itself.
#[derive(Debug)]
pub struct Image {
    /// The path of a file, or an address on the web.
    pub source: Arc<str>,
    pub alt: Arc<str>,
    /// Set when the server knows it, which it says before the image itself is here.
    pub size: OnceLock<Dimensions>,
    /// The size that the text asks for, in pixels.
    pub width: Option<f32>,
    pub height: Option<f32>,
    /// Where a click leads.
    pub link: Option<Link>,
}

impl Image {
    fn new(url: &str, alt: &str, Attributes { width, height, .. }: Attributes) -> Self {
        let source = if is_web(url) { url.into() } else { image_path(url).into() };
        Self { source, alt: alt.into(), size: OnceLock::new(), width, height, link: None }
    }
}

/// Space above and below a block, in pixels. Neighbours share the larger one.
type Margins = (f32, f32);

const BLOCK_MARGIN: f32 = 10.4;
const ITEM_GAP: f32 = 4.0;

impl Block {
    /// Lists and quotes also keep the distance that their first and last blocks ask for.
    fn margins(&self) -> Margins {
        let around = |first: Option<Margins>, last: Option<Margins>| {
            (first.map_or(0.0, |first| first.0).max(BLOCK_MARGIN), last.map_or(0.0, |last| last.1).max(BLOCK_MARGIN))
        };
        match self {
            Self::Heading(..) => (20.0, 8.0),
            Self::Rule => (0.0, 0.0),
            Self::List(list) => around(
                list.items.first().map(|item| list.margins_of(item)),
                list.items.last().map(|item| list.margins_of(item)),
            ),
            Self::Quote(blocks) => {
                around(blocks.first().map(|block| block.margins()), blocks.last().map(|block| block.margins()))
            }
            Self::Aligned(_, blocks) => (
                blocks.first().map_or(0.0, |block| block.margins().0),
                blocks.last().map_or(0.0, |block| block.margins().1),
            ),
            _ => (BLOCK_MARGIN, BLOCK_MARGIN),
        }
    }

    /// Space between this block and the one after it, in pixels.
    pub fn gap_to(&self, next: &Block) -> f32 {
        self.margins().1.max(next.margins().0)
    }
}

impl List {
    /// The text of a tight list's items is not a paragraph and keeps no distance.
    fn margins_in_item(&self, block: &Block) -> Margins {
        if self.loose || !matches!(block, Block::Paragraph(_)) { block.margins() } else { (0.0, 0.0) }
    }

    fn margins_of(&self, item: &ListItem) -> Margins {
        let first = item.blocks.first().map_or(0.0, |block| self.margins_in_item(block).0);
        (first, item.blocks.last().map_or(0.0, |block| self.margins_in_item(block).1))
    }

    /// Space between two items that follow each other, in pixels.
    pub fn gap_between(&self, item: &ListItem, next: &ListItem) -> f32 {
        self.margins_of(item).1.max(self.margins_of(next).0).max(ITEM_GAP)
    }

    /// Space between two blocks of an item, in pixels.
    pub fn gap_in_item(&self, block: &Block, next: &Block) -> f32 {
        self.margins_in_item(block).1.max(self.margins_in_item(next).0)
    }
}

/// Text with styles, links and small icons in it.
#[derive(Debug, Default)]
pub struct RichText {
    pub text: Arc<str>,
    /// Covers the text in order.
    pub spans: Vec<Span>,
    pub links: Vec<Link>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub end: usize,
    pub style: Style,
    /// Stands in front of the span.
    pub icon: Option<InlineIcon>,
    /// Index of the link the span belongs to.
    pub link: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub strike: bool,
    pub kind: SpanKind,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SpanKind {
    #[default]
    Text,
    Code,
    Link,
    /// A local file. Its name does not wrap.
    File,
    /// Something attached to the prompt. Its name does not wrap.
    Attachment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InlineIcon {
    GitHub,
    Globe,
    File,
    Image,
    /// Another thread.
    Thread,
    Attachment,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub url: Arc<str>,
    /// Whether the address opens in a browser.
    pub is_web: bool,
}

impl Link {
    /// Whether a click leads anywhere: to the web or to a file.
    pub fn opens(&self) -> bool {
        self.is_web || FileRef::in_link(&self.url).is_some()
    }
}

impl Document {
    /// `previous` is an earlier version of the same text. Its finished blocks are reused while text
    /// is only added to the end.
    pub fn parse(source: &Arc<str>, flavor: Flavor, previous: Option<&Document>) -> Self {
        let continued = previous.filter(|previous| {
            previous.flavor == flavor && !previous.has_definitions && source.starts_with(&*previous.source)
        });
        if let Some(document) = continued.and_then(|previous| previous.extended(source)) {
            return document;
        }
        let mut used = Folders::default();
        let mut built = Builder::new(source, flavor, None, &used).document();
        let needed = folders(built.files.iter().map(|path| &**path));
        if !needed.is_empty() {
            used = needed;
            built = Builder::new(source, flavor, None, &used).document();
        }
        Self {
            blocks: built.blocks,
            source: source.clone(),
            flavor,
            open: built.open,
            has_definitions: built.has_definitions,
            files: built.files,
            folders: used,
        }
    }

    /// A text from a pull request. Paths in it are not on this computer, so they are no links.
    pub fn from_forge(source: &Arc<str>, forge: &Forge) -> Self {
        let folders = Folders::default();
        let built = Builder::new(source, Flavor::Reply, Some(forge), &folders).document();
        Self {
            blocks: built.blocks,
            source: source.clone(),
            flavor: Flavor::Reply,
            open: built.open,
            has_definitions: built.has_definitions,
            files: built.files,
            folders,
        }
    }

    pub fn source(&self) -> &Arc<str> {
        &self.source
    }

    /// Passes on what the server knows about the images in the text.
    pub fn set_image_sizes(&self, sizes: &FxHashMap<Arc<str>, Dimensions>) {
        if sizes.is_empty() {
            return;
        }
        for image in images(&self.blocks) {
            let size = sizes.get(&image.source).filter(|size| size.width > 0.0 && size.height > 0.0);
            size.inspect(|size| _ = image.size.set(**size));
        }
    }

    /// The beginning as one line of plain text.
    pub fn preview(&self) -> String {
        preview(&self.source)
    }

    /// Reads only what follows the finished blocks. `None` when that is not enough.
    fn extended(&self, source: &Arc<str>) -> Option<Self> {
        let (offset, kept) = self.open[0];
        let mut tail = Builder::new(&source[offset..], self.flavor, None, &self.folders).document();
        let mut files = self.files.clone();
        files.extend(tail.files);
        // A new file can need the folder shown of one that was named before.
        if tail.has_definitions || folders(files.iter().map(|path| &**path)) != self.folders {
            return None;
        }
        let old = &self.blocks[kept..];
        // The first block is finished when the second one still starts where it did.
        let finished = match (self.open[1], tail.second) {
            ((start, index), Some(second)) if start == offset + second.0 && index == kept + second.1 => second.1,
            _ => 0,
        };
        tail.blocks[..finished].clone_from_slice(&old[..finished]);
        // Code keeps the colours it already has while more is written.
        if let (Some(Block::Code(old)), Some(block)) =
            (old.get(finished).map(|block| &**block), tail.blocks.get_mut(finished))
            && let Some(Block::Code(new)) = Arc::get_mut(block)
            && old.language == new.language
            && old.code.rfind('\n').is_none_or(|end| new.code.starts_with(&old.code[..=end]))
        {
            new.highlight = Highlight::after(&old.highlight);
        }
        let mut blocks = self.blocks[..kept].to_vec();
        blocks.append(&mut tail.blocks);
        Some(Self {
            blocks,
            source: source.clone(),
            flavor: self.flavor,
            open: tail.open.map(|(start, index)| (offset + start, kept + index)),
            has_definitions: false,
            files,
            folders: self.folders.clone(),
        })
    }
}

struct Built {
    blocks: Vec<Arc<Block>>,
    open: [(usize, usize); 2],
    /// Where the second block starts.
    second: Option<(usize, usize)>,
    has_definitions: bool,
    files: FxHashSet<Box<str>>,
}

struct Builder<'a> {
    source: &'a str,
    steps: Peekable<Steps<'a>>,
    /// What HTML says about the event that was read last.
    attributes: Attributes,
    flavor: Flavor,
    /// The host of a pull request, for its texts.
    forge: Option<&'a Forge>,
    folders: &'a Folders,
    files: FxHashSet<Box<str>>,
    has_definitions: bool,
    /// The checkbox of the list item that is being read.
    checked: Option<bool>,
}

impl<'a> Builder<'a> {
    fn new(source: &'a str, flavor: Flavor, forge: Option<&'a Forge>, folders: &'a Folders) -> Self {
        let parser = Parser::new_ext(source, EXTENSIONS);
        let has_definitions = parser.reference_definitions().iter().next().is_some();
        Self {
            source,
            steps: Steps::new(parser, flavor == Flavor::Prompt).peekable(),
            attributes: Attributes::default(),
            flavor,
            forge,
            folders,
            files: FxHashSet::default(),
            has_definitions,
            checked: None,
        }
    }

    fn document(mut self) -> Built {
        let mut blocks = Vec::new();
        let mut open = [(0, 0); 2];
        let mut second = None;
        let mut is_first = true;
        while let Some(Step { range, .. }) = self.steps.peek() {
            let start = (range.start, blocks.len());
            // Nobody can start to read in the middle of a block of HTML.
            if is_first || start.0 > open[1].0 {
                if !is_first {
                    second = second.or(Some(start));
                }
                open = [open[1], start];
            }
            is_first = false;
            self.block(&mut blocks);
        }
        Built { blocks, open, second, has_definitions: self.has_definitions, files: self.files }
    }

    fn next(&mut self) -> Option<Event<'a>> {
        let step = self.steps.next()?;
        self.attributes = step.attributes;
        Some(step.event)
    }

    fn peek(&mut self) -> Option<&Event<'a>> {
        self.steps.peek().map(|step| &step.event)
    }

    /// Reads blocks up to and including the end of their container.
    fn children(&mut self) -> Vec<Arc<Block>> {
        let mut blocks = Vec::new();
        while let Some(event) = self.peek() {
            if matches!(event, Event::End(_)) {
                self.next();
                break;
            }
            self.block(&mut blocks);
        }
        blocks
    }

    fn block(&mut self, blocks: &mut Vec<Arc<Block>>) {
        let align = self.steps.peek().and_then(|step| step.attributes.align);
        let first = blocks.len();
        self.read_block(blocks);
        if let Some(align) = align {
            for block in &mut blocks[first..] {
                // What is inside knows better.
                if !matches!(**block, Block::Aligned(..)) {
                    *block = Arc::new(Block::Aligned(align, vec![block.clone()]));
                }
            }
        }
    }

    fn read_block(&mut self, blocks: &mut Vec<Arc<Block>>) {
        let Some(Step { event, range, .. }) = self.steps.peek() else {
            return;
        };
        let range = range.clone();
        let tag = match event {
            Event::Rule => {
                self.next();
                blocks.push(Arc::new(Block::Rule));
                return;
            }
            Event::Html(_) => {
                self.html(blocks);
                return;
            }
            Event::End(_) => {
                self.next();
                return;
            }
            Event::Start(tag) if is_block(tag) => tag.clone(),
            // A tight list item holds text without a paragraph around it.
            _ => {
                let texts = self.inlines(false);
                push_paragraphs(blocks, texts, Block::Paragraph);
                return;
            }
        };
        self.next();
        match tag {
            Tag::Paragraph => {
                let texts = self.inlines(true);
                push_paragraphs(blocks, texts, Block::Paragraph);
            }
            Tag::Heading { level, .. } => {
                let texts = self.inlines(true);
                push_paragraphs(blocks, texts, |text| Block::Heading(level as u8, text));
            }
            Tag::BlockQuote(_) => {
                let children = self.children();
                blocks.push(Arc::new(Block::Quote(children)));
            }
            Tag::CodeBlock(kind) => {
                let mut code = String::new();
                while let Some(event) = self.next() {
                    match event {
                        Event::Text(text) => code.push_str(&text),
                        Event::End(_) => break,
                        _ => {}
                    }
                }
                if code.ends_with('\n') {
                    code.pop();
                }
                let info = if let CodeBlockKind::Fenced(info) = &kind { &**info } else { "" };
                let language = info.split([' ', ',', '{']).next().unwrap_or_default();
                let title = code_title(info).map(Arc::from);
                blocks.push(Arc::new(Block::Code(CodeBlock { title, ..CodeBlock::new(language, &code) })));
            }
            Tag::List(start) => {
                let mut list = List { start, loose: false, items: Vec::new() };
                while let Some(event) = self.next() {
                    if !matches!(event, Event::Start(Tag::Item)) {
                        break;
                    }
                    self.checked = None;
                    list.loose |= matches!(self.peek(), Some(Event::Start(Tag::Paragraph)));
                    if let Some(&Event::TaskListMarker(checked)) = self.peek() {
                        self.checked = Some(checked);
                        self.next();
                    }
                    let blocks = self.children();
                    list.items.push(ListItem { checked: self.checked.take(), blocks });
                }
                blocks.push(Arc::new(Block::List(list)));
            }
            Tag::Table(alignments) => {
                let table = self.table(alignments, range);
                blocks.push(Arc::new(table));
            }
            Tag::HtmlBlock if self.flavor == Flavor::Prompt => {
                self.html(blocks);
                self.steps.next_if(|step| matches!(step.event, Event::End(TagEnd::HtmlBlock)));
            }
            _ => {
                let children = self.children();
                blocks.extend(children);
            }
        }
    }

    fn table(&mut self, mut alignments: Vec<Alignment>, range: Range<usize>) -> Block {
        let mut rows: Vec<Vec<Vec<Inline>>> = Vec::new();
        while let Some(event) = self.next() {
            match event {
                Event::Start(Tag::TableHead | Tag::TableRow) => rows.push(Vec::new()),
                Event::Start(Tag::TableCell) => {
                    if let (Some(align), Some(row)) = (self.attributes.align, rows.last())
                        && row.len() >= alignments.len()
                    {
                        alignments.resize(row.len(), Alignment::None);
                        alignments.push(align);
                    }
                    let cell = self.inlines(true);
                    if let Some(row) = rows.last_mut() {
                        row.push(cell);
                    }
                }
                Event::End(TagEnd::Table) => break,
                _ => {}
            }
        }
        let has_image = rows.iter().flatten().flatten().any(|inline| matches!(inline, Inline::Image(_)));
        if has_image {
            let cell = |inlines| {
                let mut blocks = Vec::new();
                push_paragraphs(&mut blocks, inlines, Block::Paragraph);
                blocks
            };
            let rows = rows.into_iter().map(|row| row.into_iter().map(cell).collect()).collect();
            return Block::Grid(Grid { rows });
        }
        // Without images, a cell has one text at most.
        let text = |cell: Vec<Inline>| {
            let text = cell.into_iter().find_map(|inline| match inline {
                Inline::Text(text) => Some(text),
                _ => None,
            });
            text.unwrap_or_default()
        };
        let rows = rows.into_iter().map(|row| row.into_iter().map(text).collect()).collect();
        Block::Table(Table { alignments, rows, source: self.source[range].trim_end().into() })
    }

    /// Reads a run of HTML in a prompt, which shows its tags.
    fn html(&mut self, blocks: &mut Vec<Arc<Block>>) {
        let mut html = String::new();
        while let Some(Step { event: Event::Html(text) | Event::Text(text), .. }) =
            self.steps.next_if(|step| matches!(step.event, Event::Html(_) | Event::Text(_)))
        {
            html.push_str(&text);
        }
        let mut lines = TextBuilder::default();
        let text = html.trim();
        if !text.is_empty() {
            lines.push_linked(text, Style::default());
            blocks.push(Arc::new(Block::Paragraph(lines.finish())));
        }
    }

    /// Reads text with its styles, split where an image stands. With `is_delimited`, up to and
    /// including the end of the element, or else up to the next block.
    fn inlines(&mut self, is_delimited: bool) -> Vec<Inline> {
        let mut out = Vec::new();
        let mut text = TextBuilder::default();
        let mut style = Style::default();
        let mut styles: Vec<Style> = Vec::new();
        loop {
            let at_end = match self.peek() {
                None => true,
                Some(Event::End(_)) => styles.is_empty(),
                Some(Event::Start(tag)) => is_block(tag),
                Some(Event::Rule) => true,
                Some(Event::Html(_)) => !is_delimited,
                _ => false,
            };
            if at_end {
                if is_delimited {
                    self.next();
                }
                break;
            }
            let Some(event) = self.next() else { break };
            match event {
                // What follows an image starts a line.
                Event::Text(content) if text.text.is_empty() && !out.is_empty() => {
                    self.words(content.trim_start(), style, &mut text);
                }
                Event::HardBreak if text.text.is_empty() && !out.is_empty() => out.push(Inline::Break),
                Event::SoftBreak if text.text.is_empty() && !out.is_empty() => {}
                Event::Text(content) => self.words(&content, style, &mut text),
                Event::Code(code) => self.inline_code(&code, style, &mut text),
                Event::SoftBreak if !self.keeps_lines() => text.push(" ", style),
                Event::SoftBreak | Event::HardBreak => text.push("\n", style),
                // Only prompts still have tags.
                Event::InlineHtml(html) | Event::Html(html) => {
                    let tag = html.trim_matches(['<', '>', '/', ' ']);
                    text.push(if tag.eq_ignore_ascii_case("br") { "\n" } else { &html }, style);
                }
                Event::TaskListMarker(checked) => self.checked = Some(checked),
                Event::Start(Tag::Link { dest_url, .. }) => {
                    let images = self.link(&dest_url, style, &mut text);
                    if !images.is_empty() {
                        flush(&mut text, &mut out);
                        out.extend(images.into_iter().map(Inline::Image));
                    }
                }
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let size = self.attributes;
                    let alt = self.image_label();
                    if let Some(reference) = AttachmentRef::parse(&dest_url) {
                        text.push_chip(&alt, reference.icon());
                        continue;
                    }
                    // Prompts show what was typed.
                    if is_web(&dest_url) && self.flavor == Flavor::Prompt {
                        let link = text.add_link(&dest_url, true);
                        let label = if alt.is_empty() { &*dest_url } else { &*alt };
                        text.push_span(
                            label,
                            Style { kind: SpanKind::Link, ..style },
                            Some(InlineIcon::Image),
                            Some(link),
                        );
                        continue;
                    }
                    flush(&mut text, &mut out);
                    out.push(Inline::Image(Image::new(&dest_url, &alt, size)));
                }
                Event::Start(tag) => {
                    styles.push(style);
                    match tag {
                        Tag::Strong => style.bold = true,
                        Tag::Emphasis => style.italic = true,
                        Tag::Strikethrough => style.strike = true,
                        _ => {}
                    }
                }
                Event::End(_) => style = styles.pop().unwrap_or_default(),
                _ => {}
            }
        }
        flush(&mut text, &mut out);
        out
    }

    fn keeps_lines(&self) -> bool {
        self.forge.map_or(self.flavor != Flavor::Reply, |forge| forge.keeps_lines)
    }

    /// Reads plain text that may have links in it.
    fn words(&mut self, first: &str, style: Style, text: &mut TextBuilder) {
        let Some(forge) = self.forge else { return text.push_linked(first, style) };
        // The parser cuts text where a sign could have meant something.
        let mut whole = first.to_owned();
        while let Some(Step { event: Event::Text(more), .. }) =
            self.steps.next_if(|step| matches!(step.event, Event::Text(_)))
        {
            whole.push_str(&more);
        }
        text.push_referenced(&forge.with_emoji(&whole), style, forge);
    }

    fn image_label(&mut self) -> String {
        let mut label = String::new();
        let mut depth = 1;
        while let Some(event) = self.next() {
            match event {
                Event::Text(text) | Event::Code(text) => label.push_str(&text),
                Event::SoftBreak | Event::HardBreak => label.push(' '),
                Event::Start(_) => depth += 1,
                Event::End(_) => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                _ => {}
            }
        }
        label
    }

    fn inline_code(&mut self, code: &str, style: Style, text: &mut TextBuilder) {
        match FileRef::in_code(code).filter(|_| self.forge.is_none()) {
            Some(file) => self.file_chip(&file, code, style, text),
            None => text.push(code, Style { kind: SpanKind::Code, ..style }),
        }
    }

    fn file_chip(&mut self, file: &FileRef, url: &str, style: Style, text: &mut TextBuilder) {
        let path = file.path.trim_end_matches('/');
        self.files.insert(path.into());
        let link = text.add_link(url, false);
        let label = file.label(self.folders.get(path).map(|folder| &**folder));
        text.push_span(&label, Style { kind: SpanKind::File, ..style }, Some(InlineIcon::File), Some(link));
    }

    /// Reads a link up to its end. Returns the images that it goes around.
    fn link(&mut self, url: &str, outer: Style, text: &mut TextBuilder) -> Vec<Image> {
        let mut images = Vec::new();
        let mut label = TextBuilder::default();
        let mut style = outer;
        let mut styles = Vec::new();
        while let Some(event) = self.next() {
            match event {
                Event::Text(content) => match self.forge {
                    Some(forge) => label.push(&forge.with_emoji(&content), style),
                    None => label.push(&content, style),
                },
                Event::Code(code) => label.push(&code, Style { kind: SpanKind::Code, ..style }),
                Event::SoftBreak | Event::HardBreak => label.push(" ", style),
                Event::Start(Tag::Image { dest_url, .. }) => {
                    let size = self.attributes;
                    let alt = self.image_label();
                    let is_named = is_web(&dest_url) && self.flavor == Flavor::Prompt;
                    if is_named || AttachmentRef::parse(&dest_url).is_some() {
                        label.push(&alt, style);
                    } else {
                        let link = Some(Link { url: url.into(), is_web: is_web(url) });
                        images.push(Image { link, ..Image::new(&dest_url, &alt, size) });
                    }
                }
                Event::Start(tag) => {
                    styles.push(style);
                    match tag {
                        Tag::Strong => style.bold = true,
                        Tag::Emphasis => style.italic = true,
                        Tag::Strikethrough => style.strike = true,
                        _ => {}
                    }
                }
                Event::End(TagEnd::Link) => break,
                Event::End(_) => style = styles.pop().unwrap_or(outer),
                _ => {}
            }
        }
        if label.text.trim().is_empty() && !images.is_empty() {
            return images;
        }
        if let Some(reference) = AttachmentRef::parse(url) {
            text.push_chip(&label.text, reference.icon());
            return images;
        }
        let file = FileRef::in_link(url);
        if let Some(file) = file.as_ref().filter(|file| self.forge.is_none() && file.is_named_by(&label.text)) {
            self.file_chip(file, url, outer, text);
            return images;
        }
        if label.text.trim().is_empty() {
            return images;
        }
        let link = (self.forge.is_none() || file.is_none()).then(|| text.add_link(url, is_web(url)));
        let mut icon = link_icon(url).filter(|_| file.is_none());
        let mut start = 0;
        for span in &label.spans {
            let style = match span.style.kind {
                SpanKind::Code => span.style,
                _ if link.is_none() => span.style,
                _ => Style { kind: SpanKind::Link, ..span.style },
            };
            text.push_span(&label.text[start..span.end], style, icon.take(), link);
            start = span.end;
        }
        images
    }
}

enum Inline {
    Text(RichText),
    Image(Image),
    /// The next image starts a line.
    Break,
}

/// Ends the text in front of an image.
fn flush(text: &mut TextBuilder, out: &mut Vec<Inline>) {
    let text = std::mem::take(text);
    if !text.text.trim().is_empty() {
        out.push(Inline::Text(text.finish()));
    }
}

fn push_paragraphs(blocks: &mut Vec<Arc<Block>>, inlines: Vec<Inline>, wrap: impl Fn(RichText) -> Block) {
    let mut row = Vec::new();
    let end_row = |row: &mut Vec<Arc<Block>>, blocks: &mut Vec<Arc<Block>>| match row.len() {
        0 | 1 => blocks.append(row),
        _ => blocks.push(Arc::new(Block::Row(std::mem::take(row)))),
    };
    for inline in inlines {
        match inline {
            Inline::Image(image) => row.push(Arc::new(Block::Image(image))),
            Inline::Text(text) => {
                end_row(&mut row, blocks);
                blocks.push(Arc::new(wrap(text)));
            }
            Inline::Break => end_row(&mut row, blocks),
        }
    }
    end_row(&mut row, blocks);
}

fn is_block(tag: &Tag) -> bool {
    !matches!(
        tag,
        Tag::Emphasis
            | Tag::Strong
            | Tag::Strikethrough
            | Tag::Link { .. }
            | Tag::Image { .. }
            | Tag::Superscript
            | Tag::Subscript
    )
}

/// `t3-context://v1/image/<id>` in a prompt refers to something attached to it.
struct AttachmentRef<'a> {
    kind: &'a str,
}

impl<'a> AttachmentRef<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let (kind, _) = url.strip_prefix("t3-context://v1/")?.split_once('/')?;
        Some(Self { kind })
    }

    fn icon(&self) -> InlineIcon {
        match self.kind {
            "image" => InlineIcon::Image,
            "thread" => InlineIcon::Thread,
            _ => InlineIcon::Attachment,
        }
    }
}

fn is_web(url: &str) -> bool {
    let has_scheme = |scheme: &str| url.get(..scheme.len()).is_some_and(|start| start.eq_ignore_ascii_case(scheme));
    has_scheme("https://") || has_scheme("http://")
}

/// The path that an image's address stands for on the server.
fn image_path(url: &str) -> String {
    let is_file = url.get(..5).is_some_and(|scheme| scheme.eq_ignore_ascii_case("file:"));
    let path = if is_file { url[5..].strip_prefix("//").unwrap_or(&url[5..]) } else { url };
    match path.find(['?', '#']) {
        Some(end) => decode(&path[..end]),
        None => decode(path),
    }
}

fn link_icon(url: &str) -> Option<InlineIcon> {
    if !is_web(url) {
        return None;
    }
    let host = url.split_once("://")?.1.split(['/', '?', '#']).next()?.rsplit('@').next()?;
    let is_github = host.eq_ignore_ascii_case("github.com") || host.eq_ignore_ascii_case("www.github.com");
    Some(if is_github { InlineIcon::GitHub } else { InlineIcon::Globe })
}

#[derive(Default)]
struct TextBuilder {
    text: String,
    spans: Vec<Span>,
    links: Vec<Link>,
}

impl TextBuilder {
    fn finish(self) -> RichText {
        let mut text = self.text;
        let mut spans = self.spans;
        text.truncate(text.trim_end().len());
        while spans.len() > 1 && spans[spans.len() - 2].end >= text.len() {
            spans.pop();
        }
        if let Some(last) = spans.last_mut() {
            last.end = text.len();
        }
        RichText { text: text.into(), spans, links: self.links }
    }

    fn add_link(&mut self, url: &str, is_web: bool) -> u32 {
        self.links.push(Link { url: url.into(), is_web });
        self.links.len() as u32 - 1
    }

    fn push(&mut self, text: &str, style: Style) {
        self.push_span(text, style, None, None);
    }

    fn push_chip(&mut self, label: &str, icon: InlineIcon) {
        self.push_span(label, Style { kind: SpanKind::Attachment, ..Style::default() }, Some(icon), None);
    }

    fn push_span(&mut self, text: &str, style: Style, icon: Option<InlineIcon>, link: Option<u32>) {
        if text.is_empty() && icon.is_none() {
            return;
        }
        self.text.push_str(text);
        let end = self.text.len();
        match self.spans.last_mut() {
            Some(last) if icon.is_none() && last.style == style && last.link == link => last.end = end,
            _ => self.spans.push(Span { end, style, icon, link }),
        }
    }

    /// Adds text, with the web addresses in it as links.
    fn push_linked(&mut self, text: &str, style: Style) {
        self.push_with_addresses(text, style, |this, words| this.push(words, style));
    }

    /// Adds text, with the web addresses in it and what the host knows as links.
    fn push_referenced(&mut self, text: &str, style: Style, forge: &Forge) {
        self.push_with_addresses(text, style, |this, words| {
            let mut rest = 0;
            for found in forge.references(words) {
                this.push(&words[rest..found.range.start], style);
                let link = this.add_link(&found.url, true);
                this.push_span(&found.label, Style { kind: SpanKind::Link, ..style }, None, Some(link));
                rest = found.range.end;
            }
            this.push(&words[rest..], style);
        });
    }

    /// Adds web addresses as links, and lets `push` add what is between them.
    fn push_with_addresses(&mut self, text: &str, style: Style, push: impl Fn(&mut Self, &str)) {
        let mut rest = 0;
        while let Some(address) = find_address(text, rest) {
            push(self, &text[rest..address.start]);
            let label = &text[address.clone()];
            let url = if is_web(label) { label.to_owned() } else { format!("https://{label}") };
            let link = self.add_link(&url, true);
            self.push_span(label, Style { kind: SpanKind::Link, ..style }, link_icon(&url), Some(link));
            rest = address.end;
        }
        push(self, &text[rest..]);
    }
}

/// Finds a bare web address, by GitHub's rules for what belongs to it.
fn find_address(text: &str, from: usize) -> Option<Range<usize>> {
    let mut search = from;
    loop {
        let found = ["https://", "http://", "www."]
            .iter()
            .filter_map(|prefix| text[search..].find(prefix).map(|index| (search + index, prefix.len())));
        let (start, prefix) = found.min()?;
        search = start + prefix;
        if text[..start].ends_with(|c: char| c.is_alphanumeric()) {
            continue;
        }
        let end = text[start..].find(|c: char| c.is_whitespace() || c == '<').map_or(text.len(), |end| start + end);
        let mut address = &text[start..end];
        loop {
            let trimmed = address.trim_end_matches(['?', '!', '.', ',', ':', ';', '*', '_', '~', '\'', '"', '`']);
            let unbalanced = trimmed.ends_with(')') && trimmed.matches(')').count() > trimmed.matches('(').count();
            let trimmed = if unbalanced { &trimmed[..trimmed.len() - 1] } else { trimmed };
            if trimmed.len() == address.len() {
                break;
            }
            address = trimmed;
        }
        let host = address.get(prefix..).unwrap_or_default().split(['/', '?', '#']).next().unwrap_or_default();
        let is_local = prefix > 4 && (host.starts_with("localhost") || host.starts_with('['));
        if (host.contains('.') && !host.starts_with('.')) || is_local {
            return Some(start..start + address.len());
        }
    }
}

impl RichText {
    /// Text without any styles, as it is. Prompts are written in it, where a space at the end has to
    /// show right away.
    pub fn plain(text: &str) -> Self {
        let mut builder = TextBuilder::default();
        builder.push(text, Style::default());
        Self { text: builder.text.into(), spans: builder.spans, links: builder.links }
    }

    /// Where a span leads, or nothing.
    pub fn url(&self, span: &Span) -> &str {
        span.link.map_or("", |link| &self.links[link as usize].url)
    }
}

/// The text without markers, on one line, up to the end of its first sentence.
fn first_sentence(markdown: &str) -> String {
    let mut text = String::new();
    let mut searched = 0;
    for event in Parser::new(markdown) {
        match event {
            Event::Text(content) | Event::Code(content) => text.push_str(&content),
            Event::SoftBreak | Event::HardBreak | Event::End(TagEnd::Paragraph | TagEnd::Item | TagEnd::Heading(_))
                if !text.ends_with(' ') && !text.is_empty() =>
            {
                text.push(' ');
            }
            _ => {}
        }
        if let Some(end) = sentence_end(&text, searched) {
            text.truncate(end);
            break;
        }
        searched = text.floor_char_boundary(text.len().saturating_sub(8));
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn sentence_end(text: &str, from: usize) -> Option<usize> {
    let mut chars = text[from..].char_indices().peekable();
    while let Some((index, mark)) = chars.next() {
        let is_full_width = matches!(mark, '。' | '！' | '？');
        if !is_full_width && !matches!(mark, '.' | '?' | '!') {
            continue;
        }
        let mut end = from + index + mark.len_utf8();
        if let Some((_, quote)) = chars.next_if(|(_, c)| matches!(c, '"' | '\'' | '”' | '’' | ')' | '）' | '」' | '』'))
        {
            end += quote.len_utf8();
        }
        if is_full_width || text[end..].starts_with(char::is_whitespace) {
            return Some(end);
        }
    }
    None
}

/// What a thought is about: its newest `**Heading**` when it starts with one, or else its first
/// sentence.
pub fn thought_line(markdown: &str) -> String {
    fn heading(line: &str) -> Option<&str> {
        let title = line.trim().strip_prefix("**")?.strip_suffix("**")?;
        (!title.is_empty() && !title.contains('*')).then_some(title)
    }
    let is_headed = markdown.trim_start().lines().next().is_some_and(|line| heading(line).is_some());
    if !is_headed {
        // Thoughts can be long, and what they are about stands at the start.
        return first_sentence(&markdown[..markdown.floor_char_boundary(2048)]);
    }
    let mut newest = "";
    let mut fence: Option<&str> = None;
    for line in markdown.trim_start().split_inclusive('\n') {
        let content = line.trim();
        let marker = ["```", "~~~"].into_iter().find(|marker| content.starts_with(marker));
        match (fence, marker) {
            (None, Some(marker)) => fence = Some(marker),
            (Some(open), Some(marker)) if open == marker => fence = None,
            // The last line may still grow, unless nothing else is there yet.
            (None, None) if line.ends_with('\n') || newest.is_empty() => newest = heading(content).unwrap_or(newest),
            _ => {}
        }
    }
    plain_text(newest)
}

/// The beginning of what Markdown says, in one line.
pub fn preview(markdown: &str) -> String {
    plain_text(&markdown[..markdown.floor_char_boundary(LONGEST_PREVIEW)])
}

/// What Markdown says, in one line without any markers.
pub fn plain_text(markdown: &str) -> String {
    let mut text = String::new();
    for event in Parser::new_ext(markdown, EXTENSIONS) {
        match event {
            Event::Text(content) | Event::Code(content) => text.push_str(&content),
            Event::TaskListMarker(checked) => text.push_str(if checked { "[x] " } else { "[ ] " }),
            Event::SoftBreak
            | Event::HardBreak
            | Event::End(
                TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock | TagEnd::TableCell,
            ) => {
                text.push(' ');
            }
            _ => {}
        }
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_can_name_its_file() {
        assert_eq!(code_title(r#"ts title="src/my app.ts" {1,3}"#), Some("src/my app.ts"));
        assert_eq!(code_title("rust filename=main.rs"), Some("main.rs"));
        assert_eq!(code_title("ts src/a.ts"), Some("src/a.ts"));
        assert_eq!(code_title("sh .env.local"), Some(".env.local"));
        assert_eq!(code_title("main.rs"), None);
        assert_eq!(code_title("ts subtitle=a"), None);
        assert_eq!(code_title("ts title=\"\" twoslash"), None);
        assert_eq!(code_title(""), None);
    }

    #[test]
    fn a_text_from_a_host_reads_as_it_does_there() {
        let forge = Forge::new("github", Some("https://github.com/acme/app"));
        let source: Arc<str> = "Fixes #12 :tada:\nsee [this](src/main.rs)".into();
        let there = outline(&Document::from_forge(&source, &forge).blocks);
        assert_eq!(there, "p(Fixes [#12] 🎉\nsee this)");
        let here = outline(&Document::parse(&source, Flavor::Reply, None).blocks);
        assert!(!here.contains("[#12]") && here.contains(":tada:"), "{here}");
    }

    /// Writes blocks down in a short form that shows their structure.
    fn outline(blocks: &[Arc<Block>]) -> String {
        let parts: Vec<String> = blocks
            .iter()
            .map(|block| match &**block {
                Block::Paragraph(text) => format!("p({})", styled(text)),
                Block::Heading(level, text) => format!("h{level}({})", styled(text)),
                Block::List(list) => {
                    let items: Vec<String> = list
                        .items
                        .iter()
                        .map(|item| {
                            let check = item.checked.map_or("", |checked| if checked { "[x]" } else { "[ ]" });
                            format!("{check}{}", outline(&item.blocks))
                        })
                        .collect();
                    let kind = list.start.map_or("ul".to_owned(), |start| format!("ol{start}"));
                    format!("{kind}{}({})", if list.loose { "~" } else { "" }, items.join("; "))
                }
                Block::Quote(blocks) => format!("q({})", outline(blocks)),
                Block::Code(code) => format!("code[{}]({})", code.language, code.code),
                Block::Table(table) => {
                    let rows: Vec<String> =
                        table.rows.iter().map(|row| row.iter().map(styled).collect::<Vec<_>>().join("|")).collect();
                    format!("table({})", rows.join(" / "))
                }
                Block::Image(image) => {
                    let size = match (image.width, image.height) {
                        (None, None) => String::new(),
                        (width, height) => {
                            let [width, height] =
                                [width, height].map(|side| side.map_or("?".into(), |side| side.to_string()));
                            format!(" {width}x{height}")
                        }
                    };
                    let link = image.link.as_ref().map_or(String::new(), |link| format!(" -> {}", link.url));
                    format!("img({}, {}{size}{link})", image.source, image.alt)
                }
                Block::Rule => "hr".into(),
                Block::Aligned(align, blocks) => format!("{align:?}[{}]", outline(blocks)),
                Block::Row(blocks) => format!("row({})", outline(blocks)),
                Block::Grid(grid) => {
                    let row =
                        |row: &Vec<Vec<Arc<Block>>>| row.iter().map(|cell| outline(cell)).collect::<Vec<_>>().join("|");
                    format!("grid({})", grid.rows.iter().map(row).collect::<Vec<_>>().join(" / "))
                }
            })
            .collect();
        parts.join(" ")
    }

    fn styled(text: &RichText) -> String {
        let mut out = String::new();
        let mut start = 0;
        for span in &text.spans {
            let mut part = text.text[start..span.end].to_owned();
            start = span.end;
            if let Some(icon) = span.icon {
                part = format!("<{icon:?}>{part}");
            }
            part = match span.style.kind {
                SpanKind::Text => part,
                SpanKind::Code => format!("`{part}`"),
                SpanKind::Link => format!("[{part}]"),
                SpanKind::File | SpanKind::Attachment => format!("{{{part}}}"),
            };
            for (applies, mark) in [(span.style.bold, "*"), (span.style.italic, "/"), (span.style.strike, "~")] {
                if applies {
                    part = format!("{mark}{part}{mark}");
                }
            }
            out.push_str(&part);
        }
        assert_eq!(start, text.text.len(), "spans cover the text");
        out
    }

    fn reply(text: &str) -> String {
        outline(&Document::parse(&text.into(), Flavor::Reply, None).blocks)
    }

    #[test]
    fn blocks() {
        assert_eq!(reply("# Title\n\na\nb  \nc"), "h1(Title) p(a b\nc)");
        assert_eq!(reply("- a\n- b\n  1. c\n  2. d"), "ul(p(a); p(b) ol1(p(c); p(d)))");
        assert_eq!(reply("3. a\n\n   more\n\n4. b"), "ol3~(p(a) p(more); p(b))");
        assert_eq!(reply("- [x] done\n- [ ] open"), "ul([x]p(done); [ ]p(open))");
        assert_eq!(reply("> a\n>\n> - b"), "q(p(a) ul(p(b)))");
        assert_eq!(reply("```rust,ignore\nfn a() {}\n\n```\n---"), "code[rust](fn a() {}\n) hr");
        assert_eq!(reply("```\na\n```"), "code[text](a)");
        assert_eq!(reply("|a|b|\n|-|:-:|\n|1|**2**<br>3|"), "table(a|b / 1|*2*\n3)");
        assert_eq!(reply("a ![alt](x.png) b"), "p(a) img(x.png, alt) p(b)");
        assert_eq!(reply("<details>\n<summary>More</summary>\ntext\n</details>"), "p(*More*) p(text)");
    }

    /// How a README often starts.
    #[test]
    fn html_shows_what_it_means() {
        let logo = "<p align=\"center\">\n  <a href=\"https://x.y\">\n    <img src=\"./a/logo.svg\" width=\"128\" height=\"96px\" alt=\"Logo\" />\n  </a>\n</p>\n\n<h1 align=\"center\">Title</h1>";
        assert_eq!(reply(logo), "Center[img(./a/logo.svg, Logo 128x96 -> https://x.y)] Center[h1(Title)]");
        assert_eq!(
            reply(
                "<p align=\"center\"><a href=\"https://x.y\">Sky</a> for\n  <b>all</b> &amp; <a href=\"./b\">more</a></p>"
            ),
            "Center[p([<Globe>Sky] for *all* & [more])]"
        );
        // Markdown in an element, which ends the paragraph that it stands in.
        let inside = "<div align=\"center\">\n\n# A\n\n<p align=\"right\">b</p>\n\n- c\n\n</div>\n\nd";
        assert_eq!(reply(inside), "Center[h1(A)] Right[p(b)] Center[ul(p(c))] p(d)");
        assert_eq!(reply("<center>\n\n**a** b</center>\n\nc"), "Center[p(*a* b)] p(c)");
        assert_eq!(reply("<p align=\"center\">\n\na\n\n</p>"), "p(a)");
        assert_eq!(reply("a <kbd>Ctrl</kbd> <i>b <b>c</i> d</b><!-- e --> <x>f</x>"), "p(a `Ctrl` /b //*c*/* d* f)");
        assert_eq!(reply("<ul><li>a<li><p>b</p></ul>\n<ol start=3>\n<li>c</li></ol>"), "ul~(p(a); p(b)) ol3(p(c))");
        assert_eq!(
            reply(
                "<table><tr><th>a<th align=right>b</tr>\n<tr><td><b>1</b><br>2</td><td><p>3</p><p>4</p></td></tr></table>"
            ),
            "table(a|b / *1*\n2|3\n4)"
        );
        assert_eq!(reply("<pre><code class=\"language-sh\">a &lt;b\n  c</code></pre>"), "code[sh](a <b\n  c)");
        assert_eq!(reply("<blockquote>a<hr>b</blockquote><script>x</script>"), "q(p(a) hr p(b))");
        assert_eq!(reply("[![a](b.png)](c.md)"), "img(b.png, a -> c.md)");
        assert_eq!(reply("[![a](https://x.y/b.svg)](https://x.y)"), "img(https://x.y/b.svg, a -> https://x.y)");
    }

    #[test]
    fn inline_styles() {
        assert_eq!(reply("**a *b*** ~~c~~ `d`"), "p(*a */*b*/ ~c~ `d`)");
        assert_eq!(reply("**`x`**"), "p(*`x`*)");
        assert_eq!(reply("[a **b**](https://x.y)"), "p(<Globe>[a ]*[b]*)".replace("<Globe>[a ]", "[<Globe>a ]"));
        assert_eq!(reply("[repo](https://github.com/a/b)."), "p([<GitHub>repo].)");
        assert_eq!(reply("[docs](docs/a.md) [a.md](docs/a.md)"), "p([docs] {<File>a.md})");
        assert_eq!(reply("see `src/a.rs:3` and `a.rs`"), "p(see {<File>a.rs · L3} and `a.rs`)");
        assert_eq!(reply("`x/mod.rs` `y/mod.rs`"), "p({<File>mod.rs · x} {<File>mod.rs · y})");
    }

    #[test]
    fn bare_addresses() {
        assert_eq!(reply("(see https://a.b/c_d(e).)"), "p((see [<Globe>https://a.b/c_d(e)].))");
        assert_eq!(
            reply("www.a.b, http://localhost:3000/x!"),
            "p([<Globe>www.a.b], [<Globe>http://localhost:3000/x]!)"
        );
        assert_eq!(reply("https:// and xhttps://a.b"), "p(https:// and xhttps://a.b)");
    }

    #[test]
    fn images_are_files_or_on_the_web() {
        assert_eq!(reply("![Shot](file:///tmp/my%20shot.png?v=2#top)"), "img(/tmp/my shot.png, Shot)");
        assert_eq!(
            reply("![Badge](https://x.y/b.svg) ![](https://x.y/c.svg)"),
            "row(img(https://x.y/b.svg, Badge) img(https://x.y/c.svg, ))"
        );
        assert_eq!(
            reply("Look: ![a](https://x.y/a?b=c%20d)\\\n![b](b.png)"),
            "p(Look:) img(https://x.y/a?b=c%20d, a) img(b.png, b)"
        );
        assert_eq!(reply("[![a](https://x.y/a.png)](https://z)"), "img(https://x.y/a.png, a -> https://z)");
        let document = Document::parse(&"![a](a.png) ![b](b.png)".into(), Flavor::Reply, None);
        let size = |width, height| Dimensions { width, height };
        document.set_image_sizes(&FxHashMap::from_iter([
            ("a.png".into(), size(30., 20.)),
            ("b.png".into(), size(0., 20.)),
        ]));
        let sizes: Vec<_> = images(&document.blocks).iter().map(|image| image.size.get().copied()).collect();
        assert_eq!(sizes, [Some(size(30., 20.)), None], "a size of nothing is not known");
    }

    #[test]
    fn tables_can_show_images() {
        let table = "| Before | After |\n| --- | --- |\n| ![a](https://x.y/a.png) | see ![b](b.png) |";
        assert_eq!(reply(table), "grid(p(Before)|p(After) / img(https://x.y/a.png, a)|p(see) img(b.png, b))");
        let document = Document::parse(&table.into(), Flavor::Reply, None);
        assert_eq!(images(&document.blocks).len(), 2);
    }

    #[test]
    fn images_are_found_wherever_they_stand() {
        let document =
            Document::parse(&"![a](a.png)\n\n- b\n\n  > ![c](c.png)\n\n![d](d.png)".into(), Flavor::Reply, None);
        let sources = images(&document.blocks).into_iter().map(|image| &*image.source);
        assert_eq!(sources.collect::<Vec<_>>(), ["a.png", "c.png", "d.png"]);
    }

    #[test]
    fn prompts_keep_what_was_typed() {
        let prompt = |text: &str| outline(&Document::parse(&text.into(), Flavor::Prompt, None).blocks);
        assert_eq!(prompt("a\nb <b>c</b>"), "p(a\nb <b>c</b>)");
        assert_eq!(prompt("see ![image.png](t3-context://v1/image/image_1) , ok"), "p(see {<Image>image.png} , ok)");
        assert_eq!(prompt("[CV.pdf](t3-context://v1/file/file_1)"), "p({<Attachment>CV.pdf})");
        assert_eq!(prompt("[Why](t3-context://v1/thread/thread_1)"), "p({<Thread>Why})");
    }

    #[test]
    fn growing_text_keeps_finished_blocks() {
        let html = "<p align=\"center\">\n  <img src=\"a.png\" width=\"9\">\n</p>\n<b>a</b>\n\nb <i>c\n\n<div>\n\n- d <b>e\n\n<p>f\n\ng</div>\n\nh\n\n</p><h1>i\n</h1>\nj\n\n<table><tr><td>\n\n**k**\n\n</table>\n\nl\n";
        let text = "# A\n\npara `x/mod.rs`\n\n- one\n- two\n\n```sh\nls\n```\n\nend `y/mod.rs` [a]\n\n|a|\n|-|\n|b|\n\n[a]: https://x.y\n";
        for text in [text, html] {
            let mut document: Option<Document> = None;
            for end in (0..=text.len()).filter(|end| text.is_char_boundary(*end)) {
                let source: Arc<str> = text[..end].into();
                let next = Document::parse(&source, Flavor::Reply, document.as_ref());
                let fresh = Document::parse(&source, Flavor::Reply, None);
                assert_eq!(outline(&next.blocks), outline(&fresh.blocks), "{source:?}");
                document = Some(next);
            }
        }
    }

    #[test]
    fn finished_blocks_stay_the_same_objects() {
        let first = Document::parse(&"a\n\nb\n\nc".into(), Flavor::Reply, None);
        let second = Document::parse(&"a\n\nb\n\nc d\n\ne".into(), Flavor::Reply, Some(&first));
        let same = |index: usize| Arc::ptr_eq(&first.blocks[index], &second.blocks[index]);
        assert_eq!([same(0), same(1), same(2)], [true, true, false]);
        let code = |text: &str, previous: Option<&Document>| Document::parse(&text.into(), Flavor::Reply, previous);
        let highlight = |document: &Document| match &**document.blocks.last().unwrap() {
            Block::Code(code) => {
                let was_continued = code.highlight.is_continued();
                code.highlight.compute(&code.language, &code.code);
                was_continued
            }
            _ => panic!(),
        };
        let first = code("x\n\n```sh\nls\n", None);
        assert!(!highlight(&first));
        assert!(highlight(&code("x\n\n```sh\nls\ncd", Some(&first))));
    }

    #[test]
    fn plain_text_keeps_spaces_at_its_end() {
        for text in ["", " ", "a ", "a b  ", "a\t"] {
            let rich = RichText::plain(text);
            assert_eq!(&*rich.text, text);
            assert_eq!(rich.spans.last().map_or(0, |span| span.end), text.len());
        }
    }

    #[test]
    fn thoughts_read_as_one_line() {
        assert_eq!(thought_line("I'll look at `a.rs`\nfirst. Then more."), "I'll look at a.rs first.");
        assert_eq!(thought_line("No end yet"), "No end yet");
        assert_eq!(thought_line("**Reading**\n\ntext\n\n**Writing the `x`**\n\nmore\n\n**Not"), "Writing the x");
        assert_eq!(thought_line("**Reading**"), "Reading");
        assert_eq!(thought_line("Version 1.2 is **out**! Yes"), "Version 1.2 is out!");
    }
}
