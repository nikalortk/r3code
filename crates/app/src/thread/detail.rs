//! What a step shows below its line once it is opened.

use std::{ops::Range, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Context, Div, FontWeight, InteractiveElement, IntoElement, ObjectFit, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Window, div, img, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Command, ImageRequest},
    markdown::{Block, CodeBlock, Document, Flavor},
    model::{Id, ItemBody, TurnItem},
    raster::Fit,
    timeline::{
        Answered, Place, Row, Toggle, ViewedImage, Work,
        detail::{self, CommandLine, Detail, File, Part, Tone},
    },
};

use super::{
    ThreadView,
    scroll::ScrollBox,
    selection::Source,
    small, space,
    steps::{EDGE, LABEL, edge, fit, frame, lane, missing, unknown},
};
use crate::{
    assets::{Icon, icon},
    canvas::{Canvas, CanvasElement, CodeLines, Ink, Item, Placed},
    composer,
    document::{Setting, code_lines},
    images::Loaded,
    selectable::Words,
    text::Type,
    theme::{Fonts, fade, theme},
    ui::{self, grouped},
};

/// The space on the left of what a line opens.
const PANEL: f32 = 4.;
const CODE_SIZE: f32 = 13.;
const LINE_HEIGHT: f32 = CODE_SIZE * 1.625;
/// Lines of a terminal stand closer.
const COMMAND_LINE: f32 = CODE_SIZE * 4. / 3.;
/// Longer commands are cut off at first.
const COMMAND_LINES: usize = 4;
const MAX_TEXT: f32 = 320.;
const MAX_FILE: f32 = 256.;
const MAX_THOUGHT: f32 = 384.;
const MAX_IMAGE: f32 = 256.;

/// Every section has this many numbers for the texts in it that can be selected.
const PARTS: usize = 100;

/// The whole of a step that the timeline only has a part of.
pub(super) struct Content {
    /// The version in the timeline that it belongs to.
    of: Arc<TurnItem>,
    item: Option<Arc<TurnItem>>,
    is_loading: bool,
}

/// A step's details, laid out.
pub(super) struct Panel {
    /// The version of the step that it shows.
    item: Arc<TurnItem>,
    command: Option<Typed>,
    sections: Vec<Section>,
}

/// A command as it was typed.
struct Typed {
    exit_code: Option<i64>,
    text: Rc<Canvas>,
    /// The first few lines of a long one.
    short: Option<Rc<Canvas>>,
}

enum Section {
    Text(Rc<Canvas>),
    File { folder: SharedString, name: SharedString, lines: Option<SharedString>, text: Rc<Canvas> },
    Changes { additions: u64, deletions: u64 },
    Link { title: SharedString, url: Option<SharedString>, snippet: Option<SharedString> },
    Answer(Answered),
}

impl ThreadView {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn details(
        &mut self,
        index: usize,
        row: &Row,
        work: &Work,
        is_running: bool,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let column = self.width;
        if let ItemBody::Reasoning(_) = &work.item.body {
            let width = lane(place == Place::InGroup, column).1 - 2. * EDGE - LABEL - 2.;
            let text = self.thought(row, work, is_running, width, window, cx);
            return Below { left: LABEL, above: 4., padding: 4., margin: 0. }.put(text, place, column);
        }
        if let Some(image) = &work.viewed_image {
            let frame = self.viewed_image(index, row, image, window, cx);
            return Below { left: PANEL, above: 4., padding: 0., margin: 0. }.put(frame, place, column);
        }
        let width = panel_width(place, column);
        let (item, is_loading) = self.whole(&work.item);
        let panel = self.panel(work, &item, width, window, cx);
        let status = match (is_loading, detail::is_partial(&item)) {
            (true, _) => Some("Loading output…"),
            (false, true) => Some("Output is no longer available."),
            _ if panel.sections.is_empty() && !is_running && shows_output(&item) => Some("No output."),
            _ => None,
        };
        let status = status.map(|status| {
            let code = Fonts::get(cx).code.clone();
            let height = if panel.command.is_some() { COMMAND_LINE } else { LINE_HEIGHT };
            div()
                .italic()
                .text_color(theme().muted)
                .font_family(code)
                .text_size(px(CODE_SIZE))
                .line_height(px(height))
                .child(status)
        });
        if let Some(command) = &panel.command {
            let output = panel.sections.first().and_then(|section| match section {
                Section::Text(canvas) => {
                    let scroll = self.scroll(&row.id, 0);
                    let output = ScrollBox::new(scroll, canvas.clone(), MAX_TEXT, true);
                    Some(output.selectable(self.selectable(&row.id, 1)))
                }
                _ => None,
            });
            let content = self.command(index, row, command, output, status, cx);
            return Below { left: PANEL, above: 2. + 4., padding: 8., margin: 6. }.put(content, place, column);
        }
        let (below, gap) = match &item.body {
            ItemBody::UserInput(_) => (Below { left: 30., above: 8., padding: 0., margin: 0. }, 8.),
            ItemBody::FileChange(_) => (Below { left: PANEL, above: 2., padding: 0., margin: 2. }, 4.),
            _ => (Below { left: PANEL, above: 2., padding: 8., margin: 6. }, 6.),
        };
        let sections: Vec<_> = panel
            .sections
            .iter()
            .enumerate()
            .map(|(place, section)| self.section((index, place), row, section, width, cx))
            .collect();
        below.put(div().flex().flex_col().gap(px(gap)).children(sections).children(status), place, column)
    }

    fn section(
        &mut self,
        (index, place): (usize, usize),
        row: &Row,
        section: &Section,
        width: f32,
        cx: &Context<Self>,
    ) -> AnyElement {
        let code = Fonts::get(cx).code.clone();
        let first = place * PARTS;
        match section {
            Section::Text(canvas) => ScrollBox::new(self.scroll(&row.id, place), canvas.clone(), MAX_TEXT, false)
                .selectable(self.selectable(&row.id, first))
                .into_any_element(),
            Section::File { folder, name, lines, text } => {
                let edge = fade(theme().border, 0.7);
                div()
                    .w(px(width))
                    .rounded(px(theme().round(6.)))
                    .border_1()
                    .border_color(edge)
                    .bg(theme().well)
                    .child(
                        div()
                            .flex()
                            .px(px(10.))
                            .py(px(6.))
                            .border_b_1()
                            .border_color(fade(theme().border, 0.6))
                            .font_family(code)
                            .text_size(px(CODE_SIZE))
                            .line_height(px(LINE_HEIGHT))
                            .child(ui::cut_off(folder.clone()).text_color(fade(theme().muted, 0.7)))
                            .child(div().flex_none().text_color(fade(theme().foreground, 0.9)).child(name.clone()))
                            .child(div().flex_1().min_w(px(8.)))
                            .children(
                                lines.clone().map(|lines| div().flex_none().text_color(theme().muted).child(lines)),
                            ),
                    )
                    .child(
                        ScrollBox::new(self.scroll(&row.id, place), text.clone(), MAX_FILE, false)
                            .selectable(self.selectable(&row.id, first)),
                    )
                    .into_any_element()
            }
            Section::Changes { additions, deletions } => {
                let count = |sign: char, count: u64, color| {
                    div().text_color(color).child(SharedString::from(format!("{sign}{}", grouped(count))))
                };
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .child(div().flex().gap(px(4.)).child(count('+', *additions, theme().success)).child(count(
                        '-',
                        *deletions,
                        theme().error,
                    )))
                    .child(ui::outline_button(("open-diff", index), "Open diff"))
                    .into_any_element()
            }
            Section::Link { title, url, snippet } => {
                let title = div()
                    .id(("web-result", index * 1000 + place))
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(div().min_w_0().child(Words::new(title.clone(), self.selectable(&row.id, first))))
                    .when_some(url.clone(), |line, url| {
                        line.cursor_pointer()
                            .hover(|style| style.underline())
                            .child(icon(Icon::ExternalLink, 12., theme().foreground))
                            .on_click(move |_, _, cx| cx.open_url(&url))
                    });
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .max_w(px(width))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .child(title)
                    .children(snippet.clone().map(|snippet| {
                        let snippet = Words::new(snippet, self.selectable(&row.id, first + 1));
                        div().text_color(theme().muted).child(snippet)
                    }))
                    .into_any_element()
            }
            Section::Answer(Answered { question, answer, files }) => {
                let text = |part: usize, text: &str| {
                    div().child(Words::new(text.to_owned(), self.selectable(&row.id, first + part)))
                };
                let has_answer = !answer.is_empty();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .text_color(theme().muted)
                    .children(question.as_deref().map(|question| text(0, question)))
                    .when(has_answer, |part| part.child(text(1, answer).pl(px(12.))))
                    .children(
                        files
                            .iter()
                            .enumerate()
                            .map(|(index, name)| text(2 + index, name).text_color(theme().foreground)),
                    )
                    .into_any_element()
            }
        }
    }

    /// The step with everything about it, as far as it is here. Also returns whether more is on
    /// its way.
    fn whole(&mut self, item: &Arc<TurnItem>) -> (Arc<TurnItem>, bool) {
        if !detail::is_partial(item) {
            return (item.clone(), false);
        }
        let known = self.contents.get(&item.id);
        if let Some(content) = known.filter(|content| Arc::ptr_eq(&content.of, item)) {
            return (
                content.item.clone().unwrap_or_else(|| item.clone()),
                content.is_loading && content.item.is_none(),
            );
        }
        // What came for the version before shows until then.
        let earlier = known.and_then(|content| content.item.clone());
        if let Some(thread) = item.thread_id.clone().or_else(|| Some(self.thread.as_ref()?.id.clone())) {
            self.clients.send(self.host(), Command::LoadItem { thread, item: item.id.clone() });
        }
        let content = Content { of: item.clone(), item: earlier.clone(), is_loading: true };
        self.contents.insert(item.id.clone(), content);
        let is_loading = earlier.is_none();
        (earlier.unwrap_or_else(|| item.clone()), is_loading)
    }

    /// Takes in what the server has about a step.
    pub fn set_content(&mut self, item: &Id, whole: Option<Arc<TurnItem>>, cx: &mut Context<Self>) {
        let Some(content) = self.contents.get_mut(item) else { return };
        content.is_loading = false;
        content.item = whole.or(content.item.take());
        for (index, row) in self.rows.iter().enumerate() {
            if row.id.owner == *item {
                self.list.remeasure_items(index..index + 1);
            }
        }
        cx.notify();
    }

    fn panel(
        &mut self,
        work: &Work,
        item: &Arc<TurnItem>,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Rc<Panel> {
        if let Some(panel) = self.panels.get(&item.id).filter(|panel| Arc::ptr_eq(&panel.item, item)) {
            return panel.clone();
        }
        let detail = detail::detail(work, item, self.folder.as_deref());
        let panel = Rc::new(Panel::new(item.clone(), detail, width, window, Fonts::get(cx)));
        self.panels.insert(item.id.clone(), panel.clone());
        panel
    }

    /// The text of a thought, whose line breaks count.
    fn thought(
        &mut self,
        row: &Row,
        work: &Work,
        is_running: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let (item, is_loading) = self.whole(&work.item);
        let text = match &item.body {
            ItemBody::Reasoning(reasoning) if !reasoning.text.trim().is_empty() => reasoning.text.clone(),
            _ if is_loading => return small("Loading output…", theme().muted).italic().into_any_element(),
            _ => return small("Output is no longer available.", theme().muted).italic().into_any_element(),
        };
        let document = self.thought_document(&item.id, &text);
        let canvas = self.canvas(
            &row.id,
            &document.blocks,
            Setting::new(width, Type { color: theme().foreground, ..Type::body() }),
            window,
            cx,
        );
        ScrollBox::new(self.scroll(&row.id, 0), canvas, MAX_THOUGHT - 8., is_running)
            .selectable(self.selectable(&row.id, 0))
            .into_any_element()
    }

    fn thought_document(&mut self, item: &Id, text: &Arc<str>) -> Rc<Document> {
        let known = self.thoughts.get(item);
        if let Some(document) = known.filter(|document| document.source() == text) {
            return document.clone();
        }
        let document = Rc::new(Document::parse(text, Flavor::Thought, known.map(|document| &**document)));
        self.thoughts.insert(item.clone(), document.clone());
        document
    }

    /// The texts in a step's details that can be selected, as far as they are here.
    pub(super) fn detail_sources(
        &mut self,
        work: &Work,
        place: Place,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Vec<(usize, Source)> {
        let whole = self.contents.get(&work.item.id).and_then(|content| content.item.clone());
        let item = whole.filter(|_| detail::is_partial(&work.item)).unwrap_or_else(|| work.item.clone());
        if let ItemBody::Reasoning(reasoning) = &item.body {
            let document = self.thought_document(&item.id, &reasoning.text);
            return vec![(0, Source::Blocks(document.blocks.clone()))];
        }
        if work.viewed_image.is_some() {
            return Vec::new();
        }
        let panel = self.panel(work, &item, panel_width(place, self.width), window, cx);
        let mut sources = Vec::new();
        if let Some(command) = &panel.command {
            sources.push((0, code_in(&command.text)));
            if let Some(Section::Text(output)) = panel.sections.first() {
                sources.push((1, code_in(output)));
            }
            return sources;
        }
        for (index, section) in panel.sections.iter().enumerate() {
            let first = index * PARTS;
            match section {
                Section::Text(text) | Section::File { text, .. } => sources.push((first, code_in(text))),
                Section::Changes { .. } => {}
                Section::Link { title, snippet, .. } => {
                    sources.push((first, Source::text(title)));
                    sources.extend(snippet.iter().map(|snippet| (first + 1, Source::text(snippet))));
                }
                Section::Answer(Answered { question, answer, files }) => {
                    sources.extend(question.iter().map(|question| (first, Source::text(question))));
                    sources.push((first + 1, Source::text(answer)));
                    let files = files.iter().enumerate();
                    sources.extend(files.map(|(index, name)| (first + 2 + index, Source::text(name))));
                }
            }
        }
        sources
    }

    fn viewed_image(
        &mut self,
        index: usize,
        row: &Row,
        image: &ViewedImage,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let space = space((composer::WIDTH, MAX_IMAGE), Fit::Contain, window);
        let most = (self.width - 40., MAX_IMAGE);
        let asset = self.viewed_asset(image);
        let loaded = if image.pending {
            Loaded::Pending
        } else {
            self.picture(&row.id, ImageRequest { host: self.host(), asset, space }, cx)
        };
        let known = image.dimensions.map(|dimensions| fit((dimensions.width, dimensions.height), most));
        match loaded {
            Loaded::Ready(picture) => frame(fit(picture.natural, most))
                .child(img(picture.image).size_full().rounded(px(theme().round(8.))).object_fit(ObjectFit::Contain))
                .child(edge())
                .id(("step-image", index))
                .cursor_pointer()
                .on_click({
                    let image = image.clone();
                    cx.listener(move |this, _, window, cx| this.open_viewed(index, &image, MAX_IMAGE, window, cx))
                })
                .into_any_element(),
            Loaded::Pending => frame(known.unwrap_or(unknown(MAX_IMAGE))).child(edge()).into_any_element(),
            Loaded::Missing => {
                let name = image.path.rsplit('/').next().unwrap_or_default();
                frame(known.unwrap_or(unknown(MAX_IMAGE))).child(edge()).child(missing(name)).into_any_element()
            }
        }
    }

    /// A command as if it was typed in a terminal, with what it printed below.
    fn command(
        &self,
        index: usize,
        row: &Row,
        command: &Typed,
        output: Option<ScrollBox>,
        status: Option<Div>,
        cx: &Context<Self>,
    ) -> Div {
        let toggle = Toggle::Command(row.id.owner.clone());
        let is_open = self.open.contains(&toggle);
        let has_output = output.is_some() || status.is_some();
        let text = command.short.as_ref().filter(|_| !is_open).unwrap_or(&command.text);
        let button = command.short.is_some().then(|| {
            div()
                .id(("whole-command", index))
                .mt(px(4.))
                .font_family(Fonts::get(cx).text.clone())
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme().muted)
                .cursor_pointer()
                .hover(|style| style.text_color(theme().foreground))
                .child(if is_open { "Show less" } else { "Show more" })
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_part(index, &toggle, cx)))
        });
        let typed = div()
            .flex()
            .items_start()
            .gap(px(8.))
            .px(px(12.))
            .py(px(6.))
            .rounded_t(px(7.))
            .when(!has_output, |typed| typed.rounded_b(px(7.)))
            .bg(fade(theme().foreground, 0.05))
            .child(div().flex_none().text_color(theme().muted).child("$"))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_start()
                    .flex_1()
                    .min_w_0()
                    .child(CanvasElement::new(text.clone()).selectable(self.selectable(&row.id, 0)))
                    .children(button),
            )
            .children(command.exit_code.map(|code| {
                div().flex_none().text_color(theme().error).child(SharedString::from(format!("exit {code}")))
            }));
        // Shows where the height could be changed.
        let handle = output.is_some().then(|| {
            let pill = div().w(px(32.)).h(px(2.)).rounded(px(theme().circle(2.))).bg(fade(theme().muted, 0.35));
            div().flex().items_center().justify_center().h(px(12.)).child(pill)
        });
        let printed = div()
            .border_t_1()
            .border_color(theme().border)
            .px(px(12.))
            .pt(px(6.))
            .when(handle.is_none(), |printed| printed.pb(px(6.)))
            .children(output)
            .children(status)
            .children(handle);
        div()
            .flex()
            .flex_col()
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(theme().border)
            .bg(theme().output)
            .font_family(Fonts::get(cx).code.clone())
            .text_size(px(CODE_SIZE))
            .line_height(px(COMMAND_LINE))
            .child(typed)
            .when(has_output, |frame| frame.child(printed))
    }
}

/// The room for a step's details in a column.
fn panel_width(place: Place, column: f32) -> f32 {
    lane(place == Place::InGroup, column).1 - 2. * EDGE - PANEL
}

/// The code that can be selected in a canvas.
fn code_in(canvas: &Canvas) -> Source {
    let code = canvas.passages.first().and_then(|passage| match &passage.text {
        Placed::Code(item) => canvas.items.get(*item),
        Placed::Lines(_) => None,
    });
    Source::Text(match code {
        Some(Item::Code { code, .. }) => code.code.clone(),
        _ => Arc::default(),
    })
}

/// Whether an empty step should say that there was no output.
fn shows_output(item: &TurnItem) -> bool {
    matches!(item.body, ItemBody::Command(_) | ItemBody::DynamicTool(_))
}

/// Where a step's details stand below its line.
struct Below {
    left: f32,
    above: f32,
    padding: f32,
    margin: f32,
}

impl Below {
    /// `column` is how wide the thread is.
    fn put(self, content: impl IntoElement, place: Place, column: f32) -> AnyElement {
        let (start, width) = lane(place == Place::InGroup, column);
        // A line by itself has some space around it, which its details are inside of.
        let (edge, around) = match place {
            Place::Alone => (EDGE, 2.),
            Place::InGroup => (EDGE, 0.),
            Place::InsteadOfLines => (0., 0.),
        };
        div()
            .pl(px(start + edge + self.left))
            .pr(px(column - start - width + EDGE))
            .pt(px(self.above - around))
            .pb(px(self.padding + self.margin + around))
            .child(content)
            .into_any_element()
    }
}

impl Panel {
    fn new(item: Arc<TurnItem>, detail: Detail, width: f32, window: &Window, fonts: &Fonts) -> Self {
        let layout = Layout { window, fonts };
        let is_command = detail.command.is_some();
        let command = detail.command.map(|command| layout.command(&command, width));
        let mut sections = Vec::new();
        let mut arguments = Vec::new();
        for part in detail.parts {
            if let Part::Argument { name, value } = part {
                arguments.push((name, value));
                continue;
            }
            sections.extend(layout.arguments(&mut arguments, width));
            sections.push(match part {
                Part::Text { text, tone } => {
                    let color = match tone {
                        Tone::Bright => fade(theme().foreground, 0.85),
                        Tone::Muted => theme().muted,
                        Tone::Error => theme().error,
                    };
                    let ink = (text, Ink::Plain(color));
                    Section::Text(Rc::new(if is_command {
                        layout.lines(ink, width - 2. * (12. + 1.), COMMAND_LINE)
                    } else {
                        layout.lines(ink, width, LINE_HEIGHT)
                    }))
                }
                Part::Json(text) => {
                    Section::Text(Rc::new(layout.lines(highlighted("json", &text), width, LINE_HEIGHT)))
                }
                Part::File(file) => layout.file(&file, width),
                Part::Changes { additions, deletions } => Section::Changes { additions, deletions },
                Part::Link { title, url, snippet } => {
                    Section::Link { title: title.into(), url: url.map(Into::into), snippet: snippet.map(Into::into) }
                }
                Part::Answer(answered) => Section::Answer(answered),
                Part::Argument { .. } => continue,
            });
        }
        sections.extend(layout.arguments(&mut arguments, width));
        Self { item, command, sections }
    }
}

fn highlighted(language: &str, code: &str) -> (Arc<str>, Ink) {
    let block = Arc::new(Block::Code(CodeBlock::new(language, code)));
    (code_of(&block), Ink::Language(block))
}

fn code_of(block: &Block) -> Arc<str> {
    match block {
        Block::Code(code) => code.code.clone(),
        _ => Arc::default(),
    }
}

/// Ends some lines of code in "…", which takes the place of a letter if the last line is full.
fn cut(code: &str, lines: &[Range<usize>], columns: usize) -> (String, Vec<Range<usize>>) {
    let mut lines = lines.to_vec();
    let Some(last) = lines.last_mut() else { return Default::default() };
    let line = code[last.clone()].trim_end();
    let kept = line.char_indices().nth(columns.saturating_sub(1)).map_or(line.len(), |(end, _)| end);
    let text = format!("{}…", &code[..last.start + kept]);
    last.end = text.len();
    (text, lines)
}

/// Code by itself.
fn code_canvas(code: CodeLines) -> Canvas {
    let mut canvas = Canvas { width: code.width, height: code.height(), ..Canvas::default() };
    canvas.push_code(0, 0., 0., code);
    canvas
}

struct Layout<'a> {
    window: &'a Window,
    fonts: &'a Fonts,
}

impl Layout<'_> {
    fn lines(&self, (code, ink): (Arc<str>, Ink), width: f32, line_height: f32) -> Canvas {
        let lines = code_lines(&code, width, CODE_SIZE, self.window, self.fonts);
        code_canvas(CodeLines::new(code, ink, CODE_SIZE, line_height, lines, width))
    }

    fn command(&self, command: &CommandLine, width: f32) -> Typed {
        const SIDES: f32 = 2. * (12. + 1.);
        const GAP: f32 = 8.;
        let advance = self.advance();
        let exit = command.exit_code.map_or(0., |code| format!("exit {code}").len() as f32 * advance + GAP);
        let width = width - SIDES - advance - GAP - exit;
        let block = Arc::new(Block::Code(CodeBlock::new("bash", &command.input)));
        let code = code_of(&block);
        let lines = code_lines(&code, width, CODE_SIZE, self.window, self.fonts);
        let canvas = |code: Arc<str>, lines: Vec<Range<usize>>| {
            let ink = Ink::Language(block.clone());
            code_canvas(CodeLines::new(code, ink, CODE_SIZE, COMMAND_LINE, lines, width))
        };
        let short = (lines.len() > COMMAND_LINES).then(|| {
            let (text, lines) = cut(&code, &lines[..COMMAND_LINES], (width / advance) as usize);
            let kept = text.len() - '…'.len_utf8();
            let mut short = canvas(text.into(), lines);
            short.passages.iter_mut().for_each(|passage| passage.cut = Some(kept));
            Rc::new(short)
        });
        Typed { exit_code: command.exit_code, text: Rc::new(canvas(code.clone(), lines)), short }
    }

    /// What a tool was called with. Takes the arguments out of the list.
    fn arguments(&self, arguments: &mut Vec<(String, String)>, width: f32) -> Option<Section> {
        if arguments.is_empty() {
            return None;
        }
        let mut text = String::new();
        let mut pieces = Vec::new();
        for (name, value) in arguments.drain(..) {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(&name);
            text.push(' ');
            pieces.push((text.len(), theme().muted));
            text.push_str(&r3code_core::markdown::expand_tabs(&value));
            // The line's end belongs to the value.
            pieces.push((text.len() + 1, fade(theme().foreground, 0.85)));
        }
        Some(Section::Text(Rc::new(self.lines((text.into(), Ink::Pieces(pieces)), width, LINE_HEIGHT))))
    }

    /// A part of a file, with the numbers of its lines unless it is the whole file.
    fn file(&self, file: &File, width: f32) -> Section {
        const PADDING: (f32, f32) = (10., 6.);
        const GAP: f32 = 12.;
        let extension =
            file.path.rsplit('/').next().and_then(|name| name.rsplit_once('.')).map_or("", |(_, extension)| extension);
        let (code, ink) = highlighted(extension, &file.text);
        let count = code.split('\n').count() as u64;
        let last = file.first_line.map(|first| first + count - 1);
        let digits = last.map_or(0, |last| last.to_string().len());
        let gutter = if digits == 0 { 0. } else { digits as f32 * self.advance() + GAP };
        let inside = width - 2. - 2. * PADDING.0 - gutter;
        let lines = code_lines(&code, inside, CODE_SIZE, self.window, self.fonts);
        let mut canvas = Canvas { width: width - 2., ..Canvas::default() };
        if let Some(first) = file.first_line {
            let (text, numbers) = numbers(&code, &lines, first, digits);
            let ink = Ink::Plain(fade(theme().muted, 0.8));
            let code = CodeLines::new(text.into(), ink, CODE_SIZE, LINE_HEIGHT, numbers, gutter);
            canvas.push(Item::Code { x: PADDING.0, y: PADDING.1, code });
        }
        let code = CodeLines::new(code, ink, CODE_SIZE, LINE_HEIGHT, lines, inside);
        canvas.height = code.height() + 2. * PADDING.1;
        canvas.push_code(0, PADDING.0 + gutter, PADDING.1, code);
        let (folder, name) = file.path.rsplit_once('/').map_or(("", &*file.path), |(folder, name)| (folder, name));
        Section::File {
            folder: if folder.is_empty() { "".into() } else { format!("{folder}/").into() },
            name: SharedString::new(name),
            lines: file.first_line.zip(last).map(|(first, last)| {
                if first == last { format!("L{first}").into() } else { format!("L{first}-{last}").into() }
            }),
            text: Rc::new(canvas),
        }
    }

    fn advance(&self) -> f32 {
        let system = self.window.text_system();
        system.ch_advance(system.resolve_font(&self.fonts.code()), px(CODE_SIZE)).map_or(CODE_SIZE * 0.6, f32::from)
    }
}

/// The number of each line of code, right-aligned, beside the first of the lines that it takes up
/// on the screen.
fn numbers(code: &str, lines: &[Range<usize>], first: u64, digits: usize) -> (String, Vec<Range<usize>>) {
    let mut text = String::with_capacity(lines.len() * (digits + 1));
    let mut number = first;
    let ranges = lines
        .iter()
        .map(|line| {
            let start = text.len();
            if line.start == 0 || code.as_bytes()[line.start - 1] == b'\n' {
                text.push_str(&format!("{number:>digits$}"));
                number += 1;
            }
            start..text.len()
        })
        .collect();
    (text, ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn numbers_stand_beside_the_start_of_each_line() {
        let code = "one\n\ntwo and three";
        // The last line is broken in two.
        let (text, ranges) = numbers(code, &[0..3, 4..4, 5..12, 12..18], 9, 2);
        let shown: Vec<_> = ranges.iter().map(|range| &text[range.clone()]).collect();
        assert_eq!(shown, [" 9", "10", "11", ""]);
    }

    #[test]
    fn long_commands_end_in_dots() {
        let short = |code: &str, lines: &[Range<usize>]| {
            let (text, lines) = cut(code, lines, 6);
            text[lines.last().unwrap().clone()].to_owned()
        };
        assert_eq!(short("echo a b c", &[0..4, 5..8]), "a b…");
        assert_eq!(short("echo äbcdefgh", &[0..4, 5..12]), "äbcde…");
    }
}
