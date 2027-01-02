//! Lists the files of a folder as a tree, and finds some of them by their names.

use std::{ops::Range, sync::Arc};

use gpui::{
    App, AppContext, ClickEvent, Context, Div, Entity, EventEmitter, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Pixels, Point, Render, ScrollStrategy, SharedString,
    Stateful, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, prelude::FluentBuilder, px,
    uniform_list,
};
use r3code_core::{
    client::{Client, Command},
    files::{
        Answer, Kind, Request,
        tree::{Row, Tree},
    },
};

use crate::{
    assets::{Icon, Symbol, icon, symbol},
    editor::{self, Editor},
    files::file_icon,
    text::BODY_LINE,
    theme::{fade, theme},
    ui,
};

const ROW: f32 = 24.;
/// How much further in each folder's files begin.
const STEP: f32 = 12.;
const ICON: f32 = 14.;
const HEADER: f32 = 36.;
const TEXT: f32 = 12.;

pub enum ExplorerEvent {
    /// Shows a file. One that is not kept goes when the next one comes.
    Open { path: Arc<str>, is_kept: bool },
    /// The user wants a menu for a file or a folder, at this place in the window.
    Menu { path: Arc<str>, kind: Kind, at: Point<Pixels> },
    /// The user searches or uses the arrow keys here.
    Used,
}

pub struct Explorer {
    client: Client,
    root: Arc<str>,
    tree: Tree,
    rows: Vec<Row>,
    /// The file that shows next to it.
    current: Option<Arc<str>>,
    /// The same file, unless the user has gone on from there.
    selected: Option<Arc<str>>,
    /// Something to scroll to once it is listed.
    reveals: Option<Arc<str>>,
    search: Entity<Editor>,
    /// What was searched for last.
    query: Arc<str>,
    /// Why the last search failed.
    search_problem: Option<SharedString>,
    is_searching: bool,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<ExplorerEvent> for Explorer {}

impl Explorer {
    pub fn new(client: Client, root: Arc<str>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| Editor::line_of_size(TEXT, window, cx));
        cx.observe(&search, |this, _, cx| this.search(cx)).detach();
        let mut explorer = Self {
            client,
            root,
            tree: Tree::new([]),
            rows: Vec::new(),
            current: None,
            selected: None,
            reveals: None,
            search,
            query: Arc::default(),
            search_problem: None,
            is_searching: false,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
        };
        explorer.load();
        explorer
    }

    /// Asks for the folders that are needed next.
    fn load(&mut self) {
        while let Some(folder) = self.tree.next_folder() {
            self.client.send(Command::Files(Request::List { root: self.root.clone(), folder }));
        }
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        self.load();
        self.rows = self.tree.rows();
        if let Some(path) = self.reveals.clone()
            && let Some(index) = self.index_of(&path)
        {
            self.scroll.scroll_to_item(index, ScrollStrategy::Center);
            self.reveals = None;
        } else if !self.tree.is_loading() {
            // It is not there.
            self.reveals = None;
        }
        cx.notify();
    }

    fn index_of(&self, path: &str) -> Option<usize> {
        self.rows.iter().position(|row| &*row.path == path)
    }

    /// The server said something about the files of this folder.
    pub fn handle(&mut self, answer: &Answer, cx: &mut Context<Self>) {
        match answer {
            Answer::Listed { root, folder, listing } if *root == self.root => {
                let is_changed = self.tree.listed(folder, listing.clone());
                if is_changed || !self.tree.is_loading() {
                    self.follow(cx);
                } else {
                    self.load();
                }
            }
            Answer::Found { root, query, listing } if *root == self.root && *query == self.query => {
                self.is_searching = false;
                self.search_problem = None;
                match listing {
                    Ok(listing) => {
                        self.tree.show_found(Some((query.clone(), listing.clone())));
                        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
                    }
                    Err(reason) => self.search_problem = Some(reason.clone().into()),
                }
                self.follow(cx);
            }
            _ => {}
        }
    }

    /// Lists everything again that shows, because it may have changed.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        self.tree.refresh();
        self.load();
        if !self.query.is_empty() {
            self.find();
        }
        cx.notify();
    }

    fn find(&mut self) {
        self.is_searching = true;
        self.client.send(Command::Files(Request::Find { root: self.root.clone(), query: self.query.clone() }));
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query: Arc<str> = self.search.read(cx).draft().text().trim().into();
        if query == self.query {
            return;
        }
        self.query = query;
        if self.query.is_empty() {
            self.client.send(Command::EndFileSearch);
            self.is_searching = false;
            self.search_problem = None;
            self.tree.show_found(None);
            self.selected = self.current.clone();
            self.reveals = self.current.clone();
            self.follow(cx);
        } else {
            self.selected = None;
            self.find();
            cx.emit(ExplorerEvent::Used);
            cx.notify();
        }
    }

    /// Marks the file that shows, and makes sure that it can be seen.
    pub fn select(&mut self, path: Option<&Arc<str>>, cx: &mut Context<Self>) {
        if self.current.as_ref() == path {
            return;
        }
        (self.current, self.selected) = (path.cloned(), path.cloned());
        let Some(path) = path else { return cx.notify() };
        // What was just clicked is there already.
        if self.index_of(path).is_none() && self.query.is_empty() {
            self.reveal(path, cx);
        }
        cx.notify();
    }

    /// Scrolls to a file or a folder, which opens too.
    pub fn show(&mut self, path: &Arc<str>, is_folder: bool, window: &Window, cx: &mut Context<Self>) {
        self.end_search(window, cx);
        if is_folder {
            self.tree.reveal(&format!("{path}/"));
        }
        self.selected = Some(path.clone());
        self.reveal(path, cx);
    }

    fn reveal(&mut self, path: &Arc<str>, cx: &mut Context<Self>) {
        self.tree.reveal(path);
        self.reveals = Some(path.clone());
        self.follow(cx);
    }

    fn end_search(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.set_text("", window, cx));
        self.search(cx);
    }

    /// Whether this is known to be a folder.
    pub fn is_folder(&self, path: &str) -> bool {
        self.tree.is_folder(path)
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    pub fn focus_search(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.focus(window, cx));
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window) || self.search.read(cx).is_focused(window)
    }

    pub fn lay_out_again(&self, window: &Window, cx: &mut Context<Self>) {
        self.search.update(cx, |search, cx| search.lay_out_again(window, cx));
        cx.notify();
    }

    /// What a click on a row does, or Enter.
    fn choose(&mut self, row: &Row, is_kept: bool, cx: &mut Context<Self>) {
        match row.kind {
            Kind::Folder => {
                self.tree.toggle(&row.path);
                self.follow(cx);
            }
            Kind::File => {
                self.selected = Some(row.path.clone());
                cx.emit(ExplorerEvent::Open { path: row.path.clone(), is_kept });
                cx.notify();
            }
        }
    }

    fn on_click(&mut self, path: &Arc<str>, event: &ClickEvent, cx: &mut Context<Self>) {
        let Some(row) = self.index_of(path).map(|index| self.rows[index].clone()) else { return };
        if row.kind == Kind::Folder {
            self.selected = Some(row.path.clone());
            // Two clicks would close again what the first one opened.
            if event.click_count() % 2 == 0 {
                return;
            }
        }
        self.choose(&row, event.click_count() > 1, cx);
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        if held.control || held.alt || held.platform {
            return;
        }
        let is_typing = self.search.read(cx).is_focused(window);
        let index = self.selected.as_ref().and_then(|path| self.index_of(path));
        let row = index.map(|index| self.rows[index].clone());
        let last = self.rows.len().checked_sub(1);
        let to = match &*event.keystroke.key {
            "escape" if is_typing => {
                if self.query.is_empty() {
                    return;
                }
                self.end_search(window, cx);
                None
            }
            "down" => index.map_or(Some(0), |index| Some(index + 1)),
            "up" => index.map_or(last, |index| Some(index.saturating_sub(1))),
            "home" if !is_typing => Some(0),
            "end" if !is_typing => last,
            "enter" if is_typing && index.is_none() => {
                // A file with that name is what the user most likely wants.
                let query = self.query.to_lowercase();
                let mut files = self.rows.iter().filter(|row| row.kind == Kind::File);
                let named = files.clone().find(|row| row.name.to_lowercase().contains(&query));
                let first = named.or_else(|| files.next()).cloned();
                first.into_iter().for_each(|row| self.choose(&row, true, cx));
                None
            }
            "enter" => {
                row.into_iter().for_each(|row| self.choose(&row, true, cx));
                None
            }
            "right" if !is_typing => match row {
                Some(row) if row.kind == Kind::Folder && row.is_open => index.map(|index| index + 1),
                Some(row) if row.kind == Kind::Folder => {
                    self.choose(&row, false, cx);
                    None
                }
                _ => None,
            },
            "left" if !is_typing => match (row, index) {
                (Some(row), _) if row.is_open => {
                    self.choose(&row, false, cx);
                    None
                }
                // Out to the folder that it is in.
                (Some(row), Some(index)) => self.rows[..index].iter().rposition(|above| above.depth < row.depth),
                _ => None,
            },
            _ => return,
        };
        cx.stop_propagation();
        if let (Some(to), Some(last)) = (to, last) {
            let to = to.min(last);
            self.selected = Some(self.rows[to].path.clone());
            self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn header(&self, cx: &Context<Self>) -> Div {
        let button = |id, symbol| ui::icon_button(id, symbol, 28., 14., theme().muted);
        let is_all_open = self.tree.is_all_open();
        let all = if is_all_open { Icon::ChevronsDownUp } else { Icon::ChevronsUpDown };
        let is_empty = self.search.read(cx).draft().text().is_empty();
        let hint = is_empty.then(|| div().absolute().left(px(28.)).text_color(theme().muted).child("Search files"));
        let field = div()
            .id("search-files")
            .relative()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .h(px(28.))
            .pl(px(8.))
            .pr(px(4.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(fade(theme().border, 0.8))
            .text_size(px(TEXT))
            .cursor_text()
            .child(icon(Icon::Search, 13., theme().muted))
            .children(hint)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h(px(26.))
                    .pt(px((26. - BODY_LINE) / 2. - editor::EDGE))
                    .line_height(px(BODY_LINE))
                    .overflow_hidden()
                    .child(self.search.clone()),
            )
            .on_click(cx.listener(|this, _, window, cx| this.focus_search(window, cx)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(HEADER))
            .px(px(8.))
            .mb(px(4.))
            .child(button("refresh-files", Icon::RefreshCw).on_click(cx.listener(|this, _, _, cx| this.refresh(cx))))
            .child(field)
            .child(button("open-all-folders", all).on_click(cx.listener(|this, _, _, cx| {
                this.tree.open_all(!this.tree.is_all_open());
                this.follow(cx);
            })))
    }

    fn row(&self, row: &Row, cx: &Context<Self>) -> Div {
        let is_selected = self.selected.as_ref() == Some(&row.path);
        let is_folder = row.kind == Kind::Folder;
        let color = if row.is_ignored { fade(theme().muted, 0.75) } else { theme().foreground };
        let chevron = if row.is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let (picture, picture_color) = match row.kind {
            Kind::Folder => (Symbol::Icon(Icon::Folder), theme().muted),
            Kind::File => file_icon(&row.path),
        };
        let picture_color = if row.is_ignored { fade(picture_color, 0.6) } else { picture_color };
        let (path, kind) = (row.path.clone(), row.kind);
        let clicked = path.clone();
        let line = div()
            .id(SharedString::from(path.clone()))
            .flex()
            .items_center()
            .gap(px(5.))
            .h(px(ROW))
            .pl(px(4. + row.depth as f32 * STEP))
            .pr(px(6.))
            .rounded(px(theme().round(6.)))
            .text_color(color)
            .cursor_pointer()
            .map(|line| {
                if is_selected {
                    line.bg(fade(theme().foreground, 0.12))
                } else {
                    line.hover(|style| style.bg(fade(theme().foreground, 0.07)))
                }
            })
            .child(
                div().flex_none().size(px(12.)).when(is_folder, |place| place.child(icon(chevron, 12., theme().muted))),
            )
            .child(symbol(picture, ICON, picture_color))
            .child(ui::cut_off(SharedString::from(row.name.clone())).flex_1())
            .on_click(cx.listener(move |this, event, _, cx| this.on_click(&clicked, event, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |_, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    cx.emit(ExplorerEvent::Menu { path: path.clone(), kind, at: event.position });
                }),
            );
        div().w_full().px(px(6.)).child(line)
    }

    /// What stands in the place of the files, or below them.
    fn note(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let text: SharedString = if let Some(problem) = &self.search_problem {
            problem.clone()
        } else if self.query.is_empty() {
            match self.tree.problem() {
                Some(problem) => format!("{problem} Click to retry.").into(),
                None if !self.tree.is_ready() => "Loading files…".into(),
                None if self.rows.is_empty() => "This folder is empty.".into(),
                None => return None,
            }
        } else if self.tree.found_nothing() && !self.is_searching {
            "No matching files.".into()
        } else if self.tree.found_more() {
            "More matches available. Refine your search.".into()
        } else {
            return None;
        };
        let is_problem = self.search_problem.is_some() || (self.query.is_empty() && self.tree.problem().is_some());
        let note = div()
            .id("files-note")
            .flex_none()
            .px(px(12.))
            .py(px(6.))
            .text_color(if is_problem { theme().error } else { theme().muted })
            .child(text);
        Some(if is_problem {
            note.cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
        } else {
            note
        })
    }
}

impl Render for Explorer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows = cx.processor(|this: &mut Self, range: Range<usize>, _, cx| {
            this.rows.get(range).unwrap_or_default().iter().map(|row| this.row(row, cx)).collect::<Vec<_>>()
        });
        let list =
            uniform_list("files", self.rows.len(), rows).track_scroll(&self.scroll).flex_1().min_h_0().pb(px(8.));
        div()
            .id("explorer")
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .track_focus(&self.focus)
            .text_size(px(TEXT))
            .line_height(px(16.))
            .text_color(theme().foreground)
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(ExplorerEvent::Used)))
            // The field for the search would take some of them.
            .capture_key_down(cx.listener(Self::on_key))
            .child(self.header(cx))
            .when(!self.rows.is_empty(), |explorer| explorer.child(list))
            .children(self.note(cx))
    }
}
