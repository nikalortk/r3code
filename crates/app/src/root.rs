//! The window: the sidebar and either a thread or the page that starts one.

mod drafts;
mod files;
mod panels;
mod projects;
mod pull_requests;
mod resize;
mod side_chats;
mod threads;

use std::{rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AnyElement, AnyView, App, AppContext, BoxShadow, ClipboardItem, Context, DismissEvent, Div, DragMoveEvent, Entity,
    ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, MouseButton,
    NavigationDirection, ParentElement, Render, SharedString, StatefulInteractiveElement, StyleRefinement, Styled,
    Task, Window, actions, div, point, prelude::FluentBuilder, px,
};
use r3code_core::{
    add_project::{Cloning, Setup, Sites},
    client::{Changes, Checkout, Client, Command, Connection, Update, Updates},
    edit::Change,
    file_link::FileRef,
    groups::{Filter, Listed, Source},
    history::{Direction, History},
    model::{Environment, Id, ModelSelection, Project, ThreadShell, new_id},
    models::Models,
    preferences::Preferences,
    raster,
    shell::Shell,
    sidebar::{Rest, written_last},
    time::Ts,
    usage::limits::Limits,
};
use rustc_hash::FxHashMap;

use self::{
    drafts::{Draft, Problem},
    panels::Around,
    projects::Adding,
    resize::Drag,
    side_chats::SideChat,
};
use crate::{
    add_project::AddProject,
    art::Artwork,
    assets::{Icon, icon},
    composer::{self, Action, Content, Model, OnPress, Press, Tone, composer},
    confirm::Confirm,
    details,
    editor::{Copy, Cut, Editor, EditorEvent, Paste, SelectAll},
    filter_menu::{FilterEvent, FilterMenu},
    header::{self, header},
    images::{Images, Picture},
    landing::{Place, landing},
    look::Look,
    menu::{Anchor, Choice, Item, Menu},
    model_picker::{self, Chosen, ModelPicker},
    panes::OnAct,
    project_picker::{Picked, ProjectPicker},
    sidebar::{self, DraftCard, Limit, SidebarEvent, SidebarView},
    theme::{BLACK, Fonts, fade, theme},
    thread::{COMPOSER_MARGIN, MenuRequest, Selecting, ThreadView},
    ui,
    usage::{Changed, UsageView},
    viewer::{AddToChat, Gallery, Viewer},
};

/// Most connections are back before anyone needs to know that they were gone.
const PATIENCE: Duration = Duration::from_secs(2);
/// Between a popup and what it belongs to, or the window's edge.
const POPUP_GAP: f32 = 8.;

actions!(
    root,
    [
        NewThread,
        NewThreadWithoutProject,
        ChooseModel,
        ToggleSidebar,
        GoBack,
        GoForward,
        TogglePin,
        ToggleDrawer,
        TogglePanel,
        ToggleDetails,
        MaximizePanel,
        OfferSurfaces,
        CloseTab,
        SearchFiles,
        ToggleUsage,
    ]
);

/// T3 Code's shortcuts.
pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let [new, new_too, without, model, sidebar, back, forward, pin, usage] =
        ["cmd-n", "cmd-shift-o", "cmd-alt-n", "cmd-shift-m", "cmd-b", "cmd-[", "cmd-]", "cmd-shift-p", "cmd-u"];
    #[cfg(not(target_os = "macos"))]
    let [new, new_too, without, model, sidebar, back, forward, pin, usage] = [
        "ctrl-n",
        "ctrl-shift-o",
        "ctrl-alt-n",
        "ctrl-shift-m",
        "ctrl-b",
        "ctrl-[",
        "ctrl-]",
        "ctrl-shift-p",
        "ctrl-u",
    ];
    cx.bind_keys([
        KeyBinding::new(new, NewThread, None),
        KeyBinding::new(new_too, NewThread, None),
        KeyBinding::new(without, NewThreadWithoutProject, None),
        KeyBinding::new(model, ChooseModel, None),
        KeyBinding::new(sidebar, ToggleSidebar, None),
        KeyBinding::new(back, GoBack, None),
        KeyBinding::new(forward, GoForward, None),
        KeyBinding::new(pin, TogglePin, None),
        KeyBinding::new(usage, ToggleUsage, None),
    ]);
    #[cfg(target_os = "macos")]
    let [drawer, panel, details, maximize, offer, close, files] =
        ["cmd-j", "cmd-alt-b", "cmd-shift-b", "cmd-alt-e", "cmd-t", "cmd-w", "cmd-p"];
    #[cfg(not(target_os = "macos"))]
    let [drawer, panel, details, maximize, offer, close, files] =
        ["ctrl-j", "ctrl-alt-b", "ctrl-shift-b", "ctrl-alt-e", "ctrl-t", "ctrl-w", "ctrl-p"];
    cx.bind_keys([
        KeyBinding::new(drawer, ToggleDrawer, None),
        KeyBinding::new(panel, TogglePanel, None),
        KeyBinding::new(details, ToggleDetails, None),
        KeyBinding::new(maximize, MaximizePanel, None),
        KeyBinding::new(offer, OfferSurfaces, None),
        KeyBinding::new(close, CloseTab, None),
        KeyBinding::new(files, SearchFiles, None),
    ]);
}

/// A connection that is gone.
struct Offline {
    reason: SharedString,
    is_shown: bool,
    _wait: Task<()>,
}

/// What is open on top of everything else.
#[derive(Clone)]
enum Overlay {
    /// Pictures of a thread or a prompt.
    Viewer(Entity<Viewer>),
    Projects(Entity<ProjectPicker>),
    AddProject(Entity<AddProject>),
    /// It belongs to the prompt to this thread.
    Models(Entity<ModelPicker>, Option<Id>),
    Menu(Entity<Menu>),
    Filter(Entity<FilterMenu>),
    Confirm(Entity<Confirm>),
    Usage(Entity<UsageView>),
}

pub struct Root {
    client: Client,
    images: Entity<Images>,
    sidebar: Entity<SidebarView>,
    place: sidebar::Place,
    /// The sidebar's edge, while the user drags it.
    drag: Option<Drag>,
    /// Whether the sidebar lies over the page, in a window that is too narrow for both.
    is_sheet_open: bool,
    /// Keeps the keys from the prompt behind the sidebar.
    sheet_focus: FocusHandle,
    preferences: Preferences,
    thread: Entity<ThreadView>,
    side_chat: SideChat,
    overlay: Option<Overlay>,
    /// Whether files are being dragged over the page.
    awaits_drop: bool,
    shell: Arc<Shell>,
    /// What the sidebar lists of that.
    listed: Arc<Listed>,
    environment: Option<Arc<Environment>>,
    models: Arc<Models>,
    /// What projects can be added, and the sites that they can be cloned from.
    setup: Arc<Setup>,
    sites: Arc<Sites>,
    /// Projects that the server is adding.
    adding: Vec<Adding>,
    clones: Arc<[Cloning]>,
    /// What the providers last said of their limits, for the usage page to show at once.
    limits: Option<Arc<Limits>>,
    offline: Option<Offline>,
    /// The open thread. Without one, there is the page for a new thread.
    open: Option<Id>,
    /// The id that the new thread will have. Its terminals use it before it is sent.
    new_thread: Id,
    /// A thread that was just opened, and has to be listed whatever the filter says.
    reveals: Option<Id>,
    /// What was open so far.
    history: History<Option<Id>>,
    /// Threads that are being deleted, and what to open instead of them.
    leaving: FxHashMap<Id, Option<Id>>,
    /// What is being written to each thread, and to the new one.
    drafts: FxHashMap<Option<Id>, Draft>,
    /// The new thread gets the project and model of this one, unless the user picks others.
    example: Option<Arc<ThreadShell>>,
    /// The project that the user picked for the new thread.
    new_project: Option<Id>,
    /// Whether the new thread will have no project, once the server has made room for it.
    awaits_scratch: bool,
    /// The model of the last prompt that was sent.
    last_model: Option<ModelSelection>,
    /// What new threads can start from, by the project's folder.
    checkouts: FxHashMap<Arc<str>, Checkout>,
    /// The folder that was asked about last.
    asked_checkout: Option<Arc<str>>,
    /// What changed in the folders of the threads that were open so far.
    changes: FxHashMap<Arc<str>, Changes>,
    /// The folder whose changes were asked for last, and when the latest run in it had ended.
    asked: Option<(Arc<str>, Option<Ts>)>,
    column: Column,
    /// The drawer and the panel of each thread.
    around: Around,
    look: Look,
    /// The sky on the send button.
    sky: Option<Picture>,
    /// The scale that the artwork is drawn for, unless it has to be drawn again.
    art_scale: Option<f32>,
    _drawing: Task<()>,
}

impl Root {
    pub fn new(
        client: Client,
        mut updates: Updates,
        open: Option<Id>,
        mut look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let images = cx.new(|_| Images::new(client.clone()));
        let preferences = Preferences::load();
        let window_width = window.viewport_size().width.into();
        let place = sidebar::Place::new(window_width, look.text_scale, preferences.sidebar_width);
        let sidebar = cx.new(|cx| SidebarView::new(images.clone(), place, &preferences.searches, window, cx));
        let thread = cx.new(|cx| ThreadView::new(client.clone(), images.clone(), header::HEIGHT, cx));
        let side_chat = SideChat::new(client.clone(), images.clone(), cx);
        cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
            SidebarEvent::Open(id) => this.open(Some(id.clone()), window, cx),
            SidebarEvent::OpenPullRequest(id) => this.open_pull_request_of(id, window, cx),
            SidebarEvent::OpenDraft => this.open(None, window, cx),
            SidebarEvent::NewThread { is_here } => this.start(*is_here, window, cx),
            SidebarEvent::Filter => this.open_filter(window, cx),
            SidebarEvent::ShowAll(limit) => {
                let mut filter = this.preferences.filter.clone();
                match limit {
                    Limit::Projects => filter.projects.clear(),
                    Limit::Environments => filter.excluded_environments.clear(),
                }
                this.set_filter(filter, window, cx);
            }
            SidebarEvent::Go(direction) => this.go(*direction, window, cx),
            SidebarEvent::Usage => this.open_usage(window, cx),
            SidebarEvent::Menu { thread, at } => {
                let is_sheet_open = this.is_sheet_open;
                this.open_thread_menu(thread.clone(), *at, window, cx);
                // The menu belongs to the list, which stays below it.
                this.is_sheet_open = is_sheet_open;
            }
            SidebarEvent::Renamed { thread, title, has_keys } => {
                if let Some(title) = title {
                    this.edit(thread.clone(), Change::Rename(title.clone()), cx);
                }
                if *has_keys {
                    this.focus_back(window, cx);
                }
            }
            // Otherwise Ctrl+C would copy that instead of the search.
            SidebarEvent::Searching => this.deselect(cx),
            SidebarEvent::Search(query) => this.client.send(Command::Search(query.clone())),
            SidebarEvent::Searched(query) => {
                if this.preferences.remember_search(query) {
                    this.store_searches(cx);
                }
            }
            SidebarEvent::ForgetSearches => {
                this.preferences.searches.clear();
                this.store_searches(cx);
            }
            SidebarEvent::LeaveSearch => this.focus_editor(window, cx),
        })
        .detach();
        Self::follow_view(&thread, window, cx);
        Self::follow_view(&side_chat.thread, window, cx);
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() && matches!(this.overlay, Some(Overlay::Menu(_))) {
                this.close_overlay(window, cx);
            }
            if !window.is_window_active() {
                this.drop_sidebar(window, cx);
                this.drop_edge(cx);
            }
            this.sidebar.update(cx, |sidebar, cx| sidebar.visit(window, cx));
            this.follow_shell(cx);
            if window.is_window_active() {
                this.refresh_files(window, cx);
            } else {
                this.save_files(cx);
            }
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, cx| this.arrange(window, cx)).detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            if this.look.set_system(window.appearance()) {
                this.change_look(window, cx);
            }
        })
        .detach();
        if let Some(mut choices) = look.later() {
            cx.spawn_in(window, async move |this, cx| {
                while let Some(choice) = choices.recv().await {
                    let change = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.look.choose(choice);
                        this.change_look(window, cx);
                    };
                    if this.update_in(cx, change).is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
        let mut root = Self {
            client,
            images,
            sidebar,
            place,
            drag: None,
            is_sheet_open: false,
            sheet_focus: cx.focus_handle(),
            preferences,
            thread,
            side_chat,
            overlay: None,
            awaits_drop: false,
            shell: Arc::default(),
            listed: Arc::default(),
            environment: None,
            models: Arc::default(),
            setup: Arc::default(),
            sites: Arc::default(),
            adding: Vec::new(),
            clones: Arc::default(),
            limits: None,
            offline: None,
            open: None,
            new_thread: new_id(),
            reveals: None,
            history: History::new(open.clone()),
            leaving: FxHashMap::default(),
            drafts: FxHashMap::default(),
            example: None,
            new_project: None,
            awaits_scratch: false,
            last_model: None,
            checkouts: FxHashMap::default(),
            asked_checkout: None,
            changes: FxHashMap::default(),
            asked: None,
            column: Column::default(),
            around: Around::new(cx),
            sky: None,
            art_scale: None,
            _drawing: Task::ready(()),
            look,
        };
        Self::follow_links(window, cx);
        Self::save_before_the_end(window, cx);
        root.show(open, window, cx);
        root.fit_column(window, cx);
        // The server is often faster than the window. Its answers show in the first frame then.
        root.handle_ready(&mut updates, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = updates.next().await {
                let handled = this.update_in(cx, |this, window, cx| {
                    this.handle(first, window, cx);
                    this.handle_ready(&mut updates, window, cx);
                });
                if handled.is_err() {
                    return;
                }
            }
        })
        .detach();
        root
    }

    /// Does what the user wants in a thread, on the page or in the panel.
    fn follow_view(view: &Entity<ThreadView>, window: &Window, cx: &mut Context<Self>) {
        cx.subscribe_in(view, window, |this, view, gallery: &Gallery, window, cx| {
            this.view(this.key_of_view(view), gallery, window, cx);
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, _: &Selecting, window, cx| {
            // Only one thing is selected at a time.
            for other in [&this.thread, &this.side_chat.thread].into_iter().filter(|other| *other != view) {
                other.update(cx, |thread, cx| thread.deselect(cx));
            }
            if let Some(draft) = this.drafts.get(&this.key_of_view(view)) {
                draft.editor.clone().update(cx, |editor, cx| editor.deselect(window, cx));
            }
        })
        .detach();
        cx.subscribe_in(view, window, |this, view, MenuRequest { at, url }, window, cx| {
            let links = url.iter().flat_map(|url| {
                let is_file = FileRef::in_link(url).is_some();
                let open = if is_file { Choice::OpenFile(url.clone()) } else { Choice::OpenLink(url.clone()) };
                [open, Choice::CopyLink(url.clone())]
            });
            let links = links.map(|choice| Item::new(choice, true)).collect();
            let has_selection = view.read(cx).has_selection();
            let groups = vec![links, vec![Item::new(Choice::Copy, has_selection), Item::new(Choice::SelectAll, true)]];
            let view = view.clone();
            let choose =
                move |this: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| match choice {
                    Choice::OpenFile(url) => this.follow_link(url, None, window, cx),
                    choice => choose_in_thread(&view, choice, window, cx),
                };
            this.open_menu(*at, groups, choose, window, cx);
        })
        .detach();
    }

    /// The thread that a view shows.
    fn key_of_view(&self, view: &Entity<ThreadView>) -> Option<Id> {
        if *view == self.side_chat.thread { self.side_chat.open.clone() } else { self.open.clone() }
    }

    fn deselect(&self, cx: &mut Context<Self>) {
        for view in [&self.thread, &self.side_chat.thread] {
            view.update(cx, |thread, cx| thread.deselect(cx));
        }
    }

    /// The view in which something is selected, or in which the user has clicked last.
    fn selecting_view(&self, cx: &App) -> Option<&Entity<ThreadView>> {
        [&self.thread, &self.side_chat.thread].into_iter().find(|view| view.read(cx).is_selecting())
    }

    /// Everything that is ready shows in the same frame.
    fn handle_ready(&mut self, updates: &mut Updates, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(update) = updates.ready() {
            self.handle(update, window, cx);
        }
    }

    fn handle(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        // Programs can write a lot, and only their terminal changes then.
        if let Update::Terminal(key, event) = update {
            return self.handle_terminal(&key, event, window, cx);
        }
        match update {
            Update::Connection(Connection::Online(environment)) => {
                self.set_offline(None, cx);
                if let Some(Overlay::Usage(usage)) = &self.overlay {
                    let environment = Some(environment.clone());
                    usage.update(cx, |usage, cx| usage.set_environment(environment, cx));
                }
                self.environment = Some(environment);
                self.list(window, cx);
                for view in self.pull_request_views() {
                    view.update(cx, |view, cx| view.reconnected(cx));
                }
            }
            Update::Connection(Connection::Offline(reason)) => self.set_offline(Some(reason.into()), cx),
            Update::Shell(shell) => {
                self.shell = shell;
                self.list(window, cx);
                if self.example.is_none() {
                    self.example = written_last(&self.shell).cloned();
                }
                self.follow_shell(cx);
                self.follow_project();
                self.follow_side_chats(window, cx);
                for view in self.pull_request_views() {
                    view.update(cx, |view, cx| view.follow(&self.shell, cx));
                }
                self.open_added(window, cx);
            }
            Update::PullRequest { reference, part, content } => {
                if let Some(view) = self.pull_request_view(&reference) {
                    view.update(cx, |view, cx| view.set_part(&part, content, cx));
                }
            }
            Update::PullRequestChanged { change, result } => {
                if let Some(view) = self.pull_request_view(&change.reference) {
                    view.update(cx, |view, cx| view.changed(&change, result, window, cx));
                }
            }
            Update::Diff(request, event) => {
                if let Some(view) = self.pull_request_view(&request.reference) {
                    view.update(cx, |view, cx| view.set_diff(&request, event, cx));
                }
            }
            Update::Setup(setup) => {
                if let Some(Overlay::AddProject(dialog)) = &self.overlay {
                    dialog.update(cx, |dialog, cx| dialog.set_setup(setup.clone(), cx));
                }
                self.setup = setup;
            }
            Update::Answered(ask, answer) => self.answered(&ask, answer, window, cx),
            Update::Clones(clones) => self.set_clones(clones, cx),
            Update::Thread(update) => {
                let key = Some(update.id.clone());
                self.follow_work(&key, update.last_work.as_ref(), window, cx);
                self.view_of(&key).clone().update(cx, |thread, cx| thread.update(update, cx));
            }
            Update::Files(answer) => self.handle_files(&answer, window, cx),
            Update::Image(request, pixels) => {
                self.images.update(cx, |images, cx| images.insert(request, pixels, window, cx));
            }
            Update::File { asset, file } => self.add_loaded(&asset, &file, window, cx),
            Update::Changes { folder, changes } => {
                match changes {
                    Some(changes) => self.changes.insert(folder, changes),
                    None => self.changes.remove(&folder),
                };
            }
            Update::Models(models) => {
                if let Some(Overlay::Models(picker, _)) = &self.overlay {
                    picker.update(cx, |picker, cx| picker.set_models(models.clone(), cx));
                }
                self.models = models;
                self.list(window, cx);
                self.send_if_ready(window, cx);
            }
            Update::Usage { window, summary, is_final } => {
                if let Some(Overlay::Usage(usage)) = &self.overlay {
                    usage.update(cx, |usage, cx| usage.set_usage(&window, summary, is_final, cx));
                }
            }
            Update::Limits(limits) => {
                if let Ok(limits) = &limits {
                    self.limits = Some(limits.clone());
                }
                if let Some(Overlay::Usage(usage)) = &self.overlay {
                    usage.update(cx, |usage, cx| usage.set_limits(limits, cx));
                }
            }
            Update::Uploaded { id, result } => self.uploaded(&id, result),
            Update::Sent { prompt, result } => self.sent(&prompt, result, window, cx),
            Update::Edited { edit, result } => self.edited(&edit, result, window, cx),
            Update::Checkout { folder, checkout } => self.set_checkout(folder, checkout, window, cx),
            Update::Scratch(project) => self.set_scratch(project, cx),
            Update::Found { query, matches } => {
                self.sidebar.update(cx, |sidebar, cx| sidebar.set_found(&query, matches, cx));
            }
            Update::NotPinned { is_pinned, reason } => {
                let title = if is_pinned { "Failed to pin project" } else { "Failed to unpin project" };
                self.complain(&self.open.clone(), Problem::new(title, reason), cx);
            }
            Update::Terminals(listed) => self.follow_terminals(listed, window, cx),
            Update::NotClosed(reason) => {
                self.complain(&self.open.clone(), Problem::new("Couldn't close the terminal", reason), cx);
            }
            Update::Terminal(..) => {}
            Update::Item { thread, item, content } => {
                let view = self.view_of(&Some(thread)).clone();
                view.update(cx, |thread, cx| thread.set_content(&item, content, cx));
            }
        }
        cx.notify();
    }

    /// Works out what the sidebar lists.
    fn list(&mut self, window: &Window, cx: &mut Context<Self>) {
        let sources = self.environment.iter();
        let sources =
            sources.map(|environment| Source { environment: environment.clone(), models: self.models.clone() });
        let mut listed = Listed::new(self.shell.clone(), sources.collect(), self.preferences.filter.clone());
        // Which threads are without a project is only known once the models are here.
        let revealed = self.reveals.as_ref().filter(|_| self.models.is_known()).and_then(|id| self.shell.thread(id));
        if let Some(thread) = revealed {
            self.reveals = None;
            if let Some(filter) = listed.reveal(thread) {
                self.preferences.filter = filter.clone();
                _ = self.preferences.store();
                listed = Listed::new(listed.all, listed.sources, filter);
            }
        }
        self.listed = Arc::new(listed);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_listed(self.listed.clone(), window, cx));
        if let Some(Overlay::Filter(menu)) = &self.overlay {
            menu.update(cx, |menu, cx| menu.set_listed(self.listed.clone(), cx));
        }
    }

    /// Changes what the sidebar lists.
    fn set_filter(&mut self, filter: Filter, window: &Window, cx: &mut Context<Self>) {
        self.preferences.filter = filter;
        // If that fails, only the next start lists what it did before.
        _ = self.preferences.store();
        self.list(window, cx);
        self.sidebar.update(cx, |sidebar, _| sidebar.scroll_to_start());
        cx.notify();
    }

    fn store_searches(&self, cx: &mut Context<Self>) {
        // If that fails, only the next start has the searches from before.
        _ = self.preferences.store();
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_recent(&self.preferences.searches, cx));
    }

    fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (images, listed, place) = (self.images.clone(), self.listed.clone(), self.place);
        let menu = cx.new(|cx| FilterMenu::new(images, listed, place, window, cx));
        cx.subscribe_in(&menu, window, Self::dismiss).detach();
        cx.subscribe_in(&menu, window, |this, _, event, window, cx| match event {
            FilterEvent::Set(filter) => this.set_filter(filter.clone(), window, cx),
            FilterEvent::AddProject => this.open_add_project(window, cx),
            FilterEvent::Pin { project, is_pinned } => this.pin_project(project, *is_pinned),
        })
        .detach();
        self.show_overlay(Overlay::Filter(menu), cx);
    }

    /// Pins all folders of a project, or none.
    fn pin_project(&self, project: &str, is_pinned: bool) {
        for member in self.listed.group(project).into_iter().flat_map(|group| &group.members) {
            self.client.send(Command::Pin { project: member.id.clone(), is_pinned });
        }
    }

    /// Starts a new thread. That needs no dialog if only one project is listed, or if it is for
    /// the project that the user is in.
    fn start(&mut self, is_here: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_project().filter(|project| project.archived_at.is_none());
        let project = if is_here { current } else { self.listed.only_project(current) };
        match project.map(|project| project.id.clone()) {
            Some(project) => self.start_in(Some(project), window, cx),
            None => self.pick_project(window, cx),
        }
    }

    /// The project of the open thread, or of the new one.
    fn current_project(&self) -> Option<&Arc<Project>> {
        match self.open.as_ref().and_then(|id| self.shell.thread(id)) {
            Some(thread) => self.project_of(thread),
            None => self.project(),
        }
    }

    fn set_offline(&mut self, reason: Option<SharedString>, cx: &mut Context<Self>) {
        match (reason, &mut self.offline) {
            (Some(reason), Some(offline)) => offline.reason = reason,
            (Some(reason), offline) => {
                let wait = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PATIENCE).await;
                    _ = this.update(cx, |this, cx| this.show_notice(true, cx));
                });
                *offline = Some(Offline { reason, is_shown: false, _wait: wait });
            }
            (None, offline) => {
                *offline = None;
                self.show_notice(false, cx);
            }
        }
    }

    fn show_notice(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        if let Some(offline) = &mut self.offline {
            offline.is_shown = is_shown;
        }
        self.fit_composer(cx);
        cx.notify();
    }

    /// What the sidebar takes from the page. Nothing, while it is hidden or lies over the page.
    fn docked_width(&self) -> f32 {
        match &self.drag {
            Some(drag) => drag.shown(),
            None if self.preferences.sidebar_open && !self.place.is_sheet() => self.place.width(),
            None => 0.,
        }
    }

    fn is_sidebar_shown(&self) -> bool {
        if self.place.is_sheet() { self.is_sheet_open } else { self.preferences.sidebar_open }
    }

    fn toggle_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Some(Overlay::Filter(_))) {
            // The button that it belongs to goes.
            self.close_overlay(window, cx);
        }
        if self.place.is_sheet() {
            // A wider window still has the sidebar that the user chose there.
            if self.is_sheet_open {
                self.close_sheet(window, cx);
            } else {
                self.overlay = None;
                self.is_sheet_open = true;
                window.focus(&self.sheet_focus, cx);
                cx.notify();
            }
            return;
        }
        self.drag = None;
        self.preferences.sidebar_open = !self.preferences.sidebar_open;
        // If that fails, only the next start shows the sidebar as it was before.
        _ = self.preferences.store();
        self.fit_column(window, cx);
        cx.notify();
    }

    fn close_sheet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_sheet_open {
            self.is_sheet_open = false;
            self.focus_back(window, cx);
            cx.notify();
        }
    }

    /// Lets the user write, unless the sidebar covers the prompt.
    fn focus_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_sheet_open {
            window.focus(&self.sheet_focus, cx);
        } else {
            self.draft().editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
        }
    }

    /// Where the title begins in the bar above the page.
    fn title_left(&self) -> f32 {
        if self.docked_width() > 0. { 20. } else { sidebar::AFTER_TOGGLE }
    }

    /// Finds the place for the thread's column in the window.
    fn fit_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = window.viewport_size();
        let chosen = self.preferences.sidebar_width;
        let mut place = sidebar::Place::new(viewport.width.into(), self.look.text_scale, chosen);
        if place.is_sheet() {
            self.drag = None;
        } else if let Some(drag) = &self.drag {
            place = sidebar::Place::Docked(drag.width);
        }
        if self.place != place {
            let is_moved = self.place.is_sheet() != place.is_sheet();
            self.place = place;
            self.sidebar.update(cx, |sidebar, cx| sidebar.set_place(place, cx));
            match &self.overlay {
                // The button that it belongs to may be hidden now.
                Some(Overlay::Filter(_)) if is_moved => self.close_overlay(window, cx),
                Some(Overlay::Filter(menu)) => menu.update(cx, |menu, cx| menu.set_place(place, cx)),
                _ => {}
            }
            if !place.is_sheet() {
                self.close_sheet(window, cx);
            }
            cx.notify();
        }
        let width = f32::from(viewport.width) - self.docked_width() - self.panel_width(window);
        let height = self.page_height(window, cx);
        let has_room = Column::has_room(width, height);
        let thread = self.panel_thread();
        let panels = self.around.panels.get_mut(&thread);
        let has_card = panels.map_or(has_room, |panels| {
            panels.settle_card(has_room);
            has_room && panels.shows_card(true)
        });
        let column = Column::new(width, has_room, has_card);
        if self.column != column {
            self.column = column;
            self.thread.update(cx, |thread, cx| thread.set_column(column.left, column.width, cx));
            self.fit_editor(window, cx);
            cx.notify();
        }
        let column = self.panel_extent(window).map_or(self.side_chat.column, |(_, width)| Column::without_card(width));
        if self.side_chat.column != column {
            self.side_chat.column = column;
            self.side_chat.thread.update(cx, |thread, cx| thread.set_column(column.left, column.width, cx));
            self.fit_editor(window, cx);
            cx.notify();
        }
        self.fit_pull_request(window, cx);
        // A hidden field can't keep the keys.
        if !self.is_sidebar_shown() && self.sidebar.update(cx, |sidebar, cx| sidebar.is_search_focused(window, cx)) {
            self.focus_editor(window, cx);
        }
    }

    /// The open thread and the side chat next to it, each with what is being written there.
    fn shown_drafts(&self) -> impl Iterator<Item = (&Option<Id>, &Draft)> {
        let side_chat = Some(&self.side_chat.open).filter(|key| key.is_some());
        [Some(&self.open), side_chat].into_iter().flatten().filter_map(|key| self.drafts.get_key_value(key))
    }

    fn fit_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (key, draft) in self.shown_drafts() {
            let width = composer::text_width(self.column_of(key).width);
            draft.editor.update(cx, |editor, cx| editor.set_width(width, window, cx));
        }
        self.fit_composer(cx);
    }

    /// Tells the threads that show how much room their composers need.
    fn fit_composer(&mut self, cx: &mut Context<Self>) {
        let is_offline = self.offline.as_ref().is_some_and(|offline| offline.is_shown);
        for (key, draft) in self.shown_drafts() {
            let has_notice = is_offline || draft.problem.is_some() || self.clone_at(key).is_some();
            let notice = if has_notice { composer::NOTICE } else { 0. };
            let height = self.composer_height(key, cx) + notice;
            self.view_of(key).update(cx, |thread, cx| thread.set_composer(height, cx));
        }
    }

    fn composer_height(&self, key: &Option<Id>, cx: &App) -> f32 {
        let Draft { editor, files, references, .. } = &self.drafts[key];
        composer::height(self.column_of(key).width, editor.read(cx), files, references)
    }

    /// Says what went wrong, or that the connection is gone.
    fn notice(&self, key: &Option<Id>, on_press: &OnPress) -> Option<Div> {
        let width = self.column_of(key).width;
        if let Some(problem) = &self.drafts[key].problem {
            let on_press = on_press.clone();
            let dismiss = composer::notice_button("dismiss", "Dismiss")
                .on_click(move |_, window, cx| on_press(&Press::Dismiss, window, cx));
            let (title, reason) = (problem.title.clone(), problem.reason.clone());
            return Some(composer::notice(width, (Tone::Problem, Icon::CircleAlert), title, reason, [dismiss]));
        }
        let Some(offline) = self.offline.as_ref().filter(|offline| offline.is_shown) else {
            return self.clone_at(key).map(|clone| self.clone_notice(clone, on_press));
        };
        let title = match &self.environment {
            Some(environment) => format!("{} is reconnecting", environment.label).into(),
            None => "Connecting to T3 Code".into(),
        };
        let client = self.client.clone();
        let retry =
            composer::notice_button("reconnect", "Retry now").on_click(move |_, _, _| client.send(Command::Reconnect));
        Some(composer::notice(width, (Tone::Warning, Icon::WifiOff), title, offline.reason.clone(), [retry]))
    }

    fn open(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        self.hold_prompts();
        self.close_sheet(window, cx);
        // What is already open stays as it is. The client would not send it again.
        if self.open == id
            && let Some(draft) = self.drafts.get(&id)
        {
            draft.editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            return;
        }
        self.history.push(id.clone());
        self.show(id, window, cx);
    }

    /// Goes to what was open before, or to what was open before going back.
    fn go(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        while self.history.go(direction) {
            // Instead of a thread that is gone by now, there is the page for a new one.
            let gone = self.history.current().clone().filter(|id| self.is_gone(id));
            if gone.is_some() {
                self.history.replace(&gone, &None);
            }
            // If that page is already open, the step goes on to what comes after it.
            if *self.history.current() != self.open {
                self.overlay = None;
                self.close_sheet(window, cx);
                self.show(self.history.current().clone(), window, cx);
                return;
            }
        }
        self.follow_history(cx);
    }

    /// Whether a thread was archived or deleted. Nothing is, before the server has listed them.
    fn is_gone(&self, id: &Id) -> bool {
        !self.shell.projects.is_empty() && self.shell.thread(id).is_none()
    }

    /// Tells the sidebar's buttons whether they lead anywhere.
    fn follow_history(&self, cx: &mut Context<Self>) {
        let [back, forward] = [Direction::Back, Direction::Forward].map(|direction| self.history.can_go(direction));
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_steps(back, forward, cx));
    }

    /// Nothing is sent by itself any more once the user goes somewhere else.
    fn hold_prompts(&mut self) {
        for draft in self.drafts.values_mut() {
            draft.is_eager = false;
        }
    }

    /// Shows what is the current place in the history.
    fn show(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        self.hold_prompts();
        self.client.send(Command::Open(id.clone()));
        self.thread.update(cx, |thread, cx| thread.show(id.clone(), cx));
        self.reveals = id.clone();
        self.open = id;
        self.asked = None;
        self.list(window, cx);
        self.open_editor(window, cx);
        self.arrange(window, cx);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_open(self.open.clone(), window, cx));
        self.follow_history(cx);
        self.follow_shell(cx);
        self.follow_project();
        cx.notify();
    }

    /// Shows pictures of a thread. They can be added to the prompt there.
    fn view(&mut self, key: Option<Id>, gallery: &Gallery, window: &mut Window, cx: &mut Context<Self>) {
        let viewer = cx.new(|cx| Viewer::new(self.images.clone(), gallery.clone(), window, cx));
        cx.subscribe_in(&viewer, window, Self::dismiss).detach();
        cx.subscribe(&viewer, move |this, _, picture: &AddToChat, cx| this.add_picture(&key, picture, cx)).detach();
        self.show_overlay(Overlay::Viewer(viewer), cx);
    }

    fn show_overlay(&mut self, overlay: Overlay, cx: &mut Context<Self>) {
        // It would hide what just opened, unless that belongs to it.
        self.is_sheet_open &= matches!(overlay, Overlay::Filter(_));
        self.overlay = Some(overlay);
        cx.notify();
    }

    fn dismiss<T: 'static>(&mut self, _: &Entity<T>, _: &DismissEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.close_overlay(window, cx);
    }

    fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.overlay = None;
        self.focus_back(window, cx);
        cx.notify();
    }

    /// Asks which project a new thread is for.
    fn pick_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_project().map(|project| project.id.clone());
        let computer = self.environment.as_ref().map(|_| "Local".into());
        let (images, shell, models) = (self.images.clone(), self.shell.clone(), self.models.clone());
        let picker = cx.new(|cx| ProjectPicker::new(images, computer, &shell, &models, current, window, cx));
        cx.subscribe_in(&picker, window, Self::dismiss).detach();
        cx.subscribe_in(&picker, window, |this, _, picked, window, cx| {
            this.close_overlay(window, cx);
            match picked {
                Picked::Project(project) => this.start_in(Some(project.clone()), window, cx),
                Picked::Without => this.start_in(None, window, cx),
                Picked::Add => this.open_add_project(window, cx),
            }
        })
        .detach();
        self.show_overlay(Overlay::Projects(picker), cx);
    }

    /// What the agents cost and used, and how much of their limits is left.
    fn open_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (client, environment, limits) = (self.client.clone(), self.environment.clone(), self.limits.clone());
        let preferences = self.preferences.usage.clone();
        let usage = cx.new(|cx| UsageView::new(client, environment, limits, preferences, window, cx));
        cx.subscribe_in(&usage, window, Self::dismiss).detach();
        cx.subscribe(&usage, |this, _, Changed(preferences), _| {
            this.preferences.usage = preferences.clone();
            _ = this.preferences.store();
        })
        .detach();
        self.show_overlay(Overlay::Usage(usage), cx);
    }

    fn toggle_usage(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.overlay {
            Some(Overlay::Usage(_)) => self.close_overlay(window, cx),
            _ => self.open_usage(window, cx),
        }
    }

    fn open_models(&mut self, key: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let (models, model, access) = (self.models.clone(), self.model(&key), self.access(&key));
        let picker = cx.new(|cx| ModelPicker::new(models, model, access, window, cx));
        cx.subscribe_in(&picker, window, Self::dismiss).detach();
        let chosen = key.clone();
        cx.subscribe(&picker, move |this, _, Chosen(model), cx| this.set_model(&chosen, model.clone(), cx)).detach();
        self.show_overlay(Overlay::Models(picker, key), cx);
    }

    fn open_menu(
        &mut self,
        at: impl Into<Anchor>,
        groups: Vec<Vec<Item>>,
        choose: impl Fn(&mut Self, &Choice, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| Menu::new(at.into(), groups, window, cx));
        cx.subscribe_in(&menu, window, Self::dismiss::<Menu>).detach();
        cx.subscribe_in(&menu, window, move |this, _, choice: &Choice, window, cx| {
            if !choice.stays() {
                this.close_overlay(window, cx);
            }
            choose(this, choice, window, cx);
        })
        .detach();
        self.show_overlay(Overlay::Menu(menu), cx);
    }

    /// What is on top of everything else, in its place. `top` is where the composer begins.
    fn overlay(&self, top: f32, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let (picker, key) = match self.overlay.clone()? {
            Overlay::Viewer(viewer) => return Some(viewer.into_any_element()),
            Overlay::Projects(picker) => return Some(picker.into_any_element()),
            Overlay::AddProject(dialog) => return Some(dialog.into_any_element()),
            Overlay::Menu(menu) => return Some(menu.into_any_element()),
            Overlay::Filter(menu) => return Some(menu.into_any_element()),
            Overlay::Confirm(confirm) => return Some(confirm.into_any_element()),
            Overlay::Usage(usage) => return Some(usage.into_any_element()),
            Overlay::Models(picker, key) => (picker, key),
        };
        let sidebar = self.docked_width();
        let viewport = window.viewport_size();
        let column = self.column_of(&key);
        let (page, top) = match self.panel_extent(window).filter(|_| self.is_side_chat(&key)) {
            Some((left, _)) => (left, f32::from(viewport.height) - COMPOSER_MARGIN - self.composer_height(&key, cx)),
            None => (sidebar, top),
        };
        let right = page + column.left + column.width - composer::MODEL_RIGHT;
        // In a narrow window it covers some of the sidebar instead of being cut off.
        let furthest = f32::from(viewport.width) - model_picker::WIDTH - POPUP_GAP;
        let left = (right - model_picker::WIDTH).max(sidebar + POPUP_GAP).min(furthest);
        // It is above the composer. In a low window it moves down over it instead of getting smaller.
        let height = model_picker::HEIGHT.min(f32::from(viewport.height) - 2. * POPUP_GAP);
        let place = div()
            .absolute()
            .left(px(left))
            .top(px((top - POPUP_GAP - height).max(POPUP_GAP)))
            .w(px(model_picker::WIDTH))
            .h(px(height));
        let close = cx.listener(|this, _, window, cx| this.close_overlay(window, cx));
        let behind = div().absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, close);
        let place = place.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        Some(behind.child(place.child(picker)).into_any_element())
    }

    /// The sidebar over the page, as long as the window is too narrow for both.
    fn sheet(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let shadow = BoxShadow {
            color: fade(BLACK, 0.05),
            offset: point(px(0.), px(10.)),
            blur_radius: px(15.),
            spread_radius: px(-3.),
            inset: false,
        };
        let sheet = div()
            .w(px(self.place.width()))
            .h_full()
            .shadow(vec![shadow])
            // A press inside must not reach what is behind it.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(kept(&self.sidebar));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.sheet_focus)
            .bg(fade(theme().background, 0.6))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close_sheet(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close_sheet(window, cx)))
            .child(sheet)
    }

    /// Goes on with what was already written to the open thread.
    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side_chat = self.side_chat.open.clone();
        self.drafts.retain(|key, draft| draft.is_needed(cx) || key.is_some() && *key == side_chat);
        if !self.drafts.contains_key(&None) {
            self.example = written_last(&self.shell).cloned();
        }
        self.tell_sidebar(cx);
        self.ensure_draft(&self.open.clone(), window, cx);
        self.focus_editor(window, cx);
        self.fit_editor(window, cx);
    }

    /// Makes room for what the user will write to a thread, unless there is something already.
    fn ensure_draft(&mut self, key: &Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        if !self.drafts.contains_key(key) {
            let editor = cx.new(|cx| Editor::new(window, cx));
            cx.observe(&editor, |this, _, cx| this.fit_composer(cx)).detach();
            let thread = key.clone();
            cx.subscribe_in(&editor, window, move |this, editor, event, window, cx| match event {
                EditorEvent::Submit => this.submit(&thread, window, cx),
                EditorEvent::Files(files) => this.attach_pasted(thread.clone(), files.clone(), cx),
                EditorEvent::Used => this.deselect(cx),
                EditorEvent::Menu(at) => {
                    let draft = editor.read(cx).draft();
                    let (has_text, has_selection) = (!draft.text().is_empty(), !draft.selection().is_empty());
                    let choices = vec![
                        Item::new(Choice::Cut, has_selection),
                        Item::new(Choice::Copy, has_selection),
                        Item::new(Choice::Paste, cx.read_from_clipboard().is_some()),
                        Item::new(Choice::SelectAll, has_text),
                    ];
                    let editor = editor.clone();
                    let choose = move |_: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
                        choose_in_prompt(&editor, choice, window, cx);
                    };
                    this.open_menu(*at, vec![choices], choose, window, cx);
                }
            })
            .detach();
            self.drafts.insert(key.clone(), Draft::new(editor));
        }
    }

    /// Lists what is not sent yet in the sidebar.
    fn tell_sidebar(&self, cx: &mut Context<Self>) {
        let draft = self.drafts.get(&None).filter(|draft| !draft.is_blank(cx)).map(|draft| {
            let project = self.project().cloned();
            let text = draft.editor.read(cx).draft().text().trim().lines().next().unwrap_or_default();
            let file = || draft.files.first().map(|attached| ui::shared(&attached.file.name)).unwrap_or_default();
            DraftCard { project, text: if text.is_empty() { file() } else { SharedString::new(text) } }
        });
        let written = self.drafts.iter().filter(|(_, draft)| !draft.is_blank(cx));
        let unsent = written.filter_map(|(thread, _)| thread.clone()).collect();
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_drafts(draft, unsent, cx));
    }

    /// Tells the open thread what the list of threads knows about it.
    fn follow_shell(&mut self, cx: &mut Context<Self>) {
        let shell = self.open.as_ref().and_then(|id| self.shell.thread(id));
        let folder = self.open.as_ref().and_then(|id| self.shell.folder(id)).cloned();
        let rest = shell.and_then(|thread| Rest::of(thread, self.sidebar.read(cx).visits(), Ts::now()));
        let changed = folder.clone().map(|folder| (folder, shell.and_then(|thread| thread.latest_run_completed_at)));
        self.thread.update(cx, |thread, cx| {
            thread.set_folder(folder, cx);
            thread.set_rest(rest, cx);
        });
        if self.asked != changed {
            if let Some((folder, _)) = &changed {
                self.client.send(Command::LoadChanges(folder.clone()));
            }
            self.asked = changed;
        }
    }

    /// Draws everything again, because T3 Code or the system has another look now.
    fn change_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look.apply(cx);
        // Pictures and laid out text have their colors in them.
        self.art_scale = None;
        self.images.update(cx, |images, _| images.forget_monograms(window));
        for view in [&self.thread, &self.side_chat.thread] {
            view.update(cx, |thread, cx| thread.lay_out_again(cx));
        }
        self.lay_out_terminals_again(cx);
        for view in self.pull_request_views() {
            view.update(cx, |view, cx| view.lay_out_again(window, cx));
        }
        self.lay_out_files_again(window, cx);
        for draft in self.drafts.values() {
            draft.editor.update(cx, |editor, cx| editor.lay_out_again(window, cx));
        }
        self.sidebar.update(cx, |sidebar, cx| sidebar.lay_out_again(window, cx));
        self.fit_composer(cx);
        cx.refresh_windows();
    }

    /// Draws the artwork for the screen's exact pixels.
    fn draw_art(&mut self, scale: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.art_scale = Some(scale);
        let artwork = Artwork::new(theme());
        let art = cx.background_spawn(async move {
            let draw_pixels =
                |svg: &str, width: f32| raster::draw(svg.as_bytes(), |size| (width * scale).round() / size.0).ok();
            let draw = |svg: &str, width| Picture::new(draw_pixels(svg, width)?);
            let forge = artwork.forge.and_then(|svg| draw_pixels(&svg, sidebar::FORGE.0));
            let sidebar = sidebar::Art {
                mirrored_forge: forge.as_ref().and_then(|forge| Picture::new(forge.mirrored())),
                forge: forge.and_then(Picture::new),
                logo: draw(&artwork.logo, sidebar::LOGO.0),
                grain: draw(&artwork.grain, sidebar::GRAIN),
            };
            (sidebar, artwork.button.and_then(|svg| draw(&svg, composer::SEND)))
        });
        // Only the last drawings count.
        self._drawing = cx.spawn_in(window, async move |this, cx| {
            let (sidebar_art, sky) = art.await;
            _ = this.update_in(cx, |this, window, cx| {
                let old = this.sidebar.update(cx, |sidebar, cx| sidebar.set_art(sidebar_art, cx));
                let old_sky = std::mem::replace(&mut this.sky, sky);
                for picture in [old.forge, old.mirrored_forge, old.logo, old.grain, old_sky].into_iter().flatten() {
                    _ = window.drop_image(picture.image);
                }
                cx.notify();
            });
        });
    }

    fn project_of(&self, thread: &ThreadShell) -> Option<&Arc<Project>> {
        self.shell.project(thread.project_id.as_deref()?)
    }

    fn composer(&self, key: &Option<Id>, action: Action, on_press: &OnPress, window: &Window, cx: &mut App) -> Div {
        let draft = &self.drafts[key];
        let model = self.model(key).map(|model| Model::of(&model, &self.models)).unwrap_or_default();
        let content = Content {
            editor: &draft.editor,
            files: &draft.files,
            references: &draft.references,
            model,
            action: if draft.is_blank(cx) || self.clone_at(key).is_some() { action } else { action.with_text() },
            is_sending: draft.sending.is_some() || draft.is_eager,
            awaits_drop: if self.is_side_chat(key) { self.side_chat.awaits_drop } else { self.awaits_drop },
            sky: self.sky.as_ref(),
            notice: self.notice(key, on_press),
        };
        composer(self.column_of(key).width, content, &self.images, on_press, window, cx)
    }

    /// Returns the page, and where the composer begins in the window.
    fn thread_page(
        &self,
        page: Div,
        id: &Id,
        on_press: &OnPress,
        on_act: &OnAct,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let shell = self.shell.thread(id);
        let project = shell.and_then(|thread| self.project_of(thread));
        let title = shell.map(|thread| ui::shared(&thread.title)).unwrap_or_default();
        let composer = self.composer(&self.open, self.thread.read(cx).action(), on_press, window, cx);
        let top = self.page_height(window, cx) - COMPOSER_MARGIN - self.composer_height(&self.open, cx);
        let has_card = self.is_card_shown();
        let buttons = [header::details_button(has_card, on_act)].into_iter().chain(self.header_toggles(window, on_act));
        let page = page
            .child(header(project, title, self.title_left(), buttons, &self.images, window, cx))
            .child(div().absolute().top(px(header::HEIGHT)).bottom_0().left_0().right_0().child(kept(&self.thread)))
            .child(
                composer.block_mouse_except_scroll().absolute().left(px(self.column.left)).bottom(px(COMPOSER_MARGIN)),
            )
            .when_some(shell.filter(|_| has_card), |page, thread| {
                let changes = self.shell.folder(id).and_then(|folder| self.changes.get(folder));
                let environment = self.environment.as_ref();
                let card =
                    details::thread_card(thread, project, &self.shell, environment, changes, on_act, Fonts::get(cx));
                self.with_card(page, card, cx)
            });
        (page, top)
    }

    fn landing_page(
        &self,
        page: Div,
        on_press: &OnPress,
        on_act: &OnAct,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let Column { left, width, .. } = self.column;
        let has_card = self.is_card_shown();
        let place = match self.project() {
            Some(project) if self.models.is_scratch(project) => Place::Scratch,
            Some(project) => Place::Project(project),
            // The models come after the projects.
            None if self.shell.projects.is_empty() && !self.models.is_known() => Place::Unknown,
            None if self.listed.groups.is_empty() => Place::Nowhere { has_scratch: self.models.has_scratch() },
            None => Place::Undecided,
        };
        let project = if let Place::Project(project) = &place { Some(*project) } else { None };
        let settings = self.settings();
        let composer = self.composer(&None, Action::Idle, on_press, window, cx);
        let (landing, top) = landing(width, &place, composer, settings.clone(), on_press, window, Fonts::get(cx));
        let buttons = [header::details_button(has_card, on_act)].into_iter().chain(self.header_toggles(window, on_act));
        let page = page
            .child(landing.left(px(left)))
            .child(header(project, "New thread".into(), self.title_left(), buttons, &self.images, window, cx))
            .when(has_card, |page| {
                self.with_card(page, details::new_thread_card(self.environment.as_ref(), &settings), cx)
            });
        (page, top)
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        if self.art_scale != Some(scale) {
            self.draw_art(scale, window, cx);
        }
        let on_press: OnPress = Rc::new(cx.listener(|this, press: &Press, window, cx| {
            this.press(&this.open.clone(), press, window, cx);
        }));
        let on_act = Self::on_act(cx);
        self.follow_focus(window, cx);
        // Files that leave the window are not reported as a move.
        self.awaits_drop &= cx.has_active_drag();
        self.side_chat.awaits_drop &= cx.has_active_drag();
        let page = div()
            .id("page")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_drag_move(cx.listener(|this, drag: &DragMoveEvent<ExternalPaths>, _, cx| {
                let is_over =
                    this.overlay.is_none() && !this.is_sheet_open && drag.bounds.contains(&drag.event.position);
                if this.awaits_drop != is_over {
                    this.awaits_drop = is_over;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(|this, dropped: &ExternalPaths, _, cx| {
                this.awaits_drop = false;
                this.attach_paths(this.open.clone(), dropped.paths().to_vec(), cx);
            }));
        let content = div().relative().size_full();
        let (content, top) = match &self.open {
            Some(id) => self.thread_page(content, &id.clone(), &on_press, &on_act, window, cx),
            None => self.landing_page(content, &on_press, &on_act, window, cx),
        };
        let page = page.child(content).when(self.awaits_drop, |page| page.child(drop_note()));
        let middle = (!self.is_maximized(window)).then(|| {
            let drawer = self.drawer(&on_act, window, cx);
            div().flex().flex_col().flex_1().h_full().min_w_0().child(page).children(drawer)
        });
        let panel = self.panel(&on_act, window, cx);
        let (beside, above) = if self.is_panel_docked(window) { (panel, None) } else { (None, panel) };
        div()
            .relative()
            .flex()
            .size_full()
            .bg(theme().background)
            .text_color(theme().foreground)
            .font_family(Fonts::get(cx).text.clone())
            .child(self.drag_area(cx))
            .when(self.docked_width() > 0., |row| {
                row.child(div().flex_none().w(px(self.docked_width())).h_full().child(kept(&self.sidebar)))
            })
            .children(middle)
            .children(beside)
            .children(above)
            .children(self.grip(cx))
            .when(self.is_sheet_open, |root| root.child(self.sheet(cx)))
            .child(
                sidebar::toggle(self.is_sidebar_shown())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            )
            .children(self.overlay(top, window, cx))
            // Nothing else gets the pointer until the edge is let go.
            .when(self.drag.is_some() || self.around.is_held(), |root| root.child(div().absolute().inset_0().occlude()))
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                let is_covered = this.overlay.is_some() || this.is_sheet_open;
                if event.keystroke.key == "escape" && !is_covered && this.lower_card(cx) {
                    cx.stop_propagation();
                }
            }))
            // The prompt has the focus even while text in the thread is selected.
            .capture_action(cx.listener(|this, _: &Copy, window, cx| {
                let view = this.selecting_view(cx).filter(|view| view.read(cx).has_selection()).cloned();
                if let Some(view) = view.filter(|_| this.overlay.is_none()) {
                    view.update(cx, |thread, cx| thread.copy(window, cx));
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &SelectAll, _, cx| {
                if let Some(view) = this.selecting_view(cx).filter(|_| this.overlay.is_none()).cloned() {
                    view.update(cx, |thread, cx| thread.select_all(cx));
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &NewThread, window, cx| {
                this.overlay = None;
                let only = this.listed.only_project(this.current_project()).map(|project| project.id.clone());
                let thread = this.open.as_ref().and_then(|id| this.shell.thread(id));
                match only.or_else(|| thread?.project_id.clone()) {
                    Some(project) => this.start_in(Some(project), window, cx),
                    None => this.open(None, window, cx),
                }
            }))
            .on_action(cx.listener(|this, _: &NewThreadWithoutProject, window, cx| {
                this.overlay = None;
                this.start_in(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)))
            .on_action(cx.listener(|this, _: &TogglePin, _, cx| this.toggle_pin(cx)))
            .map(|root| Self::on_panel_actions(root, cx))
            .on_action(cx.listener(|this, _: &ToggleUsage, window, cx| this.toggle_usage(window, cx)))
            .on_action(cx.listener(|this, _: &GoBack, window, cx| this.go(Direction::Back, window, cx)))
            .on_action(cx.listener(|this, _: &GoForward, window, cx| this.go(Direction::Forward, window, cx)))
            .map(|root| {
                let buttons =
                    [(NavigationDirection::Back, Direction::Back), (NavigationDirection::Forward, Direction::Forward)];
                buttons.into_iter().fold(root, |root, (button, direction)| {
                    let button = MouseButton::Navigate(button);
                    // Something on top of everything else keeps the pointer from the window itself.
                    // The mouse's own buttons work there, too.
                    root.on_mouse_up(button, cx.listener(move |this, _, window, cx| this.go(direction, window, cx)))
                        .on_mouse_up_out(button, cx.listener(move |this, _, window, cx| this.go(direction, window, cx)))
                })
            })
            .on_action(cx.listener(|this, _: &ChooseModel, window, cx| {
                this.press(&this.typing_key(), &Press::Model, window, cx);
            }))
    }
}

fn choose_in_thread(view: &Entity<ThreadView>, choice: &Choice, window: &mut Window, cx: &mut App) {
    match choice {
        Choice::OpenLink(url) => cx.open_url(url),
        Choice::CopyLink(url) => cx.write_to_clipboard(ClipboardItem::new_string(url.to_string())),
        Choice::Copy => view.update(cx, |thread, cx| thread.copy(window, cx)),
        Choice::SelectAll => view.update(cx, |thread, cx| thread.select_all(cx)),
        _ => {}
    }
}

fn choose_in_prompt(editor: &Entity<Editor>, choice: &Choice, window: &mut Window, cx: &mut App) {
    editor.update(cx, |editor, cx| match choice {
        Choice::Cut => editor.on_cut(&Cut, window, cx),
        Choice::Copy => editor.on_copy(&Copy, window, cx),
        Choice::Paste => editor.on_paste(&Paste, window, cx),
        Choice::SelectAll => editor.on_select_all(&SelectAll, window, cx),
        _ => {}
    });
}

/// Covers the page while files are dragged over it.
fn drop_note() -> Div {
    let note = div()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(16.))
        .py(px(10.))
        .rounded(px(theme().circle(40.)))
        .border_1()
        .border_color(fade(theme().primary, 0.25))
        .bg(fade(theme().background, 0.95))
        .shadow_lg()
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
        .child(icon(Icon::Paperclip, 16., theme().primary))
        .child("Drop files to attach");
    div()
        .absolute()
        .inset(px(8.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(16.))
        .border_2()
        .border_dashed()
        .border_color(fade(theme().primary, 0.6))
        .bg(fade(theme().primary, 0.035))
        .child(note)
}

/// Shows a view, and leaves it as it is for as long as nothing in it changes.
pub fn kept<V: Render>(view: &Entity<V>) -> impl IntoElement + use<V> {
    AnyView::from(view.clone()).cached(StyleRefinement::default().size_full())
}

/// Where a thread's column lies in the space next to the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Column {
    pub left: f32,
    pub width: f32,
    /// Whether there is room for the details card next to it. The user may have closed the card.
    pub has_room: bool,
}

impl Column {
    /// What the details card takes from the page.
    const CARD: f32 = details::WIDTH + details::GAP + 32.;

    fn edge(available: f32) -> f32 {
        if available < 512. { 12. } else { 48. }
    }

    /// Whether the details card fits next to the column.
    fn has_room(available: f32, height: f32) -> bool {
        const WIDE_ENOUGH: f32 = 640.;
        available - Self::CARD - Self::edge(available) >= WIDE_ENOUGH && height >= details::LOWEST_WINDOW
    }

    /// The column is in the middle, but moves aside for the card. Without enough room for both,
    /// the column gets a little narrower at first. `has_card` is for a card next to it.
    fn new(available: f32, has_room: bool, has_card: bool) -> Self {
        const NARROWEST: f32 = 240.;
        let edge = Self::edge(available);
        let right = available - if has_card { Self::CARD } else { edge };
        let width = (right - edge).floor().clamp(NARROWEST, composer::WIDTH);
        let left = ((available - width) / 2.).min(right - width).max(edge);
        Self { left, width, has_room }
    }

    /// The column where there never is a card, as in the panel.
    fn without_card(available: f32) -> Self {
        Self::new(available, false, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_column_makes_room_for_the_card() {
        let column = |available, left, width, has_room| {
            assert_eq!(Column::has_room(available, 900.), has_room, "in {available}");
            assert_eq!(Column::new(available, has_room, has_room), Column { left, width, has_room }, "in {available}");
        };
        column(2000., 632., 736., true);
        column(1256., 196., 736., true);
        // Next to the card, the column first gets narrower.
        column(1100., 48., 728., true);
        column(1012., 48., 640., true);
        column(1011., 137.5, 736., false);
        column(600., 48., 504., false);
        column(464., 12., 440., false);
        column(100., 12., 240., false);
        assert!(!Column::has_room(1256., 200.));
        // Once the card is closed, the column is in the middle again.
        assert_eq!(Column::new(1100., true, false), Column { left: 182., width: 736., has_room: true });
        assert_eq!(Column::without_card(1256.), Column { left: 260., width: 736., has_room: false });
    }
}
