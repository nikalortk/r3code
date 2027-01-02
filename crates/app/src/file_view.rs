//! Shows a file: its text, which the user can change, or what Markdown and pictures look like.

use std::{ops::Range, path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    App, AppContext, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement,
    ListAlignment, ListState, MouseButton, ObjectFit, ParentElement, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Task, Window, canvas, div, img, list, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Asset, Client, Command, ImageRequest},
    files::{
        Answer, Crumb, File, Look, Problem, Request, folder_of, language_of,
        save::{News, Saver},
        whole_path,
    },
    markdown::{Document, Flavor},
    model::Id,
    raster::Fit,
};

use crate::{
    assets::Icon,
    canvas::{Canvas, CanvasElement},
    code_editor::{CodeEditor, CodeEvent},
    document::{Layouter, Setting},
    images::{Images, Loaded},
    panes::{Act, FileAct, OnAct, on_click},
    text::Type,
    theme::{Fonts, fade, theme},
    thread::space,
    ui,
};

/// What the user writes is saved after a pause as long as this.
const SAVE_PAUSE: Duration = Duration::from_millis(500);
/// How long the button that copies says that it did.
const COPIED: Duration = Duration::from_secs(2);
pub const BAR: f32 = 40.;
const WIDEST_CRUMB: f32 = 160.;
/// Around rendered Markdown.
const MARGIN: f32 = 24.;
const WIDEST_TEXT: f32 = 768.;

pub enum FileEvent {
    /// The user changed the text.
    Edited,
    /// The user clicked or typed here.
    Used,
    /// The user wants a menu at this place in the window.
    Menu(Point<Pixels>),
    /// Something about the bar above it is different.
    Bar,
    /// A link in the file was clicked.
    Link(SharedString),
}

enum State {
    Loading,
    Failed(Problem),
    Shown,
}

/// Markdown as it is meant to look.
struct Page {
    document: Document,
    list: ListState,
    /// The blocks, once they were in view.
    canvases: Vec<Option<Rc<Canvas>>>,
    /// How many images had arrived when they were laid out.
    images: u64,
}

pub struct FileView {
    client: Client,
    images: Entity<Images>,
    root: Arc<str>,
    path: Arc<str>,
    /// Pictures come from a thread, unless it is not there yet.
    thread: Option<Id>,
    look: Look,
    state: State,
    /// What the server sent last.
    text: Arc<str>,
    /// In bytes.
    size: u64,
    is_cut: bool,
    editor: Option<Entity<CodeEditor>>,
    /// `None` for files that can't be changed.
    saver: Option<Saver>,
    _saving: Task<()>,
    save_problem: Option<SharedString>,
    /// Whether Markdown and drawings show as they are meant to look.
    is_rendered: bool,
    wraps: bool,
    page: Option<Page>,
    _parsing: Task<()>,
    /// The room that there is for the page.
    width: f32,
    /// Lines to show as soon as the text is here.
    revealed: Option<Range<u32>>,
    is_copied: bool,
    _copied: Task<()>,
    /// Gets the keys while there is no text to write.
    focus: FocusHandle,
    wants_focus: bool,
}

impl EventEmitter<FileEvent> for FileView {}

/// What the user prefers for all files.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Preferred {
    pub is_rendered: bool,
    pub wraps: bool,
}

impl FileView {
    pub fn new(
        client: Client,
        images: Entity<Images>,
        (root, path): (Arc<str>, Arc<str>),
        thread: Option<Id>,
        Preferred { is_rendered, wraps }: Preferred,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&images, |this, images, cx| {
            let is_waiting = this.page.as_ref().is_some_and(|page| page.images != images.read(cx).arrived());
            if this.shows_picture() || is_waiting {
                cx.notify();
            }
        })
        .detach();
        let look = Look::of(&path);
        let view = Self {
            client,
            images,
            root,
            thread,
            look,
            state: State::Loading,
            text: Arc::default(),
            size: 0,
            is_cut: false,
            editor: None,
            saver: None,
            _saving: Task::ready(()),
            save_problem: None,
            is_rendered: look == Look::Picture || is_rendered,
            wraps,
            page: None,
            _parsing: Task::ready(()),
            width: 0.,
            revealed: None,
            is_copied: false,
            _copied: Task::ready(()),
            focus: cx.focus_handle(),
            wants_focus: false,
            path,
        };
        view.read();
        view
    }

    fn shows_picture(&self) -> bool {
        self.look == Look::Picture && self.is_rendered
    }

    fn shows_page(&self) -> bool {
        self.look == Look::Markdown && self.is_rendered
    }

    /// Whether it can show as text and in another way.
    fn has_source(&self) -> bool {
        self.look == Look::Markdown || (self.look == Look::Picture && self.path.to_ascii_lowercase().ends_with(".svg"))
    }

    fn read(&self) {
        if !self.shows_picture() {
            let request = Request::Read { root: self.root.clone(), path: self.path.clone() };
            self.client.send(Command::Files(request));
        }
    }

    /// Looks whether the file has changed.
    pub fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shows_picture() {
            let request = self.picture_request(window);
            self.images.update(cx, |images, _| images.forget(&request, window));
            cx.notify();
        }
        self.read();
    }

    /// Whether the user has written something that is not saved yet.
    pub fn is_pending(&self) -> bool {
        self.saver.as_ref().is_some_and(Saver::is_pending)
    }

    /// The server said something about a file.
    pub fn handle(&mut self, answer: &Answer, window: &mut Window, cx: &mut Context<Self>) {
        match answer {
            Answer::Read { root, path, file } if *root == self.root && *path == self.path => match file {
                Ok(file) => self.set_file(file, window, cx),
                Err(problem) if !self.is_pending() => {
                    self.state = State::Failed(problem.clone());
                    (self.editor, self.saver, self.page) = (None, None, None);
                    cx.emit(FileEvent::Bar);
                    cx.notify();
                }
                // What the user wrote is worth more than that.
                Err(_) => {}
            },
            Answer::Written { write, result } if write.root == self.root && write.path == self.path => {
                let Some(saver) = &mut self.saver else { return };
                let should_read = saver.finish(write, result);
                self.save_problem = match result {
                    Err(problem) if !should_read => Some(problem.reason().to_owned().into()),
                    _ => None,
                };
                if should_read {
                    self.read();
                } else if result.is_ok() {
                    self.save_later(cx);
                }
                cx.notify();
            }
            _ => {}
        }
    }

    fn set_file(&mut self, file: &File, window: &mut Window, cx: &mut Context<Self>) {
        let was_shown = matches!(self.state, State::Shown);
        self.state = State::Shown;
        (self.size, self.is_cut) = (file.size, file.is_cut);
        let is_read_only = !file.can_change();
        let news = match &mut self.saver {
            Some(_) if is_read_only => {
                self.saver = None;
                News::Text(file.text.clone())
            }
            Some(saver) => saver.read(file),
            None => {
                if !is_read_only {
                    self.saver = Some(Saver::new(self.root.clone(), self.path.clone(), file.text.clone()));
                }
                if was_shown && self.text == file.text { News::None } else { News::Text(file.text.clone()) }
            }
        };
        let text = if let News::Text(text) = news { Some(text) } else { None };
        match (&self.editor, &text) {
            (None, _) => {
                self.text = file.text.clone();
                let (text, language, wraps) = (file.text.clone(), language_of(&self.path), self.wraps);
                let editor = cx.new(|cx| CodeEditor::new(&text, language, is_read_only, wraps, window, cx));
                cx.subscribe_in(&editor, window, |this, _, event, _, cx| match event {
                    CodeEvent::Changed => {
                        if let Some(saver) = &mut this.saver {
                            saver.change();
                        }
                        this.save_later(cx);
                        cx.emit(FileEvent::Edited);
                    }
                    CodeEvent::Save => this.save(cx),
                    CodeEvent::Menu(at) => cx.emit(FileEvent::Menu(*at)),
                    CodeEvent::Used => cx.emit(FileEvent::Used),
                })
                .detach();
                self.editor = Some(editor);
                cx.emit(FileEvent::Bar);
            }
            (Some(editor), Some(text)) => {
                self.text = text.clone();
                editor.update(cx, |editor, cx| editor.set_text(text, window, cx));
            }
            (Some(_), None) => {}
        }
        if let Some(editor) = &self.editor {
            let lines = self.revealed.take();
            let takes_keys = std::mem::take(&mut self.wants_focus) && !self.shows_page();
            editor.update(cx, |editor, cx| {
                editor.set_read_only(is_read_only);
                if let Some(lines) = lines {
                    editor.reveal(lines, cx);
                }
                if takes_keys {
                    editor.focus(window, cx);
                }
            });
        }
        if text.is_some() || self.page.is_none() {
            self.parse(cx);
        }
        // The file is as it was after all.
        self.save_later(cx);
        cx.notify();
    }

    fn save_later(&mut self, cx: &mut Context<Self>) {
        if !self.saver.as_ref().is_some_and(|saver| saver.is_pending() && !saver.has_conflict()) {
            return;
        }
        self._saving = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_PAUSE).await;
            _ = this.update(cx, |this, cx| this.save(cx));
        });
    }

    /// Sends what the user wrote, unless that is on its way already.
    pub fn save(&mut self, cx: &mut Context<Self>) {
        let (Some(saver), Some(editor)) = (&mut self.saver, &self.editor) else { return };
        if let Some(write) = saver.next(|| editor.read(cx).text()) {
            self.client.send(Command::Files(Request::Write(write)));
        }
    }

    /// Settles which text the file gets, after someone else has changed it too.
    fn settle(&mut self, keeps_own: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(saver) = &mut self.saver else { return };
        if keeps_own {
            saver.overwrite();
            self.save(cx);
        } else if let Some(text) = saver.give_up() {
            self.text = text.clone();
            if let Some(editor) = &self.editor {
                editor.update(cx, |editor, cx| editor.set_text(&text, window, cx));
            }
            self.parse(cx);
        }
        cx.notify();
    }

    /// Reads Markdown in the background, as some files are long.
    fn parse(&mut self, cx: &mut Context<Self>) {
        if !self.shows_page() {
            self.page = None;
            return;
        }
        let Some(editor) = &self.editor else { return };
        let text = editor.read(cx).text();
        if self.page.as_ref().is_some_and(|page| *page.document.source() == text) {
            return;
        }
        let parsed = cx.background_spawn(async move { Document::parse(&text, Flavor::Reply, None) });
        self._parsing = cx.spawn(async move |this, cx| {
            let document = parsed.await;
            _ = this.update(cx, |this, cx| {
                let count = document.blocks.len();
                let list = ListState::new(count, ListAlignment::Top, px(600.));
                if let Some(before) = &this.page {
                    list.scroll_to(before.list.logical_scroll_top());
                }
                this.page = Some(Page { document, list, canvases: vec![None; count], images: 0 });
                cx.notify();
            });
        });
    }

    /// Shows lines of the text, which count from 1.
    pub fn reveal(&mut self, lines: Range<u32>, cx: &mut Context<Self>) {
        if self.has_source() && self.is_rendered {
            self.is_rendered = false;
            self.read();
            cx.emit(FileEvent::Bar);
        }
        match &self.editor {
            Some(editor) => editor.update(cx, |editor, cx| editor.reveal(lines, cx)),
            None => self.revealed = Some(lines),
        }
        cx.notify();
    }

    pub fn is_rendered(&self) -> bool {
        self.is_rendered
    }

    pub fn is_markdown(&self) -> bool {
        self.look == Look::Markdown
    }

    /// Changes between the text and what it is meant to look like.
    pub fn toggle_rendered(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_rendered = !self.is_rendered;
        if self.editor.is_none() {
            self.read();
        }
        self.parse(cx);
        self.focus(window, cx);
        cx.emit(FileEvent::Bar);
        cx.notify();
    }

    pub fn set_wraps(&mut self, wraps: bool, window: &Window, cx: &mut Context<Self>) {
        self.wraps = wraps;
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.set_wraps(wraps, window, cx));
        }
    }

    pub fn lay_out_again(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(page) = &mut self.page {
            page.canvases.fill(None);
            page.list.remeasure();
        }
        if let Some(editor) = &self.editor {
            editor.update(cx, |editor, cx| editor.lay_out_again(window, cx));
        }
        cx.notify();
    }

    /// The text, while it shows as such.
    pub fn editor(&self) -> Option<&Entity<CodeEditor>> {
        self.editor.as_ref().filter(|_| !self.shows_page() && !self.shows_picture())
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.editor().cloned() {
            Some(editor) => editor.update(cx, |editor, cx| editor.focus(window, cx)),
            None => {
                // The text gets the keys once it is there.
                self.wants_focus = matches!(self.state, State::Loading) && !self.shows_picture();
                window.focus(&self.focus, cx);
            }
        }
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.editor.as_ref().is_some_and(|editor| editor.read(cx).is_focused(window))
    }

    pub fn copy(&mut self, cx: &mut Context<Self>) {
        let Some(editor) = &self.editor else { return };
        cx.write_to_clipboard(ClipboardItem::new_string(editor.read(cx).text().to_string()));
        self.is_copied = true;
        self._copied = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COPIED).await;
            _ = this.update(cx, |this, cx| {
                this.is_copied = false;
                cx.emit(FileEvent::Bar);
            });
        });
        cx.emit(FileEvent::Bar);
    }

    /// The bar above the file and the explorer.
    pub fn bar(&self, crumbs: &[Crumb], is_explorer_open: bool, on_act: &OnAct) -> Div {
        let toggle = |id, symbol, is_on: bool, act: FileAct| {
            button(id, symbol, on_act, act).when(is_on, |button| button.bg(theme().accent))
        };
        let is_text = self.editor().is_some();
        let wrap = is_text.then(|| toggle("word-wrap", Icon::TextWrap, self.wraps, FileAct::Wrap));
        let rendered = self.has_source().then(|| {
            let symbol = if self.is_rendered { Icon::Code } else { Icon::Eye };
            toggle("rendered", symbol, false, FileAct::Render)
        });
        let copy = self
            .editor
            .is_some()
            .then(|| button("copy-file", if self.is_copied { Icon::Check } else { Icon::Copy }, on_act, FileAct::Copy));
        // Files from elsewhere are not among those of the folder.
        let explorer =
            (!crumbs.is_empty()).then(|| toggle("explorer", Icon::FolderTree, is_explorer_open, FileAct::Explorer));
        bar(crumbs, on_act).children(wrap).children(rendered).children(copy).children(explorer)
    }

    fn picture_request(&self, window: &Window) -> ImageRequest {
        // Made for the whole window, or else every other width of the panel would need a new one.
        let size = window.viewport_size();
        let space = space((size.width.into(), size.height.into()), Fit::Contain, window);
        ImageRequest { asset: self.asset(&whole_path(&self.root, &self.path)), space }
    }

    fn asset(&self, path: &str) -> Asset {
        match &self.thread {
            Some(thread) => Asset::MediaFile { thread_id: thread.clone(), path: path.into() },
            None => Asset::DraftWorkspaceFile { cwd: self.root.clone(), path: path.into() },
        }
    }

    fn picture(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let request = self.picture_request(window);
        let area = div().flex().size_full().items_center().justify_center().p(px(16.));
        match self.images.update(cx, |images, _| images.get(request)) {
            Loaded::Pending => area.child(quiet("Loading picture…")),
            Loaded::Missing => area.child(quiet("This picture can't be shown.")),
            Loaded::Ready(picture) => {
                let (width, height) = picture.natural;
                area.child(
                    img(picture.image)
                        .max_w_full()
                        .max_h_full()
                        .w(px(width))
                        .h(px(height))
                        .object_fit(ObjectFit::Contain),
                )
            }
        }
    }

    fn block(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let width = (self.width - 2. * MARGIN).clamp(120., WIDEST_TEXT);
        let arrived = self.images.read(cx).arrived();
        let folder = folder_of(&whole_path(&self.root, &self.path)).to_owned();
        let Some(page) = &self.page else { return div().into_any_element() };
        let blocks = &page.document.blocks;
        let Some(block) = blocks.get(index).cloned() else { return div().into_any_element() };
        let below = blocks.get(index + 1).map_or(MARGIN, |next| block.gap_to(next));
        let known = page.canvases[index].clone().filter(|canvas| !canvas.is_waiting || page.images == arrived);
        let canvas = known.unwrap_or_else(|| {
            let fonts = Fonts::get(cx).clone();
            let mut images = |source: &str, room| {
                if source.is_empty() || source.starts_with("data:") {
                    return Loaded::Missing;
                }
                let asset = if source.contains("://") {
                    Asset::Web(source.into())
                } else {
                    let path = PathBuf::from(&folder).join(source.trim_start_matches("./"));
                    self.asset(&path.to_string_lossy())
                };
                let space = space(room, Fit::Contain, window);
                self.images.update(cx, |images, _| images.get(ImageRequest { asset, space }))
            };
            let setting = Setting::new(width, Type::body());
            let mut layouter = Layouter { window, fonts: &fonts, images: &mut images, setting, leaf: 0 };
            Rc::new(layouter.lay_out(std::slice::from_ref(&block)))
        });
        if let Some(page) = &mut self.page {
            page.canvases[index] = Some(canvas.clone());
        }
        let view = cx.weak_entity();
        let open = move |url: &str, _: &mut Window, cx: &mut App| {
            _ = view.update(cx, |_, cx| cx.emit(FileEvent::Link(url.to_owned().into())));
        };
        div()
            .flex()
            .justify_center()
            .px(px(MARGIN))
            .pt(px(if index == 0 { MARGIN / 2. } else { 0. }))
            .pb(px(below))
            .child(div().w(px(width)).child(CanvasElement::new(canvas).on_link(Rc::new(open))))
            .into_any_element()
    }

    /// Finds out how much room there is, which the blocks need to know before they are laid out.
    fn follow_width(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let (known, arrived) = (self.width, self.images.read(cx).arrived());
        let is_outdated = self.page.as_ref().is_some_and(|page| page.images != arrived);
        let measure = move |bounds: gpui::Bounds<Pixels>, _: &mut Window, cx: &mut App| {
            let width = f32::from(bounds.size.width);
            if width == known && !is_outdated {
                return;
            }
            cx.defer(move |cx| {
                _ = view.update(cx, |this, cx| {
                    let is_narrower = this.width != width;
                    this.width = width;
                    if let Some(page) = &mut this.page {
                        if is_narrower {
                            page.canvases.fill(None);
                        }
                        page.images = arrived;
                        page.list.remeasure();
                    }
                    cx.notify();
                });
            });
        };
        canvas(measure, |_, (), _, _| ()).absolute().size_full()
    }

    /// Everything that the user should know about the file, above it.
    fn notices(&self, cx: &Context<Self>) -> Div {
        let strip = || {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .mx(px(12.))
                .mb(px(8.))
                .px(px(10.))
                .py(px(6.))
                .rounded(px(theme().round(8.)))
                .border_1()
                .border_color(theme().warning_edge)
                .bg(theme().warning_surface)
        };
        let has_conflict = self.saver.as_ref().is_some_and(Saver::has_conflict);
        let conflict = has_conflict.then(|| {
            let text = "The file changed on disk while you were editing. Saving replaces that change.";
            let settle = |keeps_own| cx.listener(move |this, _, window, cx| this.settle(keeps_own, window, cx));
            strip()
                .flex_wrap()
                .child(div().flex_1().min_w(px(200.)).child(text))
                .child(ui::outline_button("keep-own", "Save").on_click(settle(true)))
                .child(ui::outline_button("load-other", "Drop my changes").on_click(settle(false)))
        });
        let problem = self.save_problem.as_ref().map(|reason| {
            strip()
                .border_color(theme().problem_edge)
                .bg(theme().problem)
                .child(div().flex_1().min_w_0().child(format!("Could not save file. {reason}")))
                .child(ui::outline_button("save-again", "Retry").on_click(cx.listener(|this, _, _, cx| this.save(cx))))
        });
        let cut = self.is_cut.then(|| {
            let size = ui::grouped(self.size);
            div()
                .flex_none()
                .px(px(12.))
                .pb(px(8.))
                .text_color(theme().muted)
                .child(format!("Preview limited to the first 1 MB of a {size} byte file."))
        });
        div().flex().flex_col().flex_none().children(conflict).children(problem).children(cut)
    }

    fn failure(&self, problem: &Problem) -> Div {
        let path = whole_path(&self.root, &self.path);
        let hint = format!("Workspace folder: {}. Check the link's path or locate the file in Files.", self.root);
        // Where a file is does not matter if it was found.
        let is_found = *problem == Problem::Binary;
        let note = |text: String| (!is_found).then(|| div().text_color(theme().muted).child(text));
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .p(px(16.))
            .child(div().text_color(theme().error).child(problem.reason().to_owned()))
            .children(note(format!("Attempted path {path}")))
            .children(note(hint))
    }
}

fn button(id: &'static str, symbol: Icon, on_act: &OnAct, act: FileAct) -> gpui::Stateful<Div> {
    ui::icon_button(id, symbol, 24., 14., theme().muted).on_click(on_click(on_act, Act::File(act)))
}

/// The way to what shows. Folders on it can be clicked.
pub fn bar(crumbs: &[Crumb], on_act: &OnAct) -> Div {
    let last = crumbs.len().saturating_sub(1);
    let parts = crumbs.iter().enumerate().flat_map(|(index, crumb)| {
        let arrow =
            (index > 0).then(|| div().flex_none().text_color(fade(theme().muted, 0.7)).child("›").into_any_element());
        let name = ui::cut_off(SharedString::from(crumb.name.clone()))
            .max_w(px(WIDEST_CRUMB))
            .px(px(4.))
            .rounded(px(theme().round(4.)));
        let name = if index == last {
            name.text_color(theme().foreground).font_weight(gpui::FontWeight::MEDIUM).into_any_element()
        } else {
            name.id(("crumb", index))
                .cursor_pointer()
                .hover(|style| style.bg(theme().accent).text_color(theme().foreground))
                .on_click(on_click(on_act, Act::File(FileAct::Folder(crumb.path.clone()))))
                .into_any_element()
        };
        arrow.into_iter().chain([name])
    });
    let way = div().id("crumbs").flex().flex_1().min_w_0().items_center().gap(px(2.)).overflow_hidden().children(parts);
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(BAR))
        .pl(px(8.))
        .pr(px(12.))
        .pb(px(12.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme().muted)
        // The file keeps the keys.
        .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
        .child(way)
}

fn quiet(text: &'static str) -> Div {
    div().text_color(theme().muted).child(text)
}

impl Render for FileView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let content = match &self.state {
            _ if self.shows_picture() => self.picture(window, cx),
            State::Loading => div().p(px(16.)).child(quiet("Loading file…")),
            State::Failed(problem) => self.failure(problem),
            State::Shown if self.shows_page() => {
                let area = div().relative().size_full().child(self.follow_width(cx));
                match self.page.as_ref().filter(|_| self.width > 0.) {
                    Some(page) => area.child(list(page.list.clone(), cx.processor(Self::block)).size_full()),
                    None => area,
                }
            }
            State::Shown => div().size_full().children(self.editor.as_ref().map(crate::root::kept)),
        };
        div()
            .id("file")
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().foreground)
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(FileEvent::Used)))
            .child(self.notices(cx))
            .child(div().flex_1().min_h_0().child(content))
    }
}
