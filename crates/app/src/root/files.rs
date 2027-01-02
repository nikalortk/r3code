//! The files in the panel: which of them show, and where clicks on them and on links to them lead.

use std::{ops::Range, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AppContext, ClipboardItem, Context, CursorStyle, Div, Entity, InteractiveElement, MouseButton, ParentElement,
    Pixels, Point, SharedString, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::{
    file_link::FileRef,
    files::{self, Answer, Kind, crumbs, folder_of, from_root, is_elsewhere, name_of, whole_path},
    model::Id,
    pull_request::Target,
    terminal::panels::{Page, Side},
};
use rustc_hash::FxHashMap;

use super::{
    Root,
    drafts::Problem,
    kept,
    panels::{Around, Edge, MOST_HIDDEN},
    resize::marked,
};
use crate::{
    code_editor::CodeEditor,
    editor::{Copy, Cut, Paste, SelectAll},
    explorer::{Explorer, ExplorerEvent},
    file_view::{FileEvent, FileView, Preferred, bar},
    links,
    menu::{Choice, Item},
    panes::{FileAct, OnAct},
    theme::{fade, theme},
};

const USUAL_WIDTH: f32 = 256.;
const LEAST_WIDTH: f32 = 160.;
const MOST_WIDTH: f32 = 560.;
/// What the file next to the explorer keeps.
const LEAST_FILE: f32 = 256.;
const EDGE: f32 = 8.;

/// How long the window waits for the last changes to reach T3 Code. GPUI waits no longer than
/// 200 ms.
const LAST_WORDS: Duration = Duration::from_millis(120);

/// A file of a thread.
type Place = (Id, Arc<str>);

struct Open {
    /// The folder that its path starts from.
    root: Arc<str>,
    view: Entity<FileView>,
}

/// What shows of the files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Shown {
    /// The folder that the explorer lists.
    explorer: Option<Arc<str>>,
    file: Option<Place>,
}

#[derive(Default)]
pub(super) struct Files {
    /// By the folders that they list.
    explorers: FxHashMap<Arc<str>, Entity<Explorer>>,
    views: FxHashMap<Place, Open>,
    /// The views, with the one that was shown last at the end.
    recent: Vec<Place>,
    shown: Shown,
    /// How far the agents of the open thread and of the side chat were when the files were read.
    last_work: [Option<(Id, usize)>; 2],
}

/// How wide the explorer next to a file is, in a panel with this width.
fn explorer_width(chosen: Option<f32>, panel: f32) -> f32 {
    let most = (panel - LEAST_FILE).clamp(LEAST_WIDTH, MOST_WIDTH);
    chosen.unwrap_or(USUAL_WIDTH).clamp(LEAST_WIDTH, most).round()
}

impl Root {
    /// Lets links to files open here.
    pub(super) fn follow_links(window: &Window, cx: &mut Context<Self>) {
        let (view, own) = (cx.weak_entity(), window.window_handle());
        links::follow(
            Rc::new(move |url, window, cx| {
                // The click can come from a view that is still being updated, as this one may be.
                let (view, url) = (view.clone(), url.to_owned());
                debug_assert_eq!(window.window_handle(), own);
                window.defer(cx, move |window, cx| {
                    _ = view.update(cx, |this, cx| this.follow_link(&url, None, window, cx));
                });
            }),
            cx,
        );
    }

    /// The folder that the files of the open page are in.
    fn files_root(&self) -> Option<Arc<str>> {
        self.launch().map(|launch| launch.folder().clone())
    }

    /// The part of the panel's tab that shows, if the panel is open.
    pub(super) fn panel_page(&self) -> Option<&Page> {
        self.panels().filter(|panels| panels.is_panel_open)?.layout(Side::Panel).active()
    }

    fn shown_files(&self) -> Shown {
        let Some(root) = self.files_root() else { return Shown::default() };
        match self.panel_page() {
            Some(Page::Explorer) => Shown { explorer: Some(root), file: None },
            Some(Page::File(path)) => Shown {
                explorer: (self.preferences.explorer_open && !is_elsewhere(path)).then_some(root),
                file: Some((self.panel_thread(), path.clone())),
            },
            _ => Shown::default(),
        }
    }

    fn explorer(&self) -> Option<&Entity<Explorer>> {
        self.around.files.explorers.get(self.around.files.shown.explorer.as_ref()?)
    }

    fn file_view(&self, path: &Arc<str>) -> Option<&Entity<FileView>> {
        self.around.files.views.get(&(self.panel_thread(), path.clone())).map(|open| &open.view)
    }

    /// Whether the user can see a part of the panel.
    pub(super) fn is_page_shown(&self, page: &Page, window: &Window) -> bool {
        match page {
            Page::Terminal(terminal) => self.shown(window).contains(terminal),
            Page::Explorer => self.explorer().is_some(),
            page => self.panel_page() == Some(page),
        }
    }

    pub(super) fn focus_file_page(&self, page: &Page, window: &mut Window, cx: &mut Context<Self>) {
        match page {
            Page::Terminal(_) | Page::SideChat(_) | Page::PullRequest(_) => {}
            Page::Explorer => {
                if let Some(explorer) = self.explorer() {
                    explorer.update(cx, |explorer, cx| explorer.focus(window, cx));
                }
            }
            Page::File(path) => {
                if let Some(view) = self.file_view(path) {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
            }
        }
    }

    /// Whether the files have the keys.
    pub(super) fn are_files_focused(&self, window: &Window, cx: &gpui::App) -> bool {
        let shown = &self.around.files.shown;
        let view = shown.file.as_ref().and_then(|place| self.around.files.views.get(place));
        view.is_some_and(|open| open.view.read(cx).is_focused(window, cx))
            || self.explorer().is_some_and(|explorer| explorer.read(cx).is_focused(window, cx))
    }

    /// Makes sure that what shows of the files is there and up to date, and drops what is no longer
    /// needed.
    pub(super) fn arrange_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown_files();
        let before = std::mem::replace(&mut self.around.files.shown, shown.clone());
        if let Some(root) = &shown.explorer {
            let is_new = before.explorer.as_ref() != Some(root);
            match self.around.files.explorers.get(root) {
                Some(explorer) if is_new => explorer.update(cx, |explorer, cx| explorer.refresh(cx)),
                Some(_) => {}
                None => self.add_explorer(root, window, cx),
            }
            if let Some(explorer) = self.explorer().filter(|_| is_new || before.file != shown.file) {
                let path = shown.file.as_ref().map(|(_, path)| path);
                explorer.update(cx, |explorer, cx| explorer.select(path, cx));
            }
        }
        if let (Some(place), Some(root)) = (&shown.file, self.files_root()) {
            // The thread may work in another folder by now.
            let is_outdated = |open: &Open, cx: &gpui::App| open.root != root && !open.view.read(cx).is_pending();
            match self.around.files.views.get(place).filter(|open| !is_outdated(open, cx)) {
                Some(open) if before.file.as_ref() != Some(place) => {
                    open.view.update(cx, |view, cx| view.refresh(window, cx));
                }
                Some(_) => {}
                None => self.add_file_view(place, root, window, cx),
            }
            self.around.files.recent.retain(|known| known != place);
            self.around.files.recent.push(place.clone());
        }
        // Nobody has to wait for what is not seen anymore.
        if let Some(open) = before.file.filter(|place| Some(place) != shown.file.as_ref()) {
            self.save_file(&open, cx);
        }
        self.drop_files(cx);
    }

    fn add_explorer(&mut self, root: &Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let (client, folder) = (self.client.clone(), root.clone());
        let explorer = cx.new(|cx| Explorer::new(client, folder, window, cx));
        cx.subscribe_in(&explorer, window, |this, _, event, window, cx| match event {
            ExplorerEvent::Open { path, is_kept } => this.show_file(path, *is_kept, None, *is_kept, window, cx),
            ExplorerEvent::Menu { path, kind, at } => this.open_entry_menu(path.clone(), *kind, *at, window, cx),
            ExplorerEvent::Used => this.use_files(Page::Explorer, window, cx),
        })
        .detach();
        self.around.files.explorers.insert(root.clone(), explorer);
    }

    fn add_file_view(&mut self, place: &Place, root: Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        let (client, images) = (self.client.clone(), self.images.clone());
        // The server can't look into a thread that it does not have yet.
        let thread = self.open.clone();
        let preferred =
            Preferred { is_rendered: self.preferences.markdown_rendered, wraps: self.preferences.word_wrap };
        let file = (root.clone(), place.1.clone());
        let view = cx.new(|cx| FileView::new(client, images, file, thread, preferred, cx));
        let place_of_it = place.clone();
        cx.subscribe_in(&view, window, move |this, view, event, window, cx| {
            let (thread, path) = &place_of_it;
            match event {
                FileEvent::Edited => {
                    if let Some(panels) = this.around.panels.get_mut(thread)
                        && panels.layout(Side::Panel).tab_of(&Page::File(path.clone())).is_some()
                    {
                        panels.layout_mut(Side::Panel).keep(path);
                    }
                    cx.notify();
                }
                FileEvent::Used => this.use_files(Page::File(path.clone()), window, cx),
                FileEvent::Menu(at) => {
                    if let Some(editor) = view.read(cx).editor().cloned() {
                        this.open_code_menu(editor, *at, window, cx);
                    }
                }
                FileEvent::Bar => cx.notify(),
                FileEvent::Link(url) => this.follow_link(url, Some(folder_of(path)), window, cx),
            }
        })
        .detach();
        self.around.files.views.insert(place.clone(), Open { root, view });
    }

    /// Notices that the user clicked or typed in the files.
    fn use_files(&mut self, page: Page, window: &Window, cx: &mut Context<Self>) {
        self.around.typing_in = Some(page);
        // Otherwise Ctrl+C would copy that instead of what is selected here.
        self.deselect(cx);
        for (_, draft) in self.shown_drafts() {
            draft.editor.update(cx, |editor, cx| editor.deselect(window, cx));
        }
    }

    fn save_file(&self, place: &Place, cx: &mut Context<Self>) {
        if let Some(open) = self.around.files.views.get(place) {
            open.view.update(cx, |view, cx| view.save(cx));
        }
    }

    /// Drops files without a tab, and those that nobody has looked at for long. What is written in
    /// them has to be saved before.
    fn drop_files(&mut self, cx: &mut Context<Self>) {
        let Around { panels, files, .. } = &mut self.around;
        let has_tab = |(thread, path): &Place| {
            panels.get(thread).is_some_and(|panels| panels.layout(Side::Panel).files().any(|file| file == path))
        };
        let old = files.recent.len().saturating_sub(MOST_HIDDEN);
        let (views, shown) = (&files.views, &files.shown.file);
        let is_needed = |index: usize, place: &Place| {
            let is_pending = views.get(place).is_some_and(|open| open.view.read(cx).is_pending());
            is_pending || shown.as_ref() == Some(place) || (index >= old && has_tab(place))
        };
        let needed: Vec<Place> = files
            .recent
            .iter()
            .enumerate()
            .filter(|(index, place)| is_needed(*index, place))
            .map(|(_, p)| p.clone())
            .collect();
        files.views.retain(|place, _| needed.contains(place));
        files.recent = needed;
    }

    /// Takes files out of the panel. What was written in them is saved.
    pub(super) fn close_files(&mut self, pages: &[Page], window: &mut Window, cx: &mut Context<Self>) {
        let had_keys = self.are_files_focused(window, cx);
        let thread = self.panel_thread();
        for page in pages {
            if let Page::File(path) = page {
                self.save_file(&(thread.clone(), path.clone()), cx);
            }
            self.panels_mut().layout_mut(Side::Panel).close(page);
        }
        self.arrange(window, cx);
        if had_keys && !self.are_files_focused(window, cx) {
            self.focus_panel(window, cx);
        }
    }

    /// Drops the files of a thread that is gone.
    pub(super) fn forget_files(&mut self, thread: &Id, cx: &mut Context<Self>) {
        let places: Vec<Place> = self.around.files.views.keys().filter(|(of, _)| of == thread).cloned().collect();
        for place in places {
            self.save_file(&place, cx);
        }
        self.drop_files(cx);
    }

    /// Shows the files of the folder, without one in particular.
    pub(super) fn open_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Next to a file they are already there, or can be.
        if !matches!(self.panel_page(), Some(Page::File(path)) if !is_elsewhere(path)) {
            self.panels_mut().layout_mut(Side::Panel).open_explorer();
        }
        self.show_explorer(window, cx);
    }

    /// Makes sure that the explorer shows, and gives it the keys.
    fn show_explorer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.set_explorer_open(true);
        self.panels_mut().is_panel_open = true;
        self.arrange(window, cx);
        self.around.typing_in = Some(Page::Explorer);
        self.focus_file_page(&Page::Explorer, window, cx);
    }

    fn set_explorer_open(&mut self, is_open: bool) {
        if self.preferences.explorer_open != is_open {
            self.preferences.explorer_open = is_open;
            // If that fails, only the next start shows it as it was before.
            _ = self.preferences.store();
        }
    }

    /// Shows a file in the panel, and some of its lines if they are given.
    fn show_file(
        &mut self,
        path: &Arc<str>,
        is_kept: bool,
        lines: Option<Range<u32>>,
        takes_keys: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let panels = self.panels_mut();
        panels.layout_mut(Side::Panel).open_file(path, is_kept);
        panels.is_panel_open = true;
        self.arrange(window, cx);
        let Some(view) = self.file_view(path).cloned() else { return };
        view.update(cx, |view, cx| {
            if let Some(lines) = lines {
                view.reveal(lines, cx);
            }
            if takes_keys {
                view.focus(window, cx);
            }
        });
        if takes_keys {
            self.around.typing_in = Some(Page::File(path.clone()));
        }
        cx.notify();
    }

    /// Opens a file, a folder or a pull request in the panel, and what else is on the web in the browser. `folder` is where
    /// the link is, for one in a file. Otherwise it starts from the folder of the thread.
    pub(super) fn follow_link(&mut self, url: &str, folder: Option<&str>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(file), Some(root)) = (FileRef::in_link(url), self.files_root()) else {
            // Pull requests of known repositories open next to the thread, unless a key says otherwise.
            let held = window.modifiers();
            let project = self.open.as_ref().and_then(|id| self.shell.thread(id)?.project_id.clone());
            if !(held.secondary(cx) || held.shift || held.alt)
                && let Some(target) = Target::in_link(url, &self.shell.projects, project.as_ref())
                    // That of the open thread is known even if its project does not say where it is from.
                    .or_else(|| self.pull_request().filter(|own| own.is_at(url)))
            {
                return self.open_pull_request(target, window, cx);
            }
            // A file, or a place in the same one, is nothing for the browser.
            if url.contains("://") {
                cx.open_url(url);
            }
            return;
        };
        let path = match folder {
            Some(folder) if !folder.is_empty() && !is_elsewhere(&file.path) => format!("{folder}/{}", file.path),
            _ => file.path.clone(),
        };
        let has_slash = path.ends_with('/');
        let path: Arc<str> = from_root(&root, &path).into();
        let explorer = self.around.files.explorers.get(&root);
        let is_folder = has_slash || explorer.is_some_and(|explorer| explorer.read(cx).is_folder(&path));
        // What covers the thread would cover the file, too.
        self.overlay = None;
        if is_folder || path.is_empty() {
            // Folders elsewhere are not listed.
            if !is_elsewhere(&path) {
                self.reveal_folder(&path, window, cx);
            }
            return;
        }
        let lines = file.line.map(|line| line..file.end_line.unwrap_or(line) + 1);
        self.show_file(&path, true, lines, true, window, cx);
    }

    fn reveal_folder(&mut self, path: &Arc<str>, window: &mut Window, cx: &mut Context<Self>) {
        self.open_files(window, cx);
        if let Some(explorer) = self.explorer().filter(|_| !path.is_empty()) {
            explorer.update(cx, |explorer, cx| explorer.show(path, true, window, cx));
        }
    }

    pub(super) fn act_on_file(&mut self, act: &FileAct, window: &mut Window, cx: &mut Context<Self>) {
        if let FileAct::Folder(path) = act {
            return self.reveal_folder(path, window, cx);
        }
        let Some(Page::File(path)) = self.panel_page().cloned() else { return };
        let Some(view) = self.file_view(&path).cloned() else { return };
        match act {
            FileAct::Folder(_) => {}
            FileAct::Wrap => {
                self.preferences.word_wrap = !self.preferences.word_wrap;
                _ = self.preferences.store();
                let wraps = self.preferences.word_wrap;
                for open in self.around.files.views.values() {
                    open.view.update(cx, |view, cx| view.set_wraps(wraps, window, cx));
                }
            }
            FileAct::Render => {
                view.update(cx, |view, cx| view.toggle_rendered(window, cx));
                let view = view.read(cx);
                // What a drawing shows as is only about that drawing.
                if view.is_markdown() {
                    self.preferences.markdown_rendered = view.is_rendered();
                    _ = self.preferences.store();
                }
            }
            FileAct::Copy => view.update(cx, |view, cx| view.copy(cx)),
            FileAct::Explorer => {
                let had_keys = self.explorer().is_some_and(|explorer| explorer.read(cx).is_focused(window, cx));
                self.set_explorer_open(!self.preferences.explorer_open);
                self.arrange(window, cx);
                if had_keys {
                    self.focus_panel(window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Looks for a file by its name, if the files show.
    pub(super) fn search_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.open_files(window, cx);
        if let Some(explorer) = self.explorer() {
            explorer.update(cx, |explorer, cx| explorer.focus_search(window, cx));
        }
    }

    pub(super) fn handle_files(&mut self, answer: &Answer, window: &mut Window, cx: &mut Context<Self>) {
        match answer {
            Answer::Listed { root, .. } | Answer::Found { root, .. } => {
                if let Some(explorer) = self.around.files.explorers.get(root) {
                    explorer.update(cx, |explorer, cx| explorer.handle(answer, cx));
                }
            }
            Answer::Read { path, .. } => {
                for ((_, of), open) in &self.around.files.views {
                    if of == path {
                        open.view.update(cx, |view, cx| view.handle(answer, window, cx));
                    }
                }
            }
            Answer::Written { write, result } => {
                let places = self.around.files.views.iter().filter(|((_, path), _)| *path == write.path);
                for (_, open) in places {
                    open.view.update(cx, |view, cx| view.handle(answer, window, cx));
                }
                if let Err(problem) = result {
                    self.complain_of_closed(&write.path, problem, cx);
                }
                self.drop_files(cx);
            }
        }
    }

    /// A file that could not be saved says so itself, unless its tab is gone by now. It comes back
    /// when the user opens it again.
    fn complain_of_closed(&mut self, path: &Arc<str>, problem: &files::Problem, cx: &mut Context<Self>) {
        let has_tab =
            self.around.panels.values().any(|panels| panels.layout(Side::Panel).files().any(|file| file == path));
        if !has_tab {
            let reason = format!("{}: {}", name_of(path), problem.reason());
            self.complain(&self.open.clone(), Problem::new("Couldn't save the file", reason), cx);
        }
    }

    /// The agent did something, or the user was elsewhere. Either can have changed files.
    pub(super) fn refresh_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(explorer) = self.explorer() {
            explorer.update(cx, |explorer, cx| explorer.refresh(cx));
        }
        let place = self.around.files.shown.file.as_ref();
        if let Some(open) = place.and_then(|place| self.around.files.views.get(place)) {
            open.view.update(cx, |view, cx| view.refresh(window, cx));
        }
    }

    /// Looks at the files again after the agent has done more.
    pub(super) fn follow_work(
        &mut self,
        key: &Option<Id>,
        work: Option<&(Id, usize)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = usize::from(self.is_side_chat(key));
        if self.around.files.last_work[place].as_ref() != work {
            self.around.files.last_work[place] = work.cloned();
            self.refresh_files(window, cx);
        }
    }

    /// Sends everything that is not saved yet. Returns whether there was anything.
    pub(super) fn save_files(&self, cx: &mut Context<Self>) -> bool {
        let mut is_any = false;
        for open in self.around.files.views.values() {
            is_any |= open.view.read(cx).is_pending();
            open.view.update(cx, |view, cx| view.save(cx));
        }
        is_any
    }

    /// Nothing that was written may get lost when the window closes.
    pub(super) fn save_before_the_end(window: &Window, cx: &mut Context<Self>) {
        cx.on_app_quit(|this, cx| {
            let wait = this.save_files(cx).then(|| cx.background_executor().timer(LAST_WORDS));
            // The window goes meanwhile, and the connection would go with it.
            let client = this.client.clone();
            async move {
                if let Some(wait) = wait {
                    wait.await;
                }
                drop(client);
            }
        })
        .detach();
        let view = cx.weak_entity();
        window.on_window_should_close(cx, move |_, cx| {
            let is_pending = view.update(cx, |this, cx| this.save_files(cx)).unwrap_or_default();
            // Quitting closes the window too, but gives the changes the time that they need.
            if is_pending {
                cx.quit();
            }
            !is_pending
        });
    }

    pub(super) fn lay_out_files_again(&self, window: &Window, cx: &mut Context<Self>) {
        for explorer in self.around.files.explorers.values() {
            explorer.update(cx, |explorer, cx| explorer.lay_out_again(window, cx));
        }
        for open in self.around.files.views.values() {
            open.view.update(cx, |view, cx| view.lay_out_again(window, cx));
        }
    }

    fn open_entry_menu(
        &mut self,
        path: Arc<str>,
        kind: Kind,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let open = (kind == Kind::File).then(|| vec![Item::new(Choice::OpenInNewTab, true)]);
        let copy = vec![
            Item::new(Choice::CopyFilePath, true),
            Item::new(Choice::CopyMention, true),
            Item::new(Choice::AddToChat, true),
        ];
        let choose = move |this: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
            let copy = |text, cx: &mut Context<Self>| cx.write_to_clipboard(ClipboardItem::new_string(text));
            match choice {
                Choice::OpenInNewTab => this.show_file(&path, true, None, true, window, cx),
                Choice::CopyFilePath => copy(whole_path(&this.files_root().unwrap_or_default(), &path), cx),
                Choice::CopyMention => copy(files::mention(&path), cx),
                Choice::AddToChat => {
                    let text = files::mention(&path) + " ";
                    this.draft().editor.clone().update(cx, |editor, cx| editor.append(&text, window, cx));
                    if !this.covers_prompt(window) {
                        this.focus_editor(window, cx);
                    }
                }
                _ => {}
            }
        };
        self.open_menu(at, open.into_iter().chain([copy]).collect(), choose, window, cx);
    }

    fn open_code_menu(
        &mut self,
        editor: Entity<CodeEditor>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (has_selection, can_write) = {
            let editor = editor.read(cx);
            (editor.has_selection(), !editor.is_read_only())
        };
        let choices = vec![
            Item::new(Choice::Cut, has_selection && can_write),
            Item::new(Choice::Copy, has_selection),
            Item::new(Choice::Paste, can_write && cx.read_from_clipboard().is_some()),
            Item::new(Choice::SelectAll, true),
        ];
        let choose = move |_: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
            editor.update(cx, |editor, cx| match choice {
                Choice::Cut => editor.on_cut(&Cut, window, cx),
                Choice::Copy => editor.on_copy(&Copy, window, cx),
                Choice::Paste => editor.on_paste(&Paste, window, cx),
                Choice::SelectAll => editor.on_select_all(&SelectAll, window, cx),
                _ => {}
            });
        };
        self.open_menu(at, vec![choices], choose, window, cx);
    }

    /// How wide the explorer next to the file is.
    pub(super) fn explorer_width(&self, window: &Window) -> f32 {
        explorer_width(self.preferences.explorer_width, self.panel_room(window))
    }

    /// The name of the folder that the files are in.
    fn folder_name(&self) -> SharedString {
        let thread = self.open.as_ref().and_then(|id| self.shell.thread(id));
        let project = thread.map_or_else(|| self.project(), |thread| self.project_of(thread));
        project.map(|project| SharedString::new(&*project.title)).unwrap_or_default()
    }

    /// The open file with the explorer next to it, or only the explorer.
    pub(super) fn files(&self, on_act: &OnAct, window: &Window, cx: &Context<Self>) -> Option<Div> {
        const GROUP: &str = "explorer-edge";
        let content = div().flex().flex_col();
        let project = self.folder_name();
        let path = match self.panel_page()? {
            Page::Terminal(_) | Page::SideChat(_) | Page::PullRequest(_) => return None,
            Page::Explorer => {
                let explorer = self.explorer().map(kept);
                return Some(
                    content
                        .child(bar(&crumbs(&project, ""), on_act))
                        .children(explorer.map(|explorer| div().flex_1().min_h_0().child(explorer))),
                );
            }
            Page::File(path) => path,
        };
        let view = self.file_view(path)?;
        let explorer = self.explorer().map(|explorer| {
            let line = div().absolute().top_0().bottom_0().left_0().w(px(2.));
            let is_held = self.around.holds(Edge::Explorer);
            let edge = div()
                .id(GROUP)
                .group(GROUP)
                .absolute()
                .top_0()
                .bottom_0()
                .left(px(-EDGE / 2.))
                .w(px(EDGE))
                .occlude()
                .cursor(CursorStyle::ResizeColumn)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, event, window, cx| this.hold_edge(Edge::Explorer, event, window, cx)),
                )
                .child(line.left(px(EDGE / 2.)).map(|line| marked(line, GROUP, is_held)));
            div()
                .relative()
                .flex_none()
                .w(px(self.explorer_width(window)))
                .h_full()
                .border_l_1()
                .border_color(fade(theme().border, 0.6))
                .child(kept(explorer))
                .child(edge)
        });
        let crumbs = crumbs(&project, path);
        let bar = view.read(cx).bar(&crumbs, explorer.is_some(), on_act);
        let row = div()
            .flex()
            .flex_1()
            .min_h_0()
            .child(div().flex_1().min_w_0().h_full().child(kept(view)))
            .children(explorer);
        Some(content.child(bar).child(row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_explorer_leaves_room_for_the_file() {
        assert_eq!(explorer_width(None, 540.), 256.);
        assert_eq!(explorer_width(Some(400.), 540.), 284.);
        assert_eq!(explorer_width(Some(900.), 2000.), 560.);
        assert_eq!(explorer_width(Some(20.), 540.), 160.);
        assert_eq!(explorer_width(None, 360.), 160., "even in a panel that is too narrow for both");
    }
}
