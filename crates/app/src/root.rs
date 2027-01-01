//! The window: the sidebar and either a thread or the page that starts one.

mod drafts;
mod resize;

use std::{rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AnyElement, AnyView, App, AppContext, BoxShadow, ClipboardItem, Context, DismissEvent, Div, DragMoveEvent, Entity,
    ExternalPaths, FocusHandle, FontWeight, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, MouseButton,
    NavigationDirection, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement,
    StyleRefinement, Styled, Task, Window, actions, div, point, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Changes, Checkout, Clients, Command, Connection, Update, Updates},
    groups::{Filter, Known, Listed},
    history::{Direction, History},
    model::{Environment, Host, Key, ModelSelection, Project, ThreadShell},
    models::Models,
    preferences::Preferences,
    raster,
    shell::Shell,
    sidebar::{Rest, written_last},
    time::Ts,
};
use rustc_hash::FxHashMap;

use self::{
    drafts::{Draft, Problem},
    resize::Drag,
};
use crate::{
    art::Artwork,
    assets::{Icon, icon},
    composer::{self, Action, Content, Model, OnPress, Press, Tone, composer},
    details,
    editor::{Copy, Cut, Editor, EditorEvent, Paste, SelectAll},
    filter_menu::{FilterEvent, FilterMenu},
    header::{self, header},
    images::{Images, Picture},
    landing::{Place, landing},
    look::Look,
    menu::{Choice, Menu},
    model_picker::{self, Chosen, ModelPicker},
    project_picker::{Picked, ProjectPicker},
    sidebar::{self, DraftCard, Limit, SidebarEvent, SidebarView},
    theme::{BLACK, Fonts, fade, theme},
    thread::{COMPOSER_MARGIN, MenuRequest, Selecting, ThreadView},
    ui,
    viewer::{AddToChat, Gallery, Viewer},
};

/// Most connections are back before anyone needs to know that they were gone.
const PATIENCE: Duration = Duration::from_secs(2);
/// Between a popup and what it belongs to, or the window's edge.
const POPUP_GAP: f32 = 8.;

actions!(root, [NewThread, NewThreadWithoutProject, ChooseModel, ToggleSidebar, GoBack, GoForward]);

/// T3 Code's shortcuts.
pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let [new, new_too, without, model, sidebar, back, forward] =
        ["cmd-n", "cmd-shift-o", "cmd-alt-n", "cmd-shift-m", "cmd-b", "cmd-[", "cmd-]"];
    #[cfg(not(target_os = "macos"))]
    let [new, new_too, without, model, sidebar, back, forward] =
        ["ctrl-n", "ctrl-shift-o", "ctrl-alt-n", "ctrl-shift-m", "ctrl-b", "ctrl-[", "ctrl-]"];
    cx.bind_keys([
        KeyBinding::new(new, NewThread, None),
        KeyBinding::new(new_too, NewThread, None),
        KeyBinding::new(without, NewThreadWithoutProject, None),
        KeyBinding::new(model, ChooseModel, None),
        KeyBinding::new(sidebar, ToggleSidebar, None),
        KeyBinding::new(back, GoBack, None),
        KeyBinding::new(forward, GoForward, None),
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
    Models(Entity<ModelPicker>),
    Menu(Entity<Menu>),
    Filter(Entity<FilterMenu>),
}

/// What an environment has told so far.
#[derive(Default)]
struct Told {
    environment: Option<Arc<Environment>>,
    shell: Arc<Shell>,
    models: Arc<Models>,
    offline: Option<Offline>,
    /// What new threads can start from, by the project's folder.
    checkouts: FxHashMap<Arc<str>, Checkout>,
    /// What changed in the folders of the threads that were open so far.
    changes: FxHashMap<Arc<str>, Changes>,
}

pub struct Root {
    clients: Clients,
    /// By the places of their hosts.
    told: Vec<Told>,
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
    overlay: Option<Overlay>,
    /// Whether files are being dragged over the page.
    awaits_drop: bool,
    listed: Arc<Listed>,
    /// The open thread. Without one, there is the page for a new thread.
    open: Option<Key>,
    /// A thread that the sidebar has to list, whatever the filter says.
    reveals: Option<Key>,
    /// What was open so far.
    history: History<Option<Key>>,
    /// What is being written to each thread, and to the new one.
    drafts: FxHashMap<Option<Key>, Draft>,
    /// The new thread gets the project and model of this one, unless the user picks others.
    example: Option<Arc<ThreadShell>>,
    /// The project that the user picked for the new thread.
    new_project: Option<Key>,
    /// Whether the new thread will have no project, once the server has made room for it.
    awaits_scratch: bool,
    /// The model of the last prompt that was sent, and where it was sent to.
    last_model: Option<(Host, ModelSelection)>,
    /// The folder that was asked about last.
    asked_checkout: Option<(Host, Arc<str>)>,
    /// Whether to send the prompt as soon as everything it needs is here.
    is_eager: bool,
    /// The folder whose changes were asked for last, and when the latest run in it had ended.
    /// Another thread starts over.
    asked: Option<(Arc<str>, Option<Ts>)>,
    column: Column,
    look: Look,
    /// The sky on the send button.
    sky: Option<Picture>,
    /// The scale that the artwork is drawn for, unless it has to be drawn again.
    art_scale: Option<f32>,
    _drawing: Task<()>,
}

impl Root {
    pub fn new(
        clients: Clients,
        mut updates: Updates,
        open: Option<Key>,
        mut look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let images = cx.new(|_| Images::new(clients.clone()));
        let preferences = Preferences::load();
        let window_width = window.viewport_size().width.into();
        let place = sidebar::Place::new(window_width, look.text_scale, preferences.sidebar_width);
        let sidebar = cx.new(|cx| SidebarView::new(images.clone(), place, cx));
        let thread = cx.new(|cx| ThreadView::new(clients.clone(), images.clone(), cx));
        cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
            SidebarEvent::Open(key) => this.open(Some(key.clone()), window, cx),
            SidebarEvent::OpenDraft => this.open(None, window, cx),
            SidebarEvent::NewThread { asks } => this.start(*asks, window, cx),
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
        })
        .detach();
        cx.subscribe_in(&thread, window, |this, _, gallery: &Gallery, window, cx| this.view(gallery, window, cx))
            .detach();
        cx.subscribe_in(&thread, window, |this, _, _: &Selecting, window, cx| {
            this.draft().editor.clone().update(cx, |editor, cx| editor.deselect(window, cx));
        })
        .detach();
        cx.subscribe_in(&thread, window, |this, _, MenuRequest { at, url }, window, cx| {
            let links = url.iter().flat_map(|url| [Choice::OpenLink(url.clone()), Choice::CopyLink(url.clone())]);
            let links = links.map(|choice| (choice, true)).collect();
            let has_selection = this.thread.read(cx).has_selection();
            let groups = vec![links, vec![(Choice::Copy, has_selection), (Choice::SelectAll, true)]];
            this.open_menu(*at, groups, Self::choose_in_thread, window, cx);
        })
        .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() && matches!(this.overlay, Some(Overlay::Menu(_))) {
                this.close_overlay(window, cx);
            }
            if !window.is_window_active() {
                this.drop_sidebar(window, cx);
            }
            this.sidebar.update(cx, |sidebar, cx| sidebar.visit(window, cx));
            this.follow_shell(cx);
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, cx| this.fit_column(window, cx)).detach();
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
            told: clients.hosts().map(|_| Told::default()).collect(),
            clients,
            images,
            sidebar,
            place,
            drag: None,
            is_sheet_open: false,
            sheet_focus: cx.focus_handle(),
            preferences,
            thread,
            overlay: None,
            awaits_drop: false,
            listed: Arc::default(),
            open: None,
            reveals: None,
            history: History::new(open.clone()),
            drafts: FxHashMap::default(),
            example: None,
            new_project: None,
            awaits_scratch: false,
            last_model: None,
            asked_checkout: None,
            is_eager: false,
            asked: None,
            column: Column::default(),
            sky: None,
            art_scale: None,
            _drawing: Task::ready(()),
            look,
        };
        root.show(open, window, cx);
        root.fit_column(window, cx);
        // The server is often faster than the window. Its answers show in the first frame then.
        root.handle_ready(&mut updates, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = updates.next().await {
                let handled = this.update_in(cx, |this, window, cx| {
                    this.handle(first.0, first.1, window, cx);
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

    /// Everything that is ready shows in the same frame.
    fn handle_ready(&mut self, updates: &mut Updates, window: &mut Window, cx: &mut Context<Self>) {
        while let Some((host, update)) = updates.ready() {
            self.handle(host, update, window, cx);
        }
    }

    fn handle(&mut self, host: Host, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        let is_here = host == self.host();
        let told = &mut self.told[host.0];
        match update {
            Update::Connection(Connection::Online(environment)) => {
                told.environment = Some(environment);
                self.set_offline(host, None, cx);
                self.list(window, cx);
            }
            Update::Connection(Connection::Offline(reason)) => self.set_offline(host, Some(reason.into()), cx),
            Update::Shell(shell) => {
                let is_first = told.shell.projects.is_empty();
                told.shell = shell;
                self.list(window, cx);
                // A computer that answers later can have the threads that the filter is about.
                let is_listed = |thread: &Arc<ThreadShell>| self.listed.shown.thread(&thread.key()).is_some();
                let is_untouched = self.drafts.get(&None).is_none_or(|draft| !draft.is_needed(cx));
                if self.example.as_ref().is_none_or(|example| is_first && is_untouched && !is_listed(example)) {
                    self.example = self.find_example();
                }
                self.follow_shell(cx);
                self.follow_project(cx);
            }
            Update::Thread(update) => self.thread.update(cx, |thread, cx| thread.update(host, update, cx)),
            Update::Image(request, pixels) => {
                self.images.update(cx, |images, cx| images.insert(request, pixels, window, cx));
            }
            Update::File { asset, file } => self.add_loaded(host, &asset, &file, window, cx),
            Update::Changes { folder, changes } => {
                match changes {
                    Some(changes) => told.changes.insert(folder, changes),
                    None => told.changes.remove(&folder),
                };
            }
            Update::Models(models) => {
                if let Some(Overlay::Models(picker)) = self.overlay.as_ref().filter(|_| is_here) {
                    picker.update(cx, |picker, cx| picker.set_models(models.clone(), cx));
                }
                told.models = models;
                self.list(window, cx);
                self.send_if_ready(window, cx);
            }
            Update::Uploaded { id, result } => self.uploaded(&id, result),
            Update::Sent { prompt, result } => self.sent(host, &prompt, result, window, cx),
            Update::Checkout { folder, checkout } => self.set_checkout(host, folder, checkout, window, cx),
            Update::Scratch(project) => self.set_scratch(project, cx),
            Update::NotPinned(reason) => {
                let problem = Problem::new("The project's pin didn't change", reason);
                self.complain(&self.open.clone(), problem, cx);
            }
            Update::Item { item, content, .. } if is_here => {
                self.thread.update(cx, |thread, cx| thread.set_content(&item, content, cx))
            }
            Update::Item { .. } => {}
        }
        cx.notify();
    }

    /// The environment of the open thread, or the one that the new thread will be in.
    fn host(&self) -> Host {
        match &self.open {
            Some(thread) => thread.host,
            None => self.project().map_or(Host::LOCAL, |project| project.host),
        }
    }

    /// What that environment has told.
    fn here(&self) -> &Told {
        &self.told[self.host().0]
    }

    /// Works out what the sidebar lists.
    fn list(&mut self, window: &Window, cx: &mut Context<Self>) {
        let all = match &*self.told {
            [only] => only.shell.clone(),
            told => Shell::merged(told.iter().map(|told| &*told.shell)).into(),
        };
        let mut listed = Listed::new(all, self.known(), self.preferences.filter.clone());
        // Threads without a project can only be told from others with what the models come with.
        let is_told = |key: &Key| self.told[key.host.0].models.is_known();
        if let Some(thread) = self.reveals.as_ref().filter(|key| is_told(key)).and_then(|key| listed.all.thread(key)) {
            self.reveals = None;
            if let Some(filter) = listed.reveal(thread) {
                self.preferences.filter = filter.clone();
                _ = self.preferences.store();
                listed = Listed::new(listed.all, listed.known, filter);
            }
        }
        let listed = Arc::new(listed);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_listed(listed.clone(), window, cx));
        if let Some(Overlay::Filter(menu)) = &self.overlay {
            menu.update(cx, |menu, cx| menu.set_listed(listed.clone(), cx));
        }
        self.listed = listed;
    }

    /// Every environment that said who it is, now or when it was paired.
    fn known(&self) -> Vec<Known> {
        let paired = std::iter::once(None).chain(self.clients.paired().iter().map(Some));
        let known = self.clients.hosts().zip(&self.told).zip(paired).filter_map(|((host, told), paired)| {
            let (id, label, machine, can_pin) = match (&told.environment, paired) {
                (Some(environment), _) => (
                    &environment.environment_id,
                    &environment.label,
                    &environment.platform.machine,
                    environment.capabilities.project_organization,
                ),
                (None, Some(paired)) => (&paired.environment_id, &paired.label, &paired.machine, false),
                (None, None) => return None,
            };
            let (id, label, machine) = (id.clone(), label.clone(), machine.clone());
            Some(Known { host, id, label, machine, can_pin, models: told.models.clone() })
        });
        known.collect()
    }

    /// Changes what the sidebar lists.
    fn set_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        self.preferences.filter = filter;
        // If that fails, only the next start lists what it did before.
        _ = self.preferences.store();
        self.list(window, cx);
        self.sidebar.update(cx, |sidebar, _| sidebar.scroll_to_start());
        cx.notify();
    }

    fn open_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (images, listed, place) = (self.images.clone(), self.listed.clone(), self.place);
        let menu = cx.new(|cx| FilterMenu::new(images, listed, place, window, cx));
        cx.subscribe_in(&menu, window, Self::dismiss).detach();
        cx.subscribe_in(&menu, window, |this, _, event, window, cx| match event {
            FilterEvent::Set(filter) => this.set_filter(filter.clone(), window, cx),
            FilterEvent::Pin { project, is_pinned } => this.pin(project, *is_pinned),
        })
        .detach();
        self.show_overlay(Overlay::Filter(menu), cx);
    }

    /// Pins a project on every computer that has it.
    fn pin(&self, project: &Arc<str>, is_pinned: bool) {
        let Some(group) = self.listed.groups.iter().find(|group| group.key == *project) else { return };
        for member in group.members.iter().filter(|member| member.pinned_at.is_some() != is_pinned) {
            if self.listed.known(member.host).is_some_and(|known| known.can_pin) {
                self.clients.send(member.host, Command::Pin { project: member.id.clone(), is_pinned });
            }
        }
    }

    /// The thread that a new one takes after. If it can, it is one that the sidebar lists.
    fn find_example(&self) -> Option<Arc<ThreadShell>> {
        written_last(&self.listed.shown).or_else(|| written_last(&self.listed.all)).cloned()
    }

    /// Starts a new thread. Without `asks`, it needs no dialog if only one project is listed.
    fn start(&mut self, asks: bool, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_project().map(|project| project.key());
        match self.listed.only_project(current.as_ref()).filter(|_| !asks).map(|project| project.key()) {
            Some(project) => self.start_in(Some(project), window, cx),
            None => self.pick_project(window, cx),
        }
    }

    /// The project of the open thread, or of the new one.
    fn current_project(&self) -> Option<&Arc<Project>> {
        match self.open.as_ref().and_then(|key| self.listed.all.thread(key)) {
            Some(thread) => self.listed.all.project_of(thread),
            None => self.project(),
        }
    }

    fn set_offline(&mut self, host: Host, reason: Option<SharedString>, cx: &mut Context<Self>) {
        match (reason, &mut self.told[host.0].offline) {
            (Some(reason), Some(offline)) => offline.reason = reason,
            (Some(reason), offline) => {
                let wait = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PATIENCE).await;
                    _ = this.update(cx, |this, cx| this.show_notice(host, true, cx));
                });
                *offline = Some(Offline { reason, is_shown: false, _wait: wait });
            }
            (None, offline) => {
                *offline = None;
                self.show_notice(host, false, cx);
            }
        }
    }

    fn show_notice(&mut self, host: Host, is_shown: bool, cx: &mut Context<Self>) {
        if let Some(offline) = &mut self.told[host.0].offline {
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
            self.focus_editor(window, cx);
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
            let has_moved = self.place.is_sheet() != place.is_sheet();
            self.place = place;
            self.sidebar.update(cx, |sidebar, cx| sidebar.set_place(place, cx));
            if let Some(Overlay::Filter(menu)) = &self.overlay {
                if has_moved {
                    // The button that it belongs to may be hidden now.
                    self.close_overlay(window, cx);
                } else {
                    menu.update(cx, |menu, cx| menu.set_place(place, cx));
                }
            }
            if !place.is_sheet() {
                self.close_sheet(window, cx);
            }
            cx.notify();
        }
        let column = Column::new(f32::from(viewport.width) - self.docked_width(), viewport.height.into());
        if self.column != column {
            self.column = column;
            self.thread.update(cx, |thread, cx| thread.set_column(column.left, column.width, cx));
            self.fit_editor(window, cx);
            cx.notify();
        }
    }

    fn fit_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = composer::text_width(self.column.width);
        self.draft().editor.clone().update(cx, |editor, cx| editor.set_width(width, window, cx));
        self.fit_composer(cx);
    }

    /// Tells the open thread how much room the composer needs.
    fn fit_composer(&mut self, cx: &mut Context<Self>) {
        let is_offline = self.here().offline.as_ref().is_some_and(|offline| offline.is_shown);
        let notice = if is_offline || self.draft().problem.is_some() { composer::NOTICE } else { 0. };
        let height = self.composer_height(cx) + notice;
        self.thread.update(cx, |thread, cx| thread.set_composer(height, cx));
    }

    fn composer_height(&self, cx: &App) -> f32 {
        let Draft { editor, files, .. } = self.draft();
        composer::height(self.column.width, editor.read(cx), files)
    }

    /// Says what went wrong, or that the connection is gone.
    fn notice(&self, on_press: &OnPress) -> Option<Div> {
        if let Some(problem) = &self.draft().problem {
            let on_press = on_press.clone();
            let dismiss = composer::notice_button("dismiss", "Dismiss")
                .on_click(move |_, window, cx| on_press(&Press::Dismiss, window, cx));
            let (title, reason) = (problem.title.into(), problem.reason.clone());
            return Some(composer::notice(self.column.width, Tone::Problem, title, reason, dismiss));
        }
        let host = self.host();
        let offline = self.here().offline.as_ref().filter(|offline| offline.is_shown)?;
        let title = match (&self.here().environment, self.listed.known(host)) {
            (Some(environment), _) => format!("{} is reconnecting", environment.label).into(),
            (None, Some(known)) => format!("Connecting to {}", known.label).into(),
            (None, None) => "Connecting to T3 Code".into(),
        };
        let clients = self.clients.clone();
        let retry = composer::notice_button("reconnect", "Retry now")
            .on_click(move |_, _, _| clients.send(host, Command::Reconnect));
        Some(composer::notice(self.column.width, Tone::Offline, title, offline.reason.clone(), retry))
    }

    fn open(&mut self, key: Option<Key>, window: &mut Window, cx: &mut Context<Self>) {
        self.is_eager = false;
        self.close_sheet(window, cx);
        // What is already open stays as it is. The client would not send it again.
        if self.open == key
            && let Some(draft) = self.drafts.get(&key)
        {
            draft.editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            return;
        }
        self.history.push(key.clone());
        self.show(key, window, cx);
    }

    /// Goes to what was open before, or to what was open before going back.
    fn go(&mut self, direction: Direction, window: &mut Window, cx: &mut Context<Self>) {
        while self.history.go(direction) {
            // Instead of a thread that is gone by now, there is the page for a new one.
            let gone = self.history.current().clone().filter(|key| self.is_gone(key));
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
    fn is_gone(&self, key: &Key) -> bool {
        !self.told[key.host.0].shell.projects.is_empty() && self.listed.all.thread(key).is_none()
    }

    /// Tells the sidebar's buttons whether they lead anywhere.
    fn follow_history(&self, cx: &mut Context<Self>) {
        let [back, forward] = [Direction::Back, Direction::Forward].map(|direction| self.history.can_go(direction));
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_steps(back, forward, cx));
    }

    /// Shows what is the current place in the history.
    fn show(&mut self, key: Option<Key>, window: &mut Window, cx: &mut Context<Self>) {
        self.is_eager = false;
        for host in self.clients.hosts() {
            let id = key.as_ref().filter(|key| key.host == host).map(|key| key.id.clone());
            self.clients.send(host, Command::Open(id));
        }
        self.thread.update(cx, |thread, cx| thread.show(key.clone(), cx));
        self.reveals = key.clone();
        self.open = key;
        self.asked = None;
        self.list(window, cx);
        self.open_editor(window, cx);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_open(self.open.clone(), window, cx));
        self.follow_history(cx);
        self.follow_shell(cx);
        self.follow_project(cx);
        cx.notify();
    }

    fn view(&mut self, gallery: &Gallery, window: &mut Window, cx: &mut Context<Self>) {
        let viewer = cx.new(|cx| Viewer::new(self.images.clone(), gallery.clone(), window, cx));
        cx.subscribe_in(&viewer, window, Self::dismiss).detach();
        cx.subscribe(&viewer, |this, _, picture: &AddToChat, cx| this.add_picture(picture, cx)).detach();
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
        self.focus_editor(window, cx);
        cx.notify();
    }

    /// Asks which project a new thread is for.
    fn pick_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let current = self.current_project().map(|project| project.key());
        let (images, listed) = (self.images.clone(), self.listed.clone());
        let picker = cx.new(|cx| ProjectPicker::new(images, &listed, current, window, cx));
        cx.subscribe_in(&picker, window, Self::dismiss).detach();
        cx.subscribe_in(&picker, window, |this, _, Picked(project), window, cx| {
            this.close_overlay(window, cx);
            this.start_in(project.clone(), window, cx);
        })
        .detach();
        self.show_overlay(Overlay::Projects(picker), cx);
    }

    fn open_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (models, model, access) = (self.here().models.clone(), self.model(), self.access());
        let picker = cx.new(|cx| ModelPicker::new(models, model, access, window, cx));
        cx.subscribe_in(&picker, window, Self::dismiss).detach();
        cx.subscribe(&picker, |this, _, Chosen(model), cx| this.set_model(model.clone(), cx)).detach();
        self.show_overlay(Overlay::Models(picker), cx);
    }

    fn open_menu(
        &mut self,
        at: Point<Pixels>,
        groups: Vec<Vec<(Choice, bool)>>,
        choose: fn(&mut Self, &Choice, &mut Window, &mut Context<Self>),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let menu = cx.new(|cx| Menu::new(at, groups, window, cx));
        cx.subscribe_in(&menu, window, Self::dismiss::<Menu>).detach();
        cx.subscribe_in(&menu, window, move |this, _, choice: &Choice, window, cx| {
            this.close_overlay(window, cx);
            choose(this, choice, window, cx);
        })
        .detach();
        self.show_overlay(Overlay::Menu(menu), cx);
    }

    fn choose_in_thread(&mut self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>) {
        match choice {
            Choice::OpenLink(url) => cx.open_url(url),
            Choice::CopyLink(url) => cx.write_to_clipboard(ClipboardItem::new_string(url.to_string())),
            Choice::Copy => self.thread.update(cx, |thread, cx| thread.copy(window, cx)),
            Choice::SelectAll => self.thread.update(cx, |thread, cx| thread.select_all(cx)),
            Choice::Cut | Choice::Paste => {}
        }
    }

    fn choose_in_prompt(&mut self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>) {
        self.draft().editor.clone().update(cx, |editor, cx| match choice {
            Choice::Cut => editor.on_cut(&Cut, window, cx),
            Choice::Copy => editor.on_copy(&Copy, window, cx),
            Choice::Paste => editor.on_paste(&Paste, window, cx),
            Choice::SelectAll => editor.on_select_all(&SelectAll, window, cx),
            Choice::OpenLink(_) | Choice::CopyLink(_) => {}
        });
    }

    /// What is on top of everything else, in its place. `top` is where the composer begins.
    fn overlay(&self, top: f32, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let picker = match self.overlay.clone()? {
            Overlay::Viewer(viewer) => return Some(viewer.into_any_element()),
            Overlay::Projects(picker) => return Some(picker.into_any_element()),
            Overlay::Menu(menu) => return Some(menu.into_any_element()),
            Overlay::Filter(menu) => return Some(menu.into_any_element()),
            Overlay::Models(picker) => picker,
        };
        let sidebar = self.docked_width();
        let viewport = window.viewport_size();
        let right = sidebar + self.column.left + self.column.width - composer::MODEL_RIGHT;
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
        self.drafts.retain(|_, draft| draft.is_needed(cx));
        if !self.drafts.contains_key(&None) {
            self.example = self.find_example();
        }
        self.tell_sidebar(cx);
        if !self.drafts.contains_key(&self.open) {
            let editor = cx.new(|cx| Editor::new(window, cx));
            cx.observe(&editor, |this, _, cx| this.fit_composer(cx)).detach();
            cx.subscribe_in(&editor, window, |this, _, event, window, cx| match event {
                EditorEvent::Submit => this.submit(window, cx),
                EditorEvent::Files(files) => this.attach_pasted(files.clone(), cx),
                EditorEvent::Used => this.thread.update(cx, |thread, cx| thread.deselect(cx)),
                EditorEvent::Menu(at) => {
                    let draft = this.draft().editor.read(cx).draft();
                    let (has_text, has_selection) = (!draft.text().is_empty(), !draft.selection().is_empty());
                    let choices = vec![
                        (Choice::Cut, has_selection),
                        (Choice::Copy, has_selection),
                        (Choice::Paste, cx.read_from_clipboard().is_some()),
                        (Choice::SelectAll, has_text),
                    ];
                    this.open_menu(*at, vec![choices], Self::choose_in_prompt, window, cx);
                }
            })
            .detach();
            self.drafts.insert(self.open.clone(), Draft::new(self.host(), editor));
        }
        self.focus_editor(window, cx);
        self.fit_editor(window, cx);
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
        let shell = self.open.as_ref().and_then(|key| self.listed.all.thread(key));
        let folder = self.open.as_ref().and_then(|key| self.listed.all.folder(key)).cloned();
        let rest = shell.and_then(|thread| Rest::of(thread, self.sidebar.read(cx).visits(), Ts::now()));
        let changed = folder.clone().map(|folder| (folder, shell.and_then(|thread| thread.latest_run_completed_at)));
        self.thread.update(cx, |thread, cx| {
            thread.set_folder(folder, cx);
            thread.set_rest(rest, cx);
        });
        if self.asked != changed {
            if let Some((folder, _)) = &changed {
                self.clients.send(self.host(), Command::LoadChanges(folder.clone()));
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
        self.thread.update(cx, |thread, cx| thread.lay_out_again(cx));
        for draft in self.drafts.values() {
            draft.editor.update(cx, |editor, cx| editor.lay_out_again(window, cx));
        }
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

    fn composer(&self, action: Action, on_press: &OnPress, window: &Window, cx: &mut App) -> Div {
        let draft = self.draft();
        let model = self.model().map(|model| Model::of(&model, &self.here().models)).unwrap_or_default();
        let content = Content {
            editor: &draft.editor,
            files: &draft.files,
            model,
            action: if draft.is_blank(cx) { action } else { action.with_text() },
            is_sending: draft.sending.is_some() || self.is_eager,
            awaits_drop: self.awaits_drop,
            sky: self.sky.as_ref(),
            notice: self.notice(on_press),
        };
        composer(self.column.width, content, &self.images, on_press, window, cx)
    }

    /// Returns the page, and where the composer begins in the window.
    fn thread_page(
        &self,
        page: Div,
        key: &Key,
        on_press: &OnPress,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> (Div, f32) {
        let all = &self.listed.all;
        let shell = all.thread(key);
        let project = shell.and_then(|thread| all.project_of(thread));
        let title = shell.map(|thread| ui::shared(&thread.title)).unwrap_or_default();
        let composer = self.composer(self.thread.read(cx).action(), on_press, window, cx);
        let top = f32::from(window.viewport_size().height) - COMPOSER_MARGIN - self.composer_height(cx);
        let page = page
            .child(header(project, title, self.title_left(), self.column.has_card, &self.images, window, cx))
            .child(div().absolute().top(px(header::HEIGHT)).bottom_0().left_0().right_0().child(kept(&self.thread)))
            .child(
                composer.block_mouse_except_scroll().absolute().left(px(self.column.left)).bottom(px(COMPOSER_MARGIN)),
            )
            .when_some(shell.filter(|_| self.column.has_card), |page, thread| {
                let changes = all.folder(key).and_then(|folder| self.here().changes.get(folder));
                let environment = self.here().environment.as_ref();
                let card = details::thread_card(thread, project, all, environment, changes, Fonts::get(cx));
                page.child(card.block_mouse_except_scroll())
            });
        (page, top)
    }

    fn landing_page(&self, page: Div, on_press: &OnPress, window: &Window, cx: &mut Context<Self>) -> (Div, f32) {
        let Column { left, width, has_card } = self.column;
        let place = match self.project() {
            Some(project) if self.listed.is_scratch(project) => Place::Scratch,
            Some(project) => Place::Project(project),
            None if self.listed.all.projects.is_empty() => Place::Unknown,
            None => Place::Undecided,
        };
        let project = if let Place::Project(project) = &place { Some(*project) } else { None };
        let settings = self.settings();
        let composer = self.composer(Action::Idle, on_press, window, cx);
        let (landing, top) = landing(width, &place, composer, settings.clone(), on_press, window, Fonts::get(cx));
        let page = page
            .child(landing.left(px(left)))
            .child(header(project, "New thread".into(), self.title_left(), has_card, &self.images, window, cx))
            .when(has_card, |page| page.child(details::new_thread_card(self.here().environment.as_ref(), &settings)));
        (page, top)
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        if self.art_scale != Some(scale) {
            self.draw_art(scale, window, cx);
        }
        let on_press: OnPress = Rc::new(cx.listener(|this, press: &Press, window, cx| this.press(press, window, cx)));
        // Files that leave the window are not reported as a move.
        self.awaits_drop &= cx.has_active_drag();
        let page = div()
            .id("page")
            .relative()
            .flex_1()
            .h_full()
            .min_w_0()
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
            Some(key) => self.thread_page(content, &key.clone(), &on_press, window, cx),
            None => self.landing_page(content, &on_press, window, cx),
        };
        let page = page.child(content).when(self.awaits_drop, |page| page.child(drop_note()));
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
            .child(page)
            .children(self.grip(cx))
            .when(self.is_sheet_open, |root| root.child(self.sheet(cx)))
            .child(
                sidebar::toggle(self.is_sidebar_shown())
                    .on_click(cx.listener(|this, _, window, cx| this.toggle_sidebar(window, cx))),
            )
            .children(self.overlay(top, window, cx))
            // Nothing else gets the pointer until the sidebar is let go.
            .when(self.drag.is_some(), |root| root.child(div().absolute().inset_0().occlude()))
            // The prompt has the focus even while text in the thread is selected.
            .capture_action(cx.listener(|this, _: &Copy, window, cx| {
                if this.overlay.is_none() && this.thread.read(cx).has_selection() {
                    this.thread.update(cx, |thread, cx| thread.copy(window, cx));
                    cx.stop_propagation();
                }
            }))
            .capture_action(cx.listener(|this, _: &SelectAll, _, cx| {
                if this.overlay.is_none() && this.thread.read(cx).is_selecting() {
                    this.thread.update(cx, |thread, cx| thread.select_all(cx));
                    cx.stop_propagation();
                }
            }))
            .on_action(cx.listener(|this, _: &NewThread, window, cx| {
                this.overlay = None;
                let thread = this.open.as_ref().and_then(|key| this.listed.all.thread(key));
                match thread.and_then(|thread| thread.project_key()) {
                    Some(project) => this.start_in(Some(project), window, cx),
                    None => this.open(None, window, cx),
                }
            }))
            .on_action(cx.listener(|this, _: &NewThreadWithoutProject, window, cx| {
                this.overlay = None;
                this.start_in(None, window, cx);
            }))
            .on_action(cx.listener(|this, _: &ToggleSidebar, window, cx| this.toggle_sidebar(window, cx)))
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
            .on_action(cx.listener(|this, _: &ChooseModel, window, cx| this.press(&Press::Model, window, cx)))
    }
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
fn kept<V: Render>(view: &Entity<V>) -> impl IntoElement + use<V> {
    AnyView::from(view.clone()).cached(StyleRefinement::default().size_full())
}

/// Where a thread's column lies in the space next to the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Column {
    pub left: f32,
    pub width: f32,
    /// Whether there is room for the details card.
    pub has_card: bool,
}

impl Column {
    /// The column is in the middle, but moves aside for the card. Without enough room for both,
    /// the column gets a little narrower at first, and then the card goes.
    fn new(available: f32, window_height: f32) -> Self {
        const CARD: f32 = details::WIDTH + details::GAP + 32.;
        const WIDE_ENOUGH: f32 = 640.;
        const NARROWEST: f32 = 240.;
        let edge = if available < 512. { 12. } else { 48. };
        let has_card = available - CARD - edge >= WIDE_ENOUGH && window_height >= details::LOWEST_WINDOW;
        let right = available - if has_card { CARD } else { edge };
        let width = (right - edge).floor().clamp(NARROWEST, composer::WIDTH);
        let left = ((available - width) / 2.).min(right - width).max(edge);
        Self { left, width, has_card }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_column_makes_room_for_the_card() {
        let column = |available, left, width, has_card| {
            assert_eq!(Column::new(available, 900.), Column { left, width, has_card }, "in {available}");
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
        assert!(!Column::new(1256., 200.).has_card);
    }
}
