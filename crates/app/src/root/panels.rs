//! What is around a thread: the drawer below it and the panel next to it, with their terminals and
//! pull requests.

use std::{rc::Rc, sync::Arc};

use gpui::{
    Action, AnyElement, AppContext, Context, CursorStyle, Div, Entity, FocusHandle, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    SharedString, Styled, Window, div, point, px,
};
use r3code_core::{
    client::{Command, TerminalCommand, TerminalEvent},
    model::Id,
    pull_request::{Reference, Target},
    sidebar::shown_pull_request,
    terminal::{
        self, Key, Launch, Summary,
        panels::{Panels, Side, Split},
    },
};
use rustc_hash::FxHashMap;

use super::{CloseTab, MaximizePanel, OfferSurfaces, Overlay, Root, ToggleDrawer, TogglePanel, kept, resize::marked};
use crate::{
    assets::Icon,
    confirm::{Confirm, Confirmed},
    header::{self, Toggles},
    menu::{Choice, Item},
    panes::{Act, OnAct, Panes, Tab},
    pull_request::{PullRequestView, Wish},
    right_panel::{Panel, Surface},
    sidebar,
    terminal::{
        CloseTerminal, NewTerminal, NextTerminal, Notice, PreviousTerminal, SplitDown, SplitRight, TerminalView,
    },
    theme::{fade, theme},
    thread::COMPOSER_MARGIN,
    ui,
};

const USUAL_HEIGHT: f32 = 280.;
const LEAST_HEIGHT: f32 = 180.;
/// How much of the window's height the drawer can take.
const MOST_HEIGHT: f32 = 0.75;
/// What the pointer can take hold of at the drawer's upper edge.
const DRAWER_EDGE: f32 = 8.;

const USUAL_WIDTH: f32 = 540.;
const LEAST_WIDTH: f32 = 360.;
/// How much of the window's width the panel can take.
const MOST_WIDTH: f32 = 0.7;
const PANEL_EDGE: f32 = 8.;
/// In a window up to this width, the panel lies over the thread.
const NARROW: f32 = 980.;
const VERY_NARROW: f32 = 760.;

/// Terminals that nobody sees go on where they were when they are shown again. More than these
/// start over with everything that the server remembers.
const MOST_HIDDEN: usize = 12;

/// Where the panel is, and how wide.
#[derive(Clone, Copy, Debug, PartialEq)]
enum PanelPlace {
    /// Next to the thread.
    Beside(f32),
    /// Instead of the thread.
    Maximized,
    /// Over the thread, in a window that is too narrow for both.
    Sheet(f32),
}

/// The edge of the drawer or the panel, while the user drags it.
#[derive(Clone, Copy, Debug)]
struct Hold {
    side: Side,
    /// Where the pointer took hold of it.
    from: f32,
    /// How large it was there.
    before: f32,
    has_moved: bool,
}

/// Everything that is around the threads.
pub(super) struct Around {
    panels: FxHashMap<Id, Panels>,
    views: FxHashMap<Key, Entity<TerminalView>>,
    /// The views, with the one that was shown last at the end.
    recent: Vec<Key>,
    /// The pages of the pull requests that have a tab somewhere.
    pull_requests: FxHashMap<Arc<Reference>, Entity<PullRequestView>>,
    /// What the server knows.
    listed: Arc<[Summary]>,
    /// The terminal that gets the keys back once nothing is on top of it.
    typing_in: Option<Id>,
    /// Gets the keys while the panel offers what it could show.
    focus: FocusHandle,
    chosen: Option<Surface>,
    hold: Option<Hold>,
}

impl Around {
    pub fn new(cx: &mut Context<Root>) -> Self {
        Self {
            panels: FxHashMap::default(),
            views: FxHashMap::default(),
            recent: Vec::new(),
            pull_requests: FxHashMap::default(),
            listed: Arc::default(),
            typing_in: None,
            focus: cx.focus_handle(),
            chosen: None,
            hold: None,
        }
    }

    pub fn is_held(&self) -> bool {
        self.hold.is_some()
    }

    pub fn cursor(&self) -> Option<CursorStyle> {
        self.hold.map(|hold| match hold.side {
            Side::Drawer => CursorStyle::ResizeRow,
            Side::Panel => CursorStyle::ResizeColumn,
        })
    }

    fn listed_of(&self, thread: &Id) -> Vec<Id> {
        let of_thread = self.listed.iter().filter(|summary| summary.thread == *thread);
        of_thread.map(|summary| summary.terminal.clone()).collect()
    }

    fn name(&self, thread: &Id, terminal: &Id) -> SharedString {
        let is_it = |summary: &&Summary| summary.thread == *thread && summary.terminal == *terminal;
        let label = self.listed.iter().find(is_it).map(|summary| summary.label.clone());
        label.filter(|label| !label.is_empty()).map_or_else(|| terminal::name(terminal).into(), SharedString::from)
    }
}

/// How high the drawer is. `room` is what the thread can spare.
fn drawer_height(chosen: Option<f32>, window_height: f32, room: f32) -> f32 {
    let most = (window_height * MOST_HEIGHT).min(room).max(LEAST_HEIGHT);
    chosen.unwrap_or(USUAL_HEIGHT).clamp(LEAST_HEIGHT, most).round()
}

/// `available` is what the sidebar leaves of the window.
fn panel_place(chosen: Option<f32>, is_maximized: bool, window_width: f32, available: f32) -> PanelPlace {
    if window_width <= VERY_NARROW {
        PanelPlace::Sheet((window_width * 0.88).min(384.))
    } else if window_width <= NARROW {
        PanelPlace::Sheet((window_width * 0.42).clamp(320., 448.))
    } else if is_maximized {
        PanelPlace::Maximized
    } else {
        let most = (window_width * MOST_WIDTH).min(available - LEAST_WIDTH).max(LEAST_WIDTH);
        PanelPlace::Beside(chosen.unwrap_or(USUAL_WIDTH).clamp(LEAST_WIDTH, most).round())
    }
}

impl Root {
    /// The thread whose terminals surround the open page. Before the first prompt is sent, it is
    /// the id that the new thread will have.
    fn panel_thread(&self) -> Id {
        self.open.clone().unwrap_or_else(|| self.new_thread.clone())
    }

    fn panels(&self) -> Option<&Panels> {
        self.around.panels.get(&self.panel_thread())
    }

    fn panels_mut(&mut self) -> &mut Panels {
        let thread = self.panel_thread();
        let listed = self.around.listed_of(&thread);
        self.around.panels.entry(thread).or_insert_with(|| {
            let mut panels = Panels::default();
            panels.follow(listed);
            panels
        })
    }

    /// Where the open page's terminals start. `None` without a project.
    fn launch(&self) -> Option<Launch> {
        if let Some(id) = &self.open {
            let thread = self.shell.thread(id)?;
            let project = self.project_of(thread)?.workspace_root.clone();
            let worktree = thread.worktree_path.clone().filter(|folder| !folder.is_empty());
            return Some(Launch { project, worktree }).filter(|launch| !launch.folder().is_empty());
        }
        // A new thread's worktree is made when its prompt is sent, so terminals start in the project.
        let project = self.project()?.workspace_root.clone();
        Some(Launch { project, worktree: None }).filter(|launch| !launch.folder().is_empty())
    }

    pub(super) fn toggles(&self) -> Toggles {
        let panels = self.panels();
        Toggles {
            is_enabled: self.launch().is_some(),
            is_drawer_open: panels.is_some_and(|panels| panels.is_drawer_open),
            is_panel_open: panels.is_some_and(|panels| panels.is_panel_open),
        }
    }

    /// The toggles for the bar above the thread. They move to the panel's bar when that is open.
    pub(super) fn header_toggles(&self, window: &Window, on_act: &OnAct) -> Vec<gpui::Stateful<Div>> {
        if self.is_panel_docked(window) { Vec::new() } else { self.toggles().show(on_act).into() }
    }

    fn panel_place(&self, window: &Window) -> Option<PanelPlace> {
        let panels = self.panels().filter(|panels| panels.is_panel_open)?;
        let window_width = f32::from(window.viewport_size().width);
        let available = window_width - self.docked_width();
        Some(panel_place(self.preferences.panel_width, panels.is_maximized, window_width, available))
    }

    /// Whether the panel takes the place of the thread.
    pub(super) fn is_maximized(&self, window: &Window) -> bool {
        self.panel_place(window) == Some(PanelPlace::Maximized)
    }

    pub(super) fn is_panel_docked(&self, window: &Window) -> bool {
        matches!(self.panel_place(window), Some(PanelPlace::Beside(_) | PanelPlace::Maximized))
    }

    /// What the panel takes from the thread's width. Behind a panel that takes its whole place, the
    /// thread stays as it was.
    pub(super) fn panel_width(&self, window: &Window) -> f32 {
        match self.panel_place(window) {
            Some(PanelPlace::Beside(width)) => width,
            _ => 0.,
        }
    }

    /// What the drawer takes from the thread's height.
    pub(super) fn drawer_height(&self, window: &Window, cx: &gpui::App) -> f32 {
        if self.panels().is_none_or(|panels| !panels.is_drawer_open) || !self.drafts.contains_key(&self.open) {
            return 0.;
        }
        let window_height = f32::from(window.viewport_size().height);
        let room = window_height - header::HEIGHT - self.composer_height(cx) - 2. * COMPOSER_MARGIN;
        drawer_height(self.preferences.drawer_height, window_height, room)
    }

    pub(super) fn page_height(&self, window: &Window, cx: &gpui::App) -> f32 {
        f32::from(window.viewport_size().height) - self.drawer_height(window, cx)
    }

    pub(super) fn on_act(cx: &Context<Self>) -> OnAct {
        Rc::new(cx.listener(|this, act: &Act, window, cx| this.act(act, window, cx)))
    }

    pub(super) fn act(&mut self, act: &Act, window: &mut Window, cx: &mut Context<Self>) {
        // What the pointer is on is no reason to do anything else.
        if let Act::PointAt(surface) = act {
            if self.around.chosen != *surface {
                self.around.chosen = *surface;
                cx.notify();
            }
            return;
        }
        if self.launch().is_none() {
            return;
        }
        let panels = self.panels_mut();
        match act {
            Act::Toggle(side) => {
                match side {
                    Side::Drawer => panels.toggle_drawer(),
                    Side::Panel => panels.toggle_panel(),
                }
                panels.is_maximized &= *side == Side::Panel;
                let (is_open, active) = (panels.is_open(*side), panels.layout(*side).active().cloned());
                self.around.chosen = None;
                self.arrange(window, cx);
                match active {
                    _ if !is_open => self.focus_editor(window, cx),
                    Some(terminal) if *side == Side::Drawer => self.focus_terminal(&terminal, window, cx),
                    _ => self.focus_panel(window, cx),
                }
            }
            Act::Maximize => {
                panels.is_maximized = panels.is_panel_open && !panels.is_maximized;
                self.arrange(window, cx);
                self.focus_panel(window, cx);
            }
            Act::Split(side, split) => {
                if let Some(terminal) = panels.split(*side, *split) {
                    self.show_terminal(&terminal, window, cx);
                }
            }
            Act::Add(side) => {
                let terminal = panels.add(*side);
                self.show_terminal(&terminal, window, cx);
            }
            Act::Open(Surface::Terminal) => {
                let terminal = panels.add(Side::Panel);
                self.show_terminal(&terminal, window, cx);
            }
            Act::Open(Surface::PullRequest) => {
                if let Some(target) = self.pull_request() {
                    self.open_pull_request(target, window, cx);
                }
            }
            Act::Show(terminal) => {
                if panels.show(terminal) {
                    self.show_terminal(terminal, window, cx);
                }
            }
            Act::ShowPullRequest(reference) => {
                let target = panels.pull_requests().iter().find(|target| target.reference == *reference).cloned();
                if let Some(target) = target {
                    self.open_pull_request(target, window, cx);
                }
            }
            Act::ClosePullRequest(reference) => self.close_pull_requests(std::slice::from_ref(reference), window, cx),
            Act::Close(terminal) => self.ask_to_close(vec![terminal.clone()], window, cx),
            Act::Offer(at) => {
                let has_pull_request = self.pull_request().is_some();
                let offer = |surface: Surface| Item::new(Choice::Open(surface), surface.is_ready(has_pull_request));
                let offered = Surface::ALL.map(offer);
                let choose = |this: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
                    if let Choice::Open(surface) = choice {
                        this.act(&Act::Open(*surface), window, cx);
                    }
                };
                self.open_menu(*at, vec![offered.into()], choose, window, cx);
            }
            Act::TabMenu(tab, at) => self.open_tab_menu(tab, *at, window, cx),
            Act::Open(_) | Act::PointAt(_) => {}
        }
    }

    /// Shows a terminal that was just added or chosen, and lets the user type into it.
    fn show_terminal(&mut self, terminal: &Id, window: &mut Window, cx: &mut Context<Self>) {
        self.arrange(window, cx);
        self.focus_terminal(terminal, window, cx);
    }

    fn focus_terminal(&self, terminal: &Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.terminal(terminal) {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
    }

    /// The pull request that the panel offers for the open thread.
    fn pull_request(&self) -> Option<Target> {
        Target::of(self.shell.thread(self.open.as_ref()?)?)
    }

    fn open_pull_request(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        self.around.chosen = None;
        self.panels_mut().open_pull_request(target);
        self.arrange(window, cx);
        self.focus_panel(window, cx);
    }

    /// Opens the pull request that a row in the sidebar names, next to its thread.
    pub(super) fn open_pull_request_of(&mut self, thread: &Id, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Some(thread.clone()), window, cx);
        self.act(&Act::Open(Surface::PullRequest), window, cx);
    }

    fn close_pull_requests(&mut self, all: &[Arc<Reference>], window: &mut Window, cx: &mut Context<Self>) {
        let panels = self.panels_mut();
        let had_shown = panels.active_pull_request().is_some_and(|shown| all.contains(&shown.reference));
        for reference in all {
            panels.close_pull_request(reference);
        }
        self.arrange(window, cx);
        if had_shown {
            self.focus_panel(window, cx);
        }
    }

    /// The page that the user can see.
    fn shown_pull_request(&self) -> Option<&Entity<PullRequestView>> {
        let panels = self.panels().filter(|panels| panels.is_panel_open)?;
        self.around.pull_requests.get(&panels.active_pull_request()?.reference)
    }

    pub(super) fn pull_request_view(&self, reference: &Arc<Reference>) -> Option<Entity<PullRequestView>> {
        self.around.pull_requests.get(reference).cloned()
    }

    pub(super) fn pull_request_views(&self) -> Vec<Entity<PullRequestView>> {
        self.around.pull_requests.values().cloned().collect()
    }

    /// Makes sure that the pull request that shows has a page that stays current, and that the
    /// others don't ask the server for anything.
    fn arrange_pull_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_known = |reference: &Arc<Reference>| {
            let mut tabs = self.around.panels.values().flat_map(Panels::pull_requests);
            tabs.any(|target| target.reference == *reference)
        };
        let gone: Vec<_> = self.around.pull_requests.keys().filter(|known| !is_known(known)).cloned().collect();
        for reference in &gone {
            self.around.pull_requests.remove(reference);
        }
        let panels = self.panels().filter(|panels| panels.is_panel_open);
        let shown = panels.and_then(Panels::active_pull_request).cloned();
        if let Some(target) = &shown
            && !self.around.pull_requests.contains_key(&target.reference)
        {
            let folder = self.shell.project(&target.reference.project_id).map(|project| project.workspace_root.clone());
            let (client, images, preferences) =
                (self.client.clone(), self.images.clone(), self.preferences.pull_requests);
            let view = cx.new(|cx| PullRequestView::new(client, images, target.clone(), folder, preferences, cx));
            cx.subscribe_in(&view, window, Self::grant).detach();
            self.around.pull_requests.insert(target.reference.clone(), view);
        }
        for (reference, view) in &self.around.pull_requests {
            let is_shown = shown.as_ref().is_some_and(|target| target.reference == *reference);
            view.update(cx, |view, cx| view.set_shown(is_shown, cx));
        }
    }

    /// Tells the page how much room it has.
    pub(super) fn fit_pull_request(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.shown_pull_request() else { return };
        /// The line between the panel and the thread.
        const EDGE: f32 = 1.;
        let width = match self.panel_place(window) {
            Some(PanelPlace::Beside(width) | PanelPlace::Sheet(width)) => width - EDGE,
            Some(PanelPlace::Maximized) => f32::from(window.viewport_size().width) - self.docked_width(),
            None => return,
        };
        view.update(cx, |view, cx| view.set_width(width, window, cx));
    }

    /// Does what a pull request's page can't do by itself.
    fn grant(&mut self, view: &Entity<PullRequestView>, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        match wish {
            Wish::Menu { at, groups } => {
                let view = view.clone();
                let choose = move |_: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
                    if let Choice::PullRequest(pick) = choice {
                        view.update(cx, |view, cx| view.pick(*pick, window, cx));
                    }
                };
                self.open_menu(*at, groups.clone(), choose, window, cx);
            }
            Wish::Prompt(prompt) => self.add_to_prompt(prompt, window, cx),
            Wish::Prefer(preferences) => {
                self.preferences.pull_requests = *preferences;
                // If that fails, only the next start has those from before.
                _ = self.preferences.store();
                for other in self.pull_request_views() {
                    other.update(cx, |other, cx| other.set_preferences(*preferences, cx));
                }
            }
            Wish::Confirm { question, note, then } => {
                let confirm = cx.new(|cx| Confirm::new(question.clone(), note.clone(), window, cx));
                cx.subscribe_in(&confirm, window, Self::dismiss).detach();
                let (view, then) = (view.clone(), then.clone());
                cx.subscribe_in(&confirm, window, move |this, _, _: &Confirmed, window, cx| {
                    this.close_overlay(window, cx);
                    view.update(cx, |view, cx| view.change(then.clone(), cx));
                })
                .detach();
                self.show_overlay(Overlay::Confirm(confirm), cx);
            }
        }
    }

    /// Hands something over to the thread's agent, below what is written already.
    fn add_to_prompt(&mut self, prompt: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.covers_prompt(window) {
            // The user has to see what they are about to send.
            let panels = self.panels_mut();
            if panels.is_maximized {
                panels.is_maximized = false
            } else {
                panels.is_panel_open = false
            }
            self.arrange(window, cx);
        }
        self.draft().editor.clone().update(cx, |editor, cx| {
            let text = r3code_core::pull_request::handoff::appended(editor.draft().text(), prompt);
            editor.set_text(&text, window, cx);
            editor.focus(window, cx);
        });
    }

    fn focus_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.shown_pull_request() {
            return view.update(cx, |view, cx| view.focus(window, cx));
        }
        match self.panels().and_then(|panels| panels.layout(Side::Panel).active()).cloned() {
            Some(terminal) => self.focus_terminal(&terminal, window, cx),
            None => window.focus(&self.around.focus, cx),
        }
    }

    /// Lets the user go on where they typed last.
    pub(super) fn focus_back(&self, window: &mut Window, cx: &mut Context<Self>) {
        let is_shown = |terminal: &&Id| self.shown(window).contains(terminal);
        match self.around.typing_in.as_ref().filter(is_shown).cloned() {
            Some(terminal) if !self.is_sheet_open => self.focus_terminal(&terminal, window, cx),
            None if !self.is_sheet_open && self.covers_prompt(window) => self.focus_panel(window, cx),
            _ => self.focus_editor(window, cx),
        }
    }

    /// Whether the panel lies over the prompt.
    fn covers_prompt(&self, window: &Window) -> bool {
        matches!(self.panel_place(window), Some(PanelPlace::Maximized | PanelPlace::Sheet(_)))
    }

    /// Notices that the user types a prompt now.
    pub(super) fn follow_focus(&mut self, window: &Window, cx: &gpui::App) {
        if self.draft().editor.read(cx).is_focused(window) {
            self.around.typing_in = None;
        }
    }

    fn key_of(&self, terminal: &Id) -> Option<Key> {
        Some(Key { thread: self.panel_thread(), terminal: terminal.clone() })
    }

    fn terminal(&self, terminal: &Id) -> Option<Entity<TerminalView>> {
        self.around.views.get(&self.key_of(terminal)?).cloned()
    }

    /// The terminals that the user can see.
    fn shown(&self, window: &Window) -> Vec<Id> {
        let Some(panels) = self.panels() else { return Vec::new() };
        let is_maximized = self.is_maximized(window);
        let is_visible = |terminal: &&Id| !is_maximized || panels.side_of(terminal) == Some(Side::Panel);
        panels.shown().filter(is_visible).cloned().collect()
    }

    /// Makes sure that every terminal that shows has a view, and that the others cost nothing.
    pub(super) fn arrange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let launch = self.launch();
        let shown: Vec<Key> = self.shown(window).iter().filter_map(|terminal| self.key_of(terminal)).collect();
        for key in &shown {
            if !self.around.views.contains_key(key)
                && let Some(launch) = launch.clone()
            {
                let client = self.client.clone();
                let view = cx.new(|cx| TerminalView::new(client, key.clone(), launch, window, cx));
                let terminal = key.terminal.clone();
                cx.subscribe_in(&view, window, move |this, view, notice, window, cx| match notice {
                    Notice::Focused => this.typing_in(&terminal, cx),
                    Notice::Menu(at) => this.open_terminal_menu(view.clone(), *at, window, cx),
                })
                .detach();
                self.around.views.insert(key.clone(), view);
            }
            self.around.recent.retain(|known| known != key);
            self.around.recent.push(key.clone());
        }
        let hidden: Vec<Key> = self.around.recent.iter().filter(|key| !shown.contains(key)).cloned().collect();
        for (index, key) in hidden.iter().enumerate() {
            if index + MOST_HIDDEN < hidden.len() {
                self.forget(key);
            } else if let Some(view) = self.around.views.get(key) {
                view.update(cx, |view, cx| view.leave(cx));
            }
        }
        self.arrange_pull_requests(window, cx);
        self.fit_column(window, cx);
        // Nobody should write what they can't see.
        if self.covers_prompt(window) && self.draft().editor.read(cx).is_focused(window) {
            self.focus_panel(window, cx);
        }
        cx.notify();
    }

    fn typing_in(&mut self, terminal: &Id, cx: &mut Context<Self>) {
        self.around.typing_in = Some(terminal.clone());
        self.panels_mut().show(terminal);
        cx.notify();
    }

    /// Drops what is known about a terminal. It keeps running.
    fn forget(&mut self, key: &Key) {
        self.around.recent.retain(|known| known != key);
        if self.around.views.remove(key).is_some() {
            self.client.send(Command::Terminal(key.clone(), TerminalCommand::Forget));
        }
    }

    /// Drops everything around a thread that is gone.
    pub(super) fn forget_panels(&mut self, thread: &Id) {
        self.around.panels.remove(thread);
        let keys: Vec<Key> = self.around.views.keys().filter(|key| key.thread == *thread).cloned().collect();
        for key in keys {
            self.forget(&key);
        }
    }

    /// The server has another list of terminals.
    pub(super) fn follow_terminals(&mut self, listed: Arc<[Summary]>, window: &mut Window, cx: &mut Context<Self>) {
        self.around.listed = listed;
        let threads: Vec<Id> = self.around.panels.keys().cloned().collect();
        let mut had_keys = false;
        for thread in threads {
            let listed = self.around.listed_of(&thread);
            let Some(panels) = self.around.panels.get_mut(&thread) else { continue };
            for terminal in panels.follow(listed) {
                let key = Key { thread: thread.clone(), terminal };
                had_keys |= self.has_keys(&key, window, cx);
                self.forget(&key);
            }
        }
        self.arrange(window, cx);
        if had_keys {
            self.focus_next(window, cx);
        }
    }

    fn has_keys(&self, key: &Key, window: &Window, cx: &gpui::App) -> bool {
        self.around.views.get(key).is_some_and(|view| view.read(cx).is_focused(window))
    }

    pub(super) fn handle_terminal(
        &mut self,
        key: &Key,
        event: TerminalEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if event == TerminalEvent::Ended {
            self.close_terminals(std::slice::from_ref(key), window, cx);
        } else if let Some(view) = self.around.views.get(key) {
            view.update(cx, |view, cx| view.handle(event, cx));
        }
    }

    /// Closes them for good. The next one gets the keys if one of them had them.
    fn close_terminals(&mut self, keys: &[Key], window: &mut Window, cx: &mut Context<Self>) {
        let had_keys = keys.iter().any(|key| self.has_keys(key, window, cx));
        for key in keys {
            self.client.send(Command::Terminal(key.clone(), TerminalCommand::Close));
            if let Some(panels) = self.around.panels.get_mut(&key.thread) {
                panels.close(&key.terminal);
            }
            self.around.recent.retain(|known| known != key);
            self.around.views.remove(key);
        }
        self.arrange(window, cx);
        if had_keys {
            self.focus_next(window, cx);
        }
    }

    /// Finds someone else for the keys after a terminal is gone.
    fn focus_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.panels().map(|panels| {
            let is_used = |side: &Side| panels.is_open(*side) && !panels.layout(*side).is_empty();
            [Side::Drawer, Side::Panel].into_iter().find(is_used)
        });
        let active = side.flatten().and_then(|side| self.panels()?.layout(side).active().cloned());
        match active.filter(|terminal| self.terminal(terminal).is_some()) {
            Some(terminal) => self.focus_terminal(&terminal, window, cx),
            None => self.focus_editor(window, cx),
        }
    }

    fn ask_to_close(&mut self, terminals: Vec<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let thread = self.panel_thread();
        let (question, note) = match &*terminals {
            [] => return,
            [terminal] => (
                format!("Close terminal \"{}\"?", self.around.name(&thread, terminal)),
                "This stops the running process and clears its history.",
            ),
            several => (
                format!("Close {} terminals?", several.len()),
                "This stops the running processes and clears their history.",
            ),
        };
        let confirm = cx.new(|cx| Confirm::new(question.into(), note.into(), window, cx));
        cx.subscribe_in(&confirm, window, Self::dismiss).detach();
        cx.subscribe_in(&confirm, window, move |this, _, _: &Confirmed, window, cx| {
            this.close_overlay(window, cx);
            let key = |terminal: &Id| Key { thread: thread.clone(), terminal: terminal.clone() };
            this.close_terminals(&terminals.iter().map(key).collect::<Vec<_>>(), window, cx);
        })
        .detach();
        self.show_overlay(Overlay::Confirm(confirm), cx);
    }

    fn open_tab_menu(&mut self, tab: &Tab, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panels) = self.panels() else { return };
        // Terminals next to each other share a tab.
        let groups = panels.layout(Side::Panel).groups().iter();
        let terminals = groups.map(|group| group.terminals.iter().cloned().map(Tab::Terminal).collect());
        let pull_requests = panels.pull_requests().iter();
        let pull_requests = pull_requests.map(|target| vec![Tab::PullRequest(target.reference.clone())]);
        let tabs: Vec<Vec<Tab>> = terminals.chain(pull_requests).collect();
        let Some(index) = tabs.iter().position(|open| open.contains(tab)) else { return };
        let choices = vec![
            Item::new(Choice::CloseTab, true),
            Item::new(Choice::CloseOtherTabs, tabs.len() > 1),
            Item::new(Choice::CloseTabsToTheRight, index + 1 < tabs.len()),
            Item::new(Choice::CloseAllTabs, true),
        ];
        let choose = move |this: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
            let is_meant = |tab: usize| match choice {
                Choice::CloseTab => tab == index,
                Choice::CloseOtherTabs => tab != index,
                Choice::CloseTabsToTheRight => tab > index,
                _ => true,
            };
            let meant = tabs.iter().enumerate().filter(|(tab, _)| is_meant(*tab));
            let (mut terminals, mut pull_requests) = (Vec::new(), Vec::new());
            for tab in meant.flat_map(|(_, tabs)| tabs) {
                match tab {
                    Tab::Terminal(terminal) => terminals.push(terminal.clone()),
                    Tab::PullRequest(reference) => pull_requests.push(reference.clone()),
                }
            }
            this.close_pull_requests(&pull_requests, window, cx);
            this.ask_to_close(terminals, window, cx);
        };
        self.open_menu(at, vec![choices], choose, window, cx);
    }

    fn open_terminal_menu(
        &mut self,
        view: Entity<TerminalView>,
        at: Point<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (has_selection, is_scrolled) = {
            let view = view.read(cx);
            (view.has_selection(), view.is_scrolled())
        };
        // Without Shift, these belong to the program.
        let with_shift = |item: Item, key| if cfg!(target_os = "macos") { item } else { item.with_key(key) };
        let groups = vec![
            vec![Item::new(Choice::AddToChat, false)],
            vec![
                with_shift(Item::new(Choice::Copy, has_selection), "Shift+C"),
                with_shift(Item::new(Choice::Paste, cx.read_from_clipboard().is_some()), "Shift+V"),
                with_shift(Item::new(Choice::SelectAll, true), "Shift+A"),
            ],
            vec![Item::new(Choice::JumpToLatest, is_scrolled)],
        ];
        let choose = move |_: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
            view.update(cx, |view, cx| match choice {
                Choice::Copy => view.copy(cx),
                Choice::Paste => view.paste(window, cx),
                Choice::SelectAll => view.select_all(cx),
                Choice::JumpToLatest => view.scroll_to_end(cx),
                _ => {}
            });
        };
        self.open_menu(at, groups, choose, window, cx);
    }

    /// What the shortcuts do. With something on top of everything else, they do nothing.
    pub(super) fn on_panel_actions(root: Div, cx: &Context<Self>) -> Div {
        fn on<A: Action>(
            root: Div,
            cx: &Context<Root>,
            act: impl Fn(&mut Root, &mut Window, &mut Context<Root>) + 'static,
        ) -> Div {
            root.on_action(cx.listener(move |this, _: &A, window, cx| {
                if this.overlay.is_none() {
                    act(this, window, cx);
                }
            }))
        }
        let root = on::<ToggleDrawer>(root, cx, |this, window, cx| this.act(&Act::Toggle(Side::Drawer), window, cx));
        let root = on::<TogglePanel>(root, cx, |this, window, cx| this.act(&Act::Toggle(Side::Panel), window, cx));
        let root = on::<MaximizePanel>(root, cx, |this, window, cx| {
            if this.panels().is_some_and(|panels| panels.is_panel_open) {
                this.act(&Act::Maximize, window, cx);
            }
        });
        let root = on::<OfferSurfaces>(root, cx, Self::offer_surfaces);
        let root = on::<CloseTab>(root, cx, Self::close_shown_tab);
        let root = on::<SplitRight>(root, cx, |this, window, cx| {
            this.act(&Act::Split(this.typing_side(), Split::SideBySide), window, cx);
        });
        let root = on::<SplitDown>(root, cx, |this, window, cx| {
            this.act(&Act::Split(this.typing_side(), Split::Stacked), window, cx);
        });
        let root = on::<NewTerminal>(root, cx, |this, window, cx| {
            this.act(&Act::Add(this.typing_side()), window, cx);
        });
        let root = on::<CloseTerminal>(root, cx, Self::close_typed);
        let root = on::<NextTerminal>(root, cx, |this, window, cx| this.step_terminal(true, window, cx));
        on::<PreviousTerminal>(root, cx, |this, window, cx| this.step_terminal(false, window, cx))
    }

    /// The side that the shortcuts for terminals are about: where the user types.
    fn typing_side(&self) -> Side {
        let typing_in = self.around.typing_in.as_ref();
        typing_in.and_then(|terminal| self.panels()?.side_of(terminal)).unwrap_or(Side::Drawer)
    }

    /// Closes the terminal that the user types into.
    fn close_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(terminal) = self.around.typing_in.clone() {
            self.act(&Act::Close(terminal), window, cx);
        }
    }

    /// Closes the tab that the panel shows, if it shows any.
    fn close_shown_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panels) = self.panels().filter(|panels| panels.is_panel_open) else { return };
        if let Some(shown) = panels.active_pull_request() {
            self.act(&Act::ClosePullRequest(shown.reference.clone()), window, cx);
        } else if let Some(terminal) = panels.layout(Side::Panel).active().cloned() {
            self.act(&Act::Close(terminal), window, cx);
        }
    }

    /// Goes to the next terminal, or to the one before.
    fn step_terminal(&mut self, is_forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.typing_side();
        let panels = self.panels_mut();
        panels.layout_mut(side).step(is_forward);
        let active = panels.layout(side).active().cloned();
        if let Some(terminal) = active {
            self.show_terminal(&terminal, window, cx);
        }
    }

    /// Offers what the panel could show, below its bar.
    fn offer_surfaces(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(place) = self.panel_place(window) else { return };
        let window_width = f32::from(window.viewport_size().width);
        let left = match place {
            PanelPlace::Beside(width) | PanelPlace::Sheet(width) => window_width - width,
            PanelPlace::Maximized => self.docked_width(),
        };
        self.act(&Act::Offer(point(px(left + 8.), px(header::HEIGHT - 8.))), window, cx);
    }

    pub(super) fn lay_out_terminals_again(&self, cx: &mut Context<Self>) {
        for view in self.around.views.values() {
            view.update(cx, |view, cx| view.lay_out_again(cx));
        }
    }

    fn hold_edge(&mut self, side: Side, event: &MouseDownEvent, window: &Window, cx: &mut Context<Self>) {
        let (from, before) = match side {
            Side::Drawer => (event.position.y, self.drawer_height(window, cx)),
            Side::Panel => (event.position.x, self.panel_width(window)),
        };
        self.around.hold = Some(Hold { side, from: from.into(), before, has_moved: false });
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn drag_edge(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hold) = &mut self.around.hold else { return };
        cx.stop_propagation();
        if event.pressed_button.is_none() {
            // It was let go where the window could not see it.
            return self.drop_edge(cx);
        }
        // Both grow towards the thread, which is above and on the left.
        let pointer = match hold.side {
            Side::Drawer => event.position.y,
            Side::Panel => event.position.x,
        };
        let distance = hold.from - f32::from(pointer);
        hold.has_moved |= distance.abs() > 2.;
        if !hold.has_moved {
            return;
        }
        let Hold { side, before, .. } = *hold;
        // What is kept is a size that it can have, or it would not follow the pointer back at once.
        match side {
            Side::Drawer => {
                self.preferences.drawer_height = Some(before + distance);
                self.preferences.drawer_height = Some(self.drawer_height(window, cx));
            }
            Side::Panel => {
                self.preferences.panel_width = Some(before + distance);
                self.preferences.panel_width = Some(self.panel_width(window));
            }
        }
        self.fit_column(window, cx);
        cx.notify();
    }

    pub(super) fn release_edge(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(hold) = self.around.hold.take() else { return };
        cx.stop_propagation();
        // Two clicks go back to the usual size.
        if event.click_count == 2 && !hold.has_moved {
            match hold.side {
                Side::Drawer => self.preferences.drawer_height = None,
                Side::Panel => self.preferences.panel_width = None,
            }
        }
        // If that fails, only the next start has the sizes from before.
        _ = self.preferences.store();
        self.fit_column(window, cx);
        cx.notify();
    }

    /// Lets go of an edge where it is.
    pub(super) fn drop_edge(&mut self, cx: &mut Context<Self>) {
        if self.around.hold.take().is_some() {
            _ = self.preferences.store();
            cx.notify();
        }
    }

    pub(super) fn drawer(
        &self,
        on_act: &OnAct,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let thread = self.panel_thread();
        let layout = self.panels().filter(|panels| panels.is_drawer_open)?.layout(Side::Drawer);
        let panes = Panes {
            side: Side::Drawer,
            layout,
            view: &|terminal| self.terminal(terminal),
            name: &|terminal| self.around.name(&thread, terminal),
            on_act,
        };
        let edge = div()
            .id("drawer-edge")
            .absolute()
            // The line itself belongs to it, too.
            .top(px(-2.))
            .left_0()
            .right_0()
            .h(px(DRAWER_EDGE))
            .occlude()
            .cursor(CursorStyle::ResizeRow)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event, window, cx| this.hold_edge(Side::Drawer, event, window, cx)),
            );
        let drawer = div()
            .relative()
            .flex_none()
            .w_full()
            .h(px(self.drawer_height(window, cx)))
            .border_t_1()
            .border_color(theme().drawer_edge)
            .bg(theme().background)
            .child(panes.show())
            .child(edge);
        Some(drawer)
    }

    pub(super) fn panel(&self, on_act: &OnAct, window: &Window, cx: &Context<Self>) -> Option<AnyElement> {
        let thread = self.panel_thread();
        let (place, panels) = (self.panel_place(window)?, self.panels()?);
        let is_maximized = place == PanelPlace::Maximized;
        let left = if is_maximized && self.docked_width() == 0. { sidebar::AFTER_TOGGLE } else { 8. };
        let page = self.shown_pull_request().map(|view| kept(view).into_any_element());
        let panel = Panel {
            layout: panels.layout(Side::Panel),
            view: &|terminal| self.terminal(terminal),
            name: &|terminal| self.around.name(&thread, terminal),
            pull_requests: panels.pull_requests(),
            pull_request: panels.active_pull_request().map(|shown| &shown.reference).zip(page),
            look: &|reference| self.pull_request_look(reference, cx),
            has_pull_request: self.pull_request().is_some(),
            left,
            toggles: self.toggles(),
            is_maximized: (!matches!(place, PanelPlace::Sheet(_))).then_some(is_maximized),
            chosen: self.around.chosen,
            on_act,
        };
        let content = div()
            .id("panel")
            .relative()
            .h_full()
            .flex_none()
            .track_focus(&self.around.focus)
            .on_key_down(cx.listener(Self::on_panel_key));
        let panel = div().size_full().overflow_hidden().border_color(theme().border).child(panel.show());
        Some(match place {
            PanelPlace::Maximized => content.flex_1().min_w_0().child(panel).into_any_element(),
            PanelPlace::Beside(width) => {
                const GROUP: &str = "panel-edge";
                let line = div().absolute().top_0().bottom_0().left_0().w(px(2.));
                let edge = div()
                    .id(GROUP)
                    .group(GROUP)
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .left_0()
                    .w(px(PANEL_EDGE))
                    .occlude()
                    .cursor(CursorStyle::ResizeColumn)
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(|this, event, window, cx| this.hold_edge(Side::Panel, event, window, cx)),
                    )
                    .child(marked(line, GROUP, self.around.is_held()));
                content.w(px(width)).child(panel.border_l_1()).child(edge).into_any_element()
            }
            PanelPlace::Sheet(width) => {
                let close = cx.listener(|this, _: &MouseDownEvent, window, cx| {
                    this.act(&Act::Toggle(Side::Panel), window, cx);
                });
                let content = content.w(px(width)).shadow_lg().child(panel.border_l_1());
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .justify_end()
                    .occlude()
                    .bg(fade(theme().background, 0.6))
                    .on_mouse_down(MouseButton::Left, close)
                    .child(content.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
                    .into_any_element()
            }
        })
    }

    /// The icon and the colour of a pull request. Its page knows its state better than the list of
    /// threads does.
    fn pull_request_look(&self, reference: &Reference, cx: &gpui::App) -> (Icon, Hsla) {
        let view = self.around.pull_requests.get(reference);
        let known = view.and_then(|view| view.read(cx).look());
        known.unwrap_or_else(|| {
            let link = |thread: &Arc<r3code_core::model::ThreadShell>| {
                let target = Target::of(thread).filter(|target| *target.reference == *reference);
                target.and_then(|_| shown_pull_request(thread)).map(ui::pull_request_look)
            };
            let open = self.open.as_ref().and_then(|id| self.shell.thread(id));
            open.and_then(link).unwrap_or((Icon::PullRequest, theme().muted))
        })
    }

    /// Chooses what the panel shows, while it shows nothing.
    fn on_panel_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        if !self.around.focus.is_focused(window) || held.control || held.alt || held.platform {
            return;
        }
        let is_empty = self.panels().is_some_and(Panels::is_panel_empty);
        let surface = match &*event.keystroke.key {
            _ if !is_empty => return,
            "down" | "right" => return self.choose_next(true, cx),
            "up" | "left" => return self.choose_next(false, cx),
            "escape" if matches!(self.panel_place(window), Some(PanelPlace::Sheet(_))) => {
                cx.stop_propagation();
                return self.act(&Act::Toggle(Side::Panel), window, cx);
            }
            "enter" => self.around.chosen,
            key => Surface::of_key(key),
        };
        if let Some(surface) = surface {
            cx.stop_propagation();
            self.act(&Act::Open(surface), window, cx);
        }
    }

    fn choose_next(&mut self, is_forward: bool, cx: &mut Context<Self>) {
        self.around.chosen = Surface::next(self.around.chosen, is_forward, self.pull_request().is_some());
        cx.stop_propagation();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_drawer_leaves_room_for_the_prompt() {
        assert_eq!(drawer_height(None, 945., 750.), 280.);
        assert_eq!(drawer_height(Some(900.), 945., 600.), 600.);
        assert_eq!(drawer_height(Some(900.), 800., 700.), 600.);
        assert_eq!(drawer_height(Some(10.), 945., 750.), 180.);
        assert_eq!(drawer_height(Some(400.), 480., 100.), 180., "even in a window that is too low");
    }

    #[test]
    fn the_panel_finds_its_place() {
        let place = |chosen, window_width, available| panel_place(chosen, false, window_width, available);
        assert_eq!(place(None, 1512., 1256.), PanelPlace::Beside(540.));
        assert_eq!(place(Some(2000.), 1512., 1256.), PanelPlace::Beside(896.));
        assert_eq!(place(Some(2000.), 1512., 1512.), PanelPlace::Beside(1058.));
        assert_eq!(place(None, 1000., 700.), PanelPlace::Beside(360.));
        assert_eq!(place(None, 980., 980.), PanelPlace::Sheet(980. * 0.42));
        assert_eq!(place(None, 720., 720.), PanelPlace::Sheet(384.));
        assert_eq!(panel_place(None, true, 1512., 1256.), PanelPlace::Maximized);
        assert_eq!(panel_place(None, true, 900., 900.), PanelPlace::Sheet(378.), "there is no room to take");
    }
}
