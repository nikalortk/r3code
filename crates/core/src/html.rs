//! HTML in Markdown, as the events that Markdown itself would have. Every start has its end, in
//! order, whatever the tags do.

use std::{borrow::Cow, collections::VecDeque, ops::Range};

use pulldown_cmark::{
    Alignment, CodeBlockKind, Event, HeadingLevel, LinkType, OffsetIter, Options, Parser, Tag, TagEnd,
    TextMergeWithOffset,
};

/// What HTML says about an element that Markdown has no words for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Attributes {
    pub align: Option<Alignment>,
    /// Of an image, in pixels.
    pub width: Option<f32>,
    pub height: Option<f32>,
}

pub struct Step<'a> {
    pub event: Event<'a>,
    /// For HTML, all of the block that it is in.
    pub range: Range<usize>,
    pub attributes: Attributes,
}

/// The events of a text. An element that only holds others is a `Tag::HtmlBlock`.
pub struct Steps<'a> {
    events: TextMergeWithOffset<'a, OffsetIter<'a>>,
    /// Tags are passed on as they are.
    keeps_tags: bool,
    ready: VecDeque<Step<'a>>,
    /// Where in the text the reader is.
    range: Range<usize>,
    blocks: Vec<Open>,
    formats: Vec<Format<'a>>,
    /// Elements that end inside of a Markdown paragraph that started in them.
    ending: Vec<String>,
    /// Whether another space would not show.
    after_space: bool,
    /// Whether the current text has anything in it, and whether its last line has.
    has_text: bool,
    has_line: bool,
}

/// What may be in a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Holds {
    Blocks,
    Text,
    /// Like `Text`, but the next block ends it.
    Paragraph,
    Items,
    Rows,
    Cells,
    /// A block where only text can be. It starts a new line there, and nothing else.
    Nothing,
}

struct Open {
    /// Empty for Markdown.
    name: String,
    holds: Holds,
    end: Option<TagEnd>,
    /// No tag asked for it.
    is_implied: bool,
    /// How many formats were there before it.
    formats: usize,
}

/// A link or a style. It starts with the first text in it, and once more in each block it goes on in.
struct Format<'a> {
    /// Empty for Markdown.
    name: String,
    /// `None` if nothing about it shows.
    tag: Option<Tag<'a>>,
    is_code: bool,
    is_open: bool,
}

impl<'a> Iterator for Steps<'a> {
    type Item = Step<'a>;

    fn next(&mut self) -> Option<Step<'a>> {
        while self.ready.is_empty() {
            let Some((event, range)) = self.events.next() else {
                self.close(0);
                break;
            };
            self.range = range;
            if self.keeps_tags { self.emit(event) } else { self.read(event) }
        }
        self.ready.pop_front()
    }
}

impl<'a> Steps<'a> {
    pub fn new(parser: Parser<'a>, keeps_tags: bool) -> Self {
        Self {
            events: TextMergeWithOffset::new(parser.into_offset_iter()),
            keeps_tags,
            ready: VecDeque::new(),
            range: 0..0,
            blocks: Vec::new(),
            formats: Vec::new(),
            ending: Vec::new(),
            after_space: true,
            has_text: false,
            has_line: false,
        }
    }

    fn emit(&mut self, event: Event<'a>) {
        self.emit_with(event, Attributes::default());
    }

    fn emit_with(&mut self, event: Event<'a>, attributes: Attributes) {
        self.ready.push_back(Step { event, range: self.range.clone(), attributes });
    }

    fn read(&mut self, event: Event<'a>) {
        match event {
            Event::Start(Tag::HtmlBlock) => {
                let mut html = String::new();
                for (event, _) in self.events.by_ref() {
                    match event {
                        Event::Html(part) | Event::Text(part) => html.push_str(&part),
                        Event::End(TagEnd::HtmlBlock) => break,
                        _ => {}
                    }
                }
                self.html(&html, false);
                if let Some(implied) = self.blocks.iter().rposition(|open| open.is_implied && open.holds.is_text()) {
                    self.close(implied);
                }
                if self.blocks.is_empty() {
                    self.pause_formats();
                    self.formats.clear();
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => self.html(&html, true),
            Event::Start(tag @ Tag::Image { .. }) => {
                let is_shown = self.start_text();
                let mut image = vec![Event::Start(tag)];
                let mut depth = 1;
                while depth > 0
                    && let Some((event, _)) = self.events.next()
                {
                    match event {
                        Event::Start(_) => depth += 1,
                        Event::End(_) => depth -= 1,
                        _ => {}
                    }
                    image.push(event);
                }
                if is_shown {
                    image.into_iter().for_each(|event| self.emit(event));
                }
            }
            Event::Start(
                tag @ (Tag::Emphasis
                | Tag::Strong
                | Tag::Strikethrough
                | Tag::Superscript
                | Tag::Subscript
                | Tag::Link { .. }),
            ) => self.formats.push(Format { name: String::new(), tag: Some(tag), is_code: false, is_open: false }),
            Event::End(
                TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript
                | TagEnd::Link,
            ) => self.end_format(""),
            Event::Start(tag) => {
                let holds = match &tag {
                    Tag::Paragraph | Tag::Heading { .. } | Tag::CodeBlock(_) | Tag::TableCell => Holds::Text,
                    Tag::List(_) => Holds::Items,
                    Tag::Table(_) => Holds::Rows,
                    Tag::TableHead | Tag::TableRow => Holds::Cells,
                    _ => Holds::Blocks,
                };
                self.start("", tag, holds, Attributes::default());
            }
            Event::End(_) => {
                let Some(open) = self.blocks.iter().rposition(|open| open.name.is_empty()) else { return };
                self.close(open);
                for name in std::mem::take(&mut self.ending) {
                    self.end(&name);
                }
            }
            Event::Text(text) => {
                if self.start_text() {
                    self.after_space = text.ends_with(char::is_whitespace);
                    self.emit(if self.is_in_code() { Event::Code(text) } else { Event::Text(text) });
                }
            }
            Event::SoftBreak | Event::HardBreak => {
                (self.after_space, self.has_line) = (true, false);
                self.emit(event);
            }
            Event::Rule => self.rule(),
            // A checkbox is in front of the text.
            Event::TaskListMarker(_) => self.emit(event),
            event => {
                if self.start_text() {
                    self.emit(event);
                }
            }
        }
    }

    fn is_in_code(&self) -> bool {
        self.formats.iter().any(|format| format.is_code)
    }

    /// What the innermost block may have in it.
    fn inside(&self) -> Holds {
        let holds = self.blocks.iter().rev().map(|open| open.holds).find(|holds| *holds != Holds::Nothing);
        holds.unwrap_or(Holds::Blocks)
    }

    /// Makes sure that text can follow. Returns `false` in places that don't show any.
    fn start_text(&mut self) -> bool {
        match self.inside() {
            Holds::Rows | Holds::Cells => return false,
            Holds::Items => self.imply("li", Tag::Item, Holds::Blocks),
            // The text of an item stands in it directly, unless the item asks for a paragraph.
            Holds::Blocks if !matches!(self.blocks.last(), Some(Open { end: Some(TagEnd::Item), .. })) => {
                self.imply("p", Tag::Paragraph, Holds::Paragraph);
            }
            _ => {}
        }
        for index in 0..self.formats.len() {
            let format = &mut self.formats[index];
            if let Some(tag) = format.tag.clone().filter(|_| !format.is_open) {
                format.is_open = true;
                self.emit(Event::Start(tag));
            }
        }
        (self.after_space, self.has_text, self.has_line) = (false, true, true);
        true
    }

    fn imply(&mut self, name: &str, tag: Tag<'a>, holds: Holds) {
        self.start(name, tag, holds, Attributes::default());
        if let Some(open) = self.blocks.last_mut() {
            open.is_implied = true;
        }
    }

    /// Ends every format that has started, to go on with it after the start or end of a block.
    fn pause_formats(&mut self) {
        for index in (0..self.formats.len()).rev() {
            self.pause_format(index);
        }
    }

    fn pause_format(&mut self, index: usize) {
        let format = &mut self.formats[index];
        if let Some(tag) = format.tag.as_ref().filter(|_| format.is_open) {
            let end = tag.to_end();
            format.is_open = false;
            self.emit(Event::End(end));
        }
    }

    fn end_format(&mut self, name: &str) {
        let Some(index) = self.formats.iter().rposition(|format| format.name == name) else { return };
        for index in (index..self.formats.len()).rev() {
            self.pause_format(index);
        }
        self.formats.remove(index);
    }

    /// Gets to a place where a block can start. Returns `false` if there is only room for text.
    fn make_room(&mut self, is_item: bool) -> bool {
        let inside = match self.inside() {
            Holds::Paragraph => {
                let open = self.blocks.iter().rposition(|open| open.holds == Holds::Paragraph);
                self.close(open.unwrap_or_default());
                self.inside()
            }
            inside => inside,
        };
        match inside {
            Holds::Text => {
                self.break_line();
                return false;
            }
            Holds::Items if !is_item => self.imply("li", Tag::Item, Holds::Blocks),
            _ => {}
        }
        self.pause_formats();
        true
    }

    fn start(&mut self, name: &str, tag: Tag<'a>, holds: Holds, attributes: Attributes) {
        let has_room = self.make_room(matches!(tag, Tag::Item));
        let is_row = matches!(tag, Tag::TableHead | Tag::TableRow | Tag::TableCell);
        let has_room = has_room && (is_row || !matches!(self.inside(), Holds::Rows | Holds::Cells));
        self.blocks.push(Open {
            name: name.to_owned(),
            holds: if has_room { holds } else { Holds::Nothing },
            end: has_room.then(|| tag.to_end()),
            is_implied: false,
            formats: self.formats.len(),
        });
        if has_room {
            self.emit_with(Event::Start(tag), attributes);
            (self.after_space, self.has_text, self.has_line) = (true, false, false);
        }
    }

    /// Ends the block at this index, and all blocks inside of it.
    fn close(&mut self, index: usize) {
        while self.blocks.len() > index
            && let Some(open) = self.blocks.pop()
        {
            let Some(end) = open.end else {
                self.break_line();
                continue;
            };
            self.pause_formats();
            self.formats.truncate(open.formats);
            self.emit(Event::End(end));
            (self.after_space, self.has_text, self.has_line) = (true, false, false);
        }
    }

    /// Starts a new line, unless the text is at the start of one.
    fn break_line(&mut self) {
        if self.has_line {
            self.emit(Event::HardBreak);
            (self.after_space, self.has_line) = (true, false);
        }
    }

    fn rule(&mut self) {
        if self.make_room(false) {
            self.emit(Event::Rule);
            self.after_space = true;
        }
    }

    /// Reads tags and the text between them. Inside of Markdown text, each tag comes by itself.
    fn html(&mut self, html: &str, is_inline: bool) {
        let mut rest = html;
        while let Some(start) = rest.find('<') {
            self.text(&rest[..start]);
            rest = &rest[start..];
            let skipped = if rest.starts_with("<!--") {
                Some("-->")
            } else if rest.starts_with("<!") || rest.starts_with("<?") {
                Some(">")
            } else {
                None
            };
            if let Some(end) = skipped {
                rest = rest.find(end).map_or("", |at| &rest[at + end.len()..]);
                continue;
            }
            let name = rest[1..].strip_prefix('/').unwrap_or(&rest[1..]);
            if !name.starts_with(|first: char| first.is_ascii_alphabetic()) {
                self.text("<");
                rest = &rest[1..];
                continue;
            }
            // The rest of a tag that is still being written doesn't show.
            let Some((tag, after)) = Element::read(rest) else { return };
            rest = after;
            if tag.is_end {
                self.end(&tag.name);
                continue;
            }
            match &*tag.name {
                "script" | "style" | "svg" | "template" | "title" | "pre" if !is_inline => {
                    let (inside, after) = split_at_end(rest, &tag.name);
                    rest = after;
                    if tag.name == "pre" {
                        self.code_block(inside);
                    }
                }
                _ => self.element(&tag),
            }
        }
        self.text(rest);
    }

    /// Adds text between tags, where any number of spaces and lines count as one space.
    fn text(&mut self, text: &str) {
        let mut out = String::with_capacity(text.len());
        for part in decode(text).split_inclusive(|c: char| c.is_ascii_whitespace()) {
            let word = part.trim_end_matches(|c: char| c.is_ascii_whitespace());
            out.push_str(word);
            self.after_space &= word.is_empty();
            if word.len() < part.len() && !self.after_space {
                out.push(' ');
                self.after_space = true;
            }
        }
        let after_space = self.after_space;
        if !out.is_empty() && self.start_text() {
            self.emit(if self.is_in_code() { Event::Code(out.into()) } else { Event::Text(out.into()) });
            self.after_space = after_space;
        }
    }

    /// Adds text that stands as it was written.
    fn code_block(&mut self, html: &str) {
        let html = html.strip_prefix("\r\n").or_else(|| html.strip_prefix('\n')).unwrap_or(html);
        let mut code = String::new();
        let mut language = String::new();
        let mut rest = html;
        while let Some(start) = rest.find('<') {
            code.push_str(&decode(&rest[..start]));
            rest = &rest[start..];
            match Element::read(rest) {
                Some((tag, after)) => {
                    let class = tag.get("class").unwrap_or_default();
                    if let Some(name) = class.split_whitespace().find_map(|class| class.strip_prefix("language-")) {
                        language = name.to_owned();
                    }
                    rest = after;
                }
                None => {
                    code.push('<');
                    rest = &rest[1..];
                }
            }
        }
        code.push_str(&decode(rest));
        self.start("pre", Tag::CodeBlock(CodeBlockKind::Fenced(language.into())), Holds::Text, Attributes::default());
        if self.start_text() {
            self.emit(Event::Text(code.into()));
        }
        self.close(self.blocks.len() - 1);
    }

    fn element(&mut self, element: &Element) {
        let name = &*element.name;
        let attributes = Attributes { align: element.align(), ..Attributes::default() };
        let style = |tag| Format { name: name.to_owned(), tag, is_code: false, is_open: false };
        match name {
            "br" => {
                if self.has_text {
                    self.emit(Event::HardBreak);
                    (self.after_space, self.has_line) = (true, false);
                }
            }
            "hr" => self.rule(),
            "img" => self.image(element),
            "a" => {
                if self.formats.iter().any(|format| format.name == "a") {
                    self.end_format("a");
                }
                let link = element.get("href").map(|url| Tag::Link {
                    link_type: LinkType::Inline,
                    dest_url: url.trim().to_owned().into(),
                    title: "".into(),
                    id: "".into(),
                });
                self.formats.push(style(link));
            }
            "b" | "strong" => self.formats.push(style(Some(Tag::Strong))),
            "i" | "em" | "cite" | "dfn" | "var" => self.formats.push(style(Some(Tag::Emphasis))),
            "s" | "strike" | "del" => self.formats.push(style(Some(Tag::Strikethrough))),
            "code" | "kbd" | "samp" | "tt" => self.formats.push(Format { is_code: true, ..style(None) }),
            "p" => self.start(name, Tag::Paragraph, Holds::Paragraph, attributes),
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => {
                let level = HeadingLevel::try_from(usize::from(name.as_bytes()[1] - b'0')).unwrap_or(HeadingLevel::H6);
                let tag = Tag::Heading { level, id: None, classes: Vec::new(), attrs: Vec::new() };
                self.start(name, tag, Holds::Text, attributes);
            }
            "summary" => {
                self.start(name, Tag::Paragraph, Holds::Text, attributes);
                self.formats.push(style(Some(Tag::Strong)));
            }
            "center" => {
                let attributes = Attributes { align: Some(Alignment::Center), ..attributes };
                self.start(name, Tag::HtmlBlock, Holds::Blocks, attributes);
            }
            "address" | "article" | "aside" | "dd" | "details" | "div" | "dl" | "dt" | "figcaption" | "figure"
            | "footer" | "header" | "main" | "nav" | "section" => {
                self.start(name, Tag::HtmlBlock, Holds::Blocks, attributes);
            }
            "blockquote" => self.start(name, Tag::BlockQuote(None), Holds::Blocks, attributes),
            "ul" | "ol" => {
                let first = element.get("start").and_then(|start| start.trim().parse().ok()).unwrap_or(1);
                self.start(name, Tag::List((name == "ol").then_some(first)), Holds::Items, attributes);
            }
            "li" => {
                // The item before it may not have an end.
                let html = self.html_blocks();
                let list = self.blocks[html..].iter().rposition(|open| matches!(&*open.name, "ul" | "ol"));
                if let Some(list) = list.map(|list| html + list).filter(|list| self.blocks.len() > list + 1) {
                    self.close(list + 1);
                }
                let tag = if self.inside() == Holds::Items { Tag::Item } else { Tag::HtmlBlock };
                self.start(name, tag, Holds::Blocks, Attributes::default());
            }
            "table" => self.start(name, Tag::Table(Vec::new()), Holds::Rows, attributes),
            "tr" | "td" | "th" => self.table_part(name, attributes),
            _ => {}
        }
    }

    fn image(&mut self, element: &Element) {
        let source = element.get("src").unwrap_or_default().trim();
        if source.is_empty() || !self.start_text() {
            return;
        }
        let pixels = |name| {
            let length = element.get(name)?.trim();
            length.strip_suffix("px").unwrap_or(length).trim().parse().ok().filter(|length: &f32| *length >= 1.)
        };
        let attributes = Attributes { align: None, width: pixels("width"), height: pixels("height") };
        let tag = Tag::Image {
            link_type: LinkType::Inline,
            dest_url: source.to_owned().into(),
            title: "".into(),
            id: "".into(),
        };
        let end = tag.to_end();
        self.emit_with(Event::Start(tag), attributes);
        self.emit(Event::Text(element.get("alt").unwrap_or_default().to_owned().into()));
        self.emit(Event::End(end));
    }

    /// Starts a row or a cell. Those before it may not have an end.
    fn table_part(&mut self, name: &str, attributes: Attributes) {
        let html = self.html_blocks();
        let table = self.blocks[html..].iter().rposition(|open| open.name == "table").map(|table| html + table);
        let Some(table) = table.filter(|table| self.blocks[*table].holds == Holds::Rows) else {
            // A table in a cell of another one is only text.
            return self.start(name, Tag::HtmlBlock, Holds::Blocks, attributes);
        };
        let has_row = self.blocks.get(table + 1).is_some_and(|open| open.holds == Holds::Cells);
        if name == "tr" || !has_row {
            self.close(table + 1);
            self.start("tr", Tag::TableRow, Holds::Cells, Attributes::default());
        }
        if name != "tr" {
            self.close(table + 2);
            self.start(name, Tag::TableCell, Holds::Text, attributes);
        }
    }

    /// Where the blocks start that tags can end, as those of Markdown end by themselves.
    fn html_blocks(&self) -> usize {
        self.blocks.iter().rposition(|open| open.name.is_empty()).map_or(0, |open| open + 1)
    }

    fn end(&mut self, name: &str) {
        let is_heading = |name: &str| matches!(name.as_bytes(), [b'h', b'1'..=b'6']);
        let ends = |open: &Open| open.name == name || (is_heading(name) && is_heading(&open.name));
        let html = self.html_blocks();
        if let Some(open) = self.blocks[html..].iter().rposition(ends) {
            return self.close(html + open);
        }
        if self.formats.iter().any(|format| format.name == name) {
            return self.end_format(name);
        }
        if html > 0
            && self.blocks[html - 1].end == Some(TagEnd::Paragraph)
            && self.blocks[..html - 1].iter().rev().take_while(|open| !open.name.is_empty()).any(ends)
        {
            self.ending.push(name.to_owned());
        }
    }
}

impl Holds {
    fn is_text(self) -> bool {
        matches!(self, Self::Text | Self::Paragraph)
    }
}

/// A tag.
struct Element {
    /// In small letters.
    name: String,
    is_end: bool,
    attributes: Vec<(String, String)>,
}

impl Element {
    /// Reads the tag that `html` starts with. Returns `None` if it has no end.
    fn read(html: &str) -> Option<(Self, &str)> {
        let inside = html.strip_prefix('<')?;
        let (is_end, inside) = inside.strip_prefix('/').map_or((false, inside), |inside| (true, inside));
        let is_between = |c: char| c.is_ascii_whitespace() || c == '/';
        let length = inside.find(|c: char| is_between(c) || c == '>')?;
        let name = inside[..length].to_ascii_lowercase();
        let mut attributes: Vec<(String, String)> = Vec::new();
        let mut rest = &inside[length..];
        loop {
            rest = rest.trim_start_matches(is_between);
            if let Some(after) = rest.strip_prefix('>') {
                return Some((Self { name, is_end, attributes }, after));
            }
            // A name may even start with an equals sign.
            let first = rest.chars().next()?.len_utf8();
            let end = first + rest[first..].find(|c: char| is_between(c) || matches!(c, '>' | '='))?;
            let name = rest[..end].to_ascii_lowercase();
            rest = &rest[end..];
            let mut value = "";
            if let Some(after) = rest.trim_ascii_start().strip_prefix('=') {
                let after = after.trim_ascii_start();
                let quote = after.chars().next().filter(|c| matches!(c, '"' | '\''));
                (value, rest) = match quote {
                    Some(quote) => after[1..].split_once(quote)?,
                    None => after.split_at(after.find(|c: char| c.is_ascii_whitespace() || c == '>')?),
                };
            }
            if attributes.iter().all(|(known, _)| *known != name) {
                attributes.push((name, decode(value).into_owned()));
            }
        }
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.attributes.iter().find(|(known, _)| known == name).map(|(_, value)| &**value)
    }

    fn align(&self) -> Option<Alignment> {
        match &*self.get("align")?.trim().to_ascii_lowercase() {
            "left" => Some(Alignment::Left),
            "center" | "middle" => Some(Alignment::Center),
            "right" => Some(Alignment::Right),
            _ => None,
        }
    }
}

/// Splits what is in an element from what comes after it.
fn split_at_end<'a>(html: &'a str, name: &str) -> (&'a str, &'a str) {
    let end = html.to_ascii_lowercase().find(&format!("</{name}")).unwrap_or(html.len());
    let (inside, rest) = html.split_at(end);
    (inside, rest.find('>').map_or("", |end| &rest[end + 1..]))
}

/// Replaces names of characters such as `&amp;` and `&#8212;`.
fn decode(text: &str) -> Cow<'_, str> {
    /// None of the names are longer.
    const LONGEST: usize = 33;
    if !text.contains('&') {
        return text.into();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('&') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let end = rest[1..].find(|c: char| !c.is_ascii_alphanumeric() && c != '#').map(|end| end + 1);
        let name = end.filter(|end| *end < LONGEST && rest[*end..].starts_with(';')).map(|end| &rest[..=end]);
        let length = name.map_or(1, str::len);
        // Markdown knows the same names.
        match name.and_then(|name| {
            Parser::new_ext(name, Options::empty()).find_map(|event| match event {
                Event::Text(text) => Some(text),
                _ => None,
            })
        }) {
            Some(character) => out.push_str(&character),
            None => out.push_str(&rest[..length]),
        }
        rest = &rest[length..];
    }
    out.push_str(rest);
    out.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_of_characters() {
        assert_eq!(decode("a &amp; b &middot; &#8212; &x &nope; & &lt;"), "a & b · — &x &nope; & <");
        assert_eq!(decode("?a=1&b=2&amp;c"), "?a=1&b=2&c");
    }

    #[test]
    fn tags() {
        let (tag, rest) = Element::read("<IMG src=a/b.png Width = '12' alt=\"a > b\" hidden/>x").unwrap();
        assert_eq!((&*tag.name, tag.is_end, rest), ("img", false, "x"));
        let values = ["src", "width", "alt", "hidden", "class"].map(|name| tag.get(name));
        assert_eq!(values, [Some("a/b.png"), Some("12"), Some("a > b"), Some(""), None]);
        assert!(Element::read("<a href=\"x").is_none());
        assert!(Element::read("<a =>x").is_some());
    }

    /// Every start has an end of its own, however the tags are mixed up.
    #[test]
    fn ends_match_their_starts() {
        let parts = [
            "<div>",
            "</div>",
            "<p align=center>",
            "</p>",
            "<b>",
            "</b>",
            "<a href=x>",
            "</a>",
            "<ul>",
            "</ul>",
            "<li>",
            "<table>",
            "<tr>",
            "<td>",
            "</td>",
            "</table>",
            "<h1>",
            "</h2>",
            "<summary>",
            "<pre>",
            "</pre>",
            "<br>",
            "<hr>",
            "<img src=y>",
            "text",
            "**bold**",
            "\n\n",
            "\n\n- item ",
            "\n\n> ",
            "\n",
            "|a|\n|-|\n|",
            "`c`",
            "<code>",
            "</code>",
            "*i ",
            "x*",
            "![a<b>](c)",
            "<!-- -->",
            "# ",
        ];
        let mut random = 7u32;
        for _ in 0..4000 {
            let mut text = String::new();
            for _ in 0..14 {
                random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text.push_str(parts[(random >> 16) as usize % parts.len()]);
            }
            let mut open = Vec::new();
            for step in Steps::new(Parser::new_ext(&text, Options::ENABLE_TABLES), false) {
                match step.event {
                    Event::Start(tag) => open.push(tag.to_end()),
                    Event::End(end) => assert_eq!(open.pop(), Some(end), "{text:?}"),
                    _ => {}
                }
            }
            assert!(open.is_empty(), "{text:?}");
        }
    }
}
