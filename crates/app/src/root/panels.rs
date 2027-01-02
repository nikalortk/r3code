//! What is around a thread: the drawer below it and the panel next to it, with their terminals,
//! files, side chats and pull requests.

use std::{rc::Rc, sync::Arc};

use gpui::{
    Action, AnyElement, AppContext, Context, CursorStyle, Div, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point,
    SharedString, Stateful, Styled, Window, div, point, px,
};
use r3code_core::{
    client::{Command, TerminalCommand, TerminalEvent},
    model::Id,
    pull_request::Reference,
    terminal::{
        self, Key, Launch, Summary,
        panels::{Page, Panels, Side, Split, Tab},
    },
};
use rustc_hash::FxHashMap;

use super::{
    CloseTab, MaximizePanel, OfferSurfaces, Overlay, Root, SearchFiles, ToggleDetails, ToggleDrawer, TogglePanel,
    files::Files, kept, resize::marked,
};
use crate::{
    confirm::{Confirm, Confirmed},
    details,
    header::{self, Toggles},
    menu::{Choice, Item},
    panes::{Act, Label, OnAct, Panes},
    pull_request::PullRequestView,
    right_panel::{Panel, Ready, Surface},
    sidebar,
    terminal::{
        CloseTerminal, NewTerminal, NextTerminal, Notice, PreviousTerminal, SplitDown, SplitRight, TerminalView,
    },
    theme::{fade, theme},
    thread::COMPOSER_MARGIN,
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
pub(super) const MOST_HIDDEN: usize = 12;

/// Where the panel is, and how wide.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum PanelPlace {
    /// Next to the thread.
    Beside(f32),
    /// Instead of the thread.
    Maximized,
    /// Over the thread, in a window that is too narrow for both.
    Sheet(f32),
}

/// What the user can drag to make something larger.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Edge {
    Drawer,
    Panel,
    /// Between the files and the one that is open.
    Explorer,
}

/// An edge, while the user drags it.
#[derive(Clone, Copy, Debug)]
struct Hold {
    edge: Edge,
    /// Where the pointer took hold of it.
    from: f32,
    /// How large it was there.
    before: f32,
    has_moved: bool,
}

/// Everything that is around the threads.
pub(super) struct Around {
    pub panels: FxHashMap<Id, Panels>,
    pub files: Files,
    views: FxHashMap<Key, Entity<TerminalView>>,
    /// The views, with the one that was shown last at the end.
    recent: Vec<Key>,
    /// The pages of the pull requests that have a tab somewhere.
    pub pull_requests: FxHashMap<Arc<Reference>, Entity<PullRequestView>>,
    /// What the server knows.
    listed: Arc<[Summary]>,
    /// What gets the keys back once nothing is on top of it.
    pub typing_in: Option<Page>,
    /// Gets the keys while the panel offers what it could show.
    focus: FocusHandle,
    pub chosen: Option<Surface>,
    hold: Option<Hold>,
}

impl Around {
    pub fn new(cx: &mut Context<Root>) -> Self {
        Self {
            panels: FxHashMap::default(),
            files: Files::default(),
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

    pub fn holds(&self, edge: Edge) -> bool {
        self.hold.is_some_and(|hold| hold.edge == edge)
    }

    pub fn cursor(&self) -> Option<CursorStyle> {
        self.hold.map(|hold| match hold.edge {
            Edge::Drawer => CursorStyle::ResizeRow,
            Edge::Panel | Edge::Explorer => CursorStyle::ResizeColumn,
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
    pub(super) fn panel_thread(&self) -> Id {
        self.open.clone().unwrap_or_else(|| self.new_thread.clone())
    }

    pub(super) fn panels(&self) -> Option<&Panels> {
        self.around.panels.get(&self.panel_thread())
    }

    pub(super) fn panels_mut(&mut self) -> &mut Panels {
        self.panels_of(&self.panel_thread())
    }

    pub(super) fn panels_of(&mut self, thread: &Id) -> &mut Panels {
        let listed = self.around.listed_of(thread);
        self.around.panels.entry(thread.clone()).or_insert_with(|| {
            let mut panels = Panels::default();
            panels.follow(listed);
            panels
        })
    }

    /// Where the open page's terminals start. `None` without a project.
    pub(super) fn launch(&self) -> Option<Launch> {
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

    pub(super) fn panel_place(&self, window: &Window) -> Option<PanelPlace> {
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

    /// Where the panel's content begins in the window, and how wide it is.
    pub(super) fn panel_extent(&self, window: &Window) -> Option<(f32, f32)> {
        let window_width = f32::from(window.viewport_size().width);
        let left = match self.panel_place(window)? {
            // It has a line on that side.
            PanelPlace::Beside(width) | PanelPlace::Sheet(width) => window_width - width + 1.,
            PanelPlace::Maximized => self.docked_width(),
        };
        Some((left, window_width - left))
    }

    /// The side chat that the panel shows.
    pub(super) fn shown_side_chat(&self, window: &Window) -> Option<Id> {
        self.panel_place(window)?;
        self.panels()?.shown_side_chat().cloned()
    }

    /// The side chat that the user typed into, if that was the last thing they used.
    pub(super) fn typing_in_side_chat(&self) -> Option<&Id> {
        match &self.around.typing_in {
            Some(Page::SideChat(chat)) => Some(chat),
            _ => None,
        }
    }

    pub(super) fn around_of(&self, thread: &Id) -> Option<&Panels> {
        self.around.panels.get(thread)
    }

    pub(super) fn close_tab_everywhere(&mut self, page: &Page) {
        for panels in self.around.panels.values_mut() {
            panels.layout_mut(Side::Panel).close(page);
        }
    }

    /// How much room there is in the panel.
    pub(super) fn panel_room(&self, window: &Window) -> f32 {
        match self.panel_place(window) {
            Some(PanelPlace::Beside(width) | PanelPlace::Sheet(width)) => width,
            _ => f32::from(window.viewport_size().width) - self.docked_width(),
        }
    }

    /// What the drawer takes from the thread's height.
    pub(super) fn drawer_height(&self, window: &Window, cx: &gpui::App) -> f32 {
        if self.panels().is_none_or(|panels| !panels.is_drawer_open) || !self.drafts.contains_key(&self.open) {
            return 0.;
        }
        let window_height = f32::from(window.viewport_size().height);
        let room = window_height - header::HEIGHT - self.composer_height(&self.open, cx) - 2. * COMPOSER_MARGIN;
        drawer_height(self.preferences.drawer_height, window_height, room)
    }

    pub(super) fn page_height(&self, window: &Window, cx: &gpui::App) -> f32 {
        f32::from(window.viewport_size().height) - self.drawer_height(window, cx)
    }

    /// What the panel can show for the open thread.
    fn ready(&self) -> Ready {
        Ready { pull_request: self.pull_request().is_some(), side_chat: self.side_chat_obstacle().is_none() }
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
        if let Act::Details = act {
            return self.toggle_card(window, cx);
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
                match active.filter(|_| is_open) {
                    Some(page) => self.focus_page(&page, window, cx),
                    None if is_open => window.focus(&self.around.focus, cx),
                    None => self.focus_editor(window, cx),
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
            Act::Open(Surface::SideChat) => self.start_side_chat(&self.open.clone(), None, cx),
            Act::OpenSideChat(id) => self.open_side_chat(id, window, cx),
            Act::Open(Surface::Terminal) => {
                let terminal = panels.add(Side::Panel);
                self.show_terminal(&terminal, window, cx);
            }
            Act::Open(Surface::Files) => self.open_files(window, cx),
            Act::Open(Surface::PullRequest) => {
                if let Some(target) = self.pull_request() {
                    self.open_pull_request(target, window, cx);
                }
            }
            Act::Show(page) => {
                let side = match page {
                    Page::Terminal(terminal) => panels.side_of(terminal),
                    _ => Some(Side::Panel),
                };
                if let Some(side) = side {
                    panels.layout_mut(side).activate(page);
                    self.show_page(page, window, cx);
                }
            }
            Act::Keep(path) => {
                panels.layout_mut(Side::Panel).keep(path);
                cx.notify();
            }
            Act::Close(page) => self.close_pages(vec![page.clone()], window, cx),
            Act::File(act) => self.act_on_file(act, window, cx),
            Act::Offer(at) => {
                let ready = self.ready();
                let offered = Surface::ALL.map(|surface| Item::new(Choice::Open(surface), surface.is_ready(ready)));
                let choose = |this: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
                    if let Choice::Open(surface) = choice {
                        this.act(&Act::Open(*surface), window, cx);
                    }
                };
                self.open_menu(*at, vec![offered.into()], choose, window, cx);
            }
            Act::TabMenu(page, at) => self.open_tab_menu(page, *at, window, cx),
            Act::Open(_) | Act::PointAt(_) | Act::Details => {}
        }
    }

    /// Whether the card with the thread's details shows, next to the thread or over it.
    pub(super) fn is_card_shown(&self) -> bool {
        let has_room = self.column.has_room;
        self.panels().map_or(has_room, |panels| panels.shows_card(has_room))
    }

    fn toggle_card(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // There is no thread to show it with.
        if self.is_maximized(window) {
            return;
        }
        let has_room = self.column.has_room;
        self.panels_mut().toggle_card(has_room);
        self.fit_column(window, cx);
        cx.notify();
    }

    /// Takes the card away if it lies over the thread. Returns whether it did.
    pub(super) fn lower_card(&mut self, cx: &mut Context<Self>) -> bool {
        let thread = self.panel_thread();
        let is_lowered = self.around.panels.get_mut(&thread).is_some_and(Panels::lower_card);
        if is_lowered {
            cx.notify();
        }
        is_lowered
    }

    /// Puts the card on the page. Without room next to the thread it lies over it, and a press
    /// anywhere else closes it.
    pub(super) fn with_card(&self, page: Div, card: Stateful<Div>, cx: &Context<Self>) -> Div {
        if self.column.has_room {
            return page.child(details::place_card(card.block_mouse_except_scroll()));
        }
        let lower = || cx.listener(|this, _: &MouseDownEvent, _, cx| _ = this.lower_card(cx));
        let card = details::place_card(card.occlude().on_any_mouse_down(|_, _, cx| cx.stop_propagation()));
        let behind = div().absolute().inset_0().block_mouse_except_scroll();
        page.child(behind.on_any_mouse_down(lower()).on_mouse_down_out(lower()).child(card))
    }

    fn show_terminal(&mut self, terminal: &Id, window: &mut Window, cx: &mut Context<Self>) {
        self.show_page(&Page::Terminal(terminal.clone()), window, cx);
    }

    /// Shows something that was just added or chosen, and lets the user type there.
    pub(super) fn show_page(&mut self, page: &Page, window: &mut Window, cx: &mut Context<Self>) {
        self.arrange(window, cx);
        self.focus_page(page, window, cx);
    }

    fn focus_terminal(&self, terminal: &Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.terminal(terminal) {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
    }

    fn focus_page(&self, page: &Page, window: &mut Window, cx: &mut Context<Self>) {
        match page {
            Page::Terminal(terminal) => self.focus_terminal(terminal, window, cx),
            Page::SideChat(chat) => self.focus_prompt(&Some(chat.clone()), window, cx),
            Page::PullRequest(reference) => {
                if let Some(view) = self.pull_request_view(reference) {
                    view.update(cx, |view, cx| view.focus(window, cx));
                }
            }
            page => self.focus_file_page(page, window, cx),
        }
    }

    pub(super) fn focus_panel(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.panels().and_then(|panels| panels.layout(Side::Panel).active()).cloned() {
            Some(page) => self.focus_page(&page, window, cx),
            None => window.focus(&self.around.focus, cx),
        }
    }

    /// Lets the user go on where they typed last.
    pub(super) fn focus_back(&self, window: &mut Window, cx: &mut Context<Self>) {
        let is_shown = |page: &&Page| self.is_page_shown(page, window);
        match self.around.typing_in.as_ref().filter(is_shown).cloned() {
            Some(page) if !self.is_sheet_open => self.focus_page(&page, window, cx),
            None if !self.is_sheet_open && self.covers_prompt(window) => self.focus_panel(window, cx),
            _ => self.focus_editor(window, cx),
        }
    }

    /// Whether the panel lies over the prompt.
    pub(super) fn covers_prompt(&self, window: &Window) -> bool {
        matches!(self.panel_place(window), Some(PanelPlace::Maximized | PanelPlace::Sheet(_)))
    }

    /// Notices that the user types a prompt now, to the open thread or in the side chat.
    pub(super) fn follow_focus(&mut self, window: &Window, cx: &gpui::App) {
        let mut shown = self.shown_drafts();
        if let Some((key, _)) = shown.find(|(_, draft)| draft.editor.read(cx).is_focused(window)) {
            let side_chat = key.clone().filter(|_| self.is_side_chat(key));
            drop(shown);
            self.around.typing_in = side_chat.map(Page::SideChat);
        }
    }

    fn key_of(&self, terminal: &Id) -> Option<Key> {
        Some(Key { thread: self.panel_thread(), terminal: terminal.clone() })
    }

    fn terminal(&self, terminal: &Id) -> Option<Entity<TerminalView>> {
        self.around.views.get(&self.key_of(terminal)?).cloned()
    }

    /// The terminals that the user can see.
    pub(super) fn shown(&self, window: &Window) -> Vec<Id> {
        let Some(panels) = self.panels() else { return Vec::new() };
        let is_maximized = self.is_maximized(window);
        let is_visible = |terminal: &&Id| !is_maximized || panels.side_of(terminal) == Some(Side::Panel);
        panels.shown().filter(is_visible).cloned().collect()
    }

    /// Makes sure that everything that shows has a view, and that the others cost nothing.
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
        self.arrange_side_chat(window, cx);
        self.arrange_files(window, cx);
        self.arrange_pull_requests(window, cx);
        self.fit_column(window, cx);
        self.fit_editor(window, cx);
        // Nobody should write what they can't see.
        if self.covers_prompt(window) && self.draft().editor.read(cx).is_focused(window) {
            self.focus_panel(window, cx);
        }
        cx.notify();
    }

    fn typing_in(&mut self, terminal: &Id, cx: &mut Context<Self>) {
        let page = Page::Terminal(terminal.clone());
        let panels = self.panels_mut();
        if let Some(side) = panels.side_of(terminal) {
            panels.layout_mut(side).activate(&page);
        }
        self.around.typing_in = Some(page);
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
    pub(super) fn forget_panels(&mut self, thread: &Id, cx: &mut Context<Self>) {
        self.around.panels.remove(thread);
        self.forget_files(thread, cx);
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

    /// Finds someone else for the keys after a terminal or a side chat is gone.
    pub(super) fn focus_next(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.panels().map(|panels| {
            let is_used = |side: &Side| panels.is_open(*side) && !panels.layout(*side).is_empty();
            [Side::Drawer, Side::Panel].into_iter().find(is_used)
        });
        let active = side.flatten().and_then(|side| self.panels()?.layout(side).active().cloned());
        match active.filter(|page| self.is_page_shown(page, window)) {
            Some(page) => self.focus_page(&page, window, cx),
            None => self.focus_editor(window, cx),
        }
    }

    /// Files, side chats and pull requests close at once. Terminals ask before, because their programs
    /// end then.
    fn close_pages(&mut self, pages: Vec<Page>, window: &mut Window, cx: &mut Context<Self>) {
        let (mut terminals, mut side_chats) = (Vec::new(), Vec::new());
        let (mut pull_requests, mut files) = (Vec::new(), Vec::new());
        for page in pages {
            match page {
                Page::Terminal(terminal) => terminals.push(terminal),
                Page::SideChat(chat) => side_chats.push(chat),
                page @ Page::PullRequest(_) => pull_requests.push(page),
                page => files.push(page),
            }
        }
        if !files.is_empty() {
            self.close_files(&files, window, cx);
        }
        if !side_chats.is_empty() {
            self.close_side_chats(&side_chats, window, cx);
        }
        if !pull_requests.is_empty() {
            self.close_pull_requests(&pull_requests, window, cx);
        }
        self.ask_to_close(terminals, window, cx);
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

    fn open_tab_menu(&mut self, page: &Page, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panels) = self.panels() else { return };
        let tabs: Vec<Vec<Page>> = panels.layout(Side::Panel).tabs().iter().map(Tab::pages).collect();
        let Some(index) = tabs.iter().position(|tab| tab.contains(page)) else { return };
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
            this.close_pages(meant.flat_map(|(_, pages)| pages).cloned().collect(), window, cx);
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
        let root = on::<ToggleDetails>(root, cx, |this, window, cx| this.act(&Act::Details, window, cx));
        let root = on::<MaximizePanel>(root, cx, |this, window, cx| {
            if this.panels().is_some_and(|panels| panels.is_panel_open) {
                this.act(&Act::Maximize, window, cx);
            }
        });
        let root = on::<OfferSurfaces>(root, cx, Self::offer_surfaces);
        let root = on::<SearchFiles>(root, cx, Self::search_files);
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
        match &self.around.typing_in {
            Some(Page::Terminal(terminal)) => self.panels().and_then(|panels| panels.side_of(terminal)),
            _ => None,
        }
        .unwrap_or(Side::Drawer)
    }

    /// Closes the terminal that the user types into.
    fn close_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(page @ Page::Terminal(_)) = self.around.typing_in.clone() {
            self.act(&Act::Close(page), window, cx);
        }
    }

    /// Closes the tab that the panel shows, if it shows any.
    fn close_shown_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panels) = self.panels().filter(|panels| panels.is_panel_open) else { return };
        if let Some(page) = panels.layout(Side::Panel).active().cloned() {
            self.act(&Act::Close(page), window, cx);
        }
    }

    /// Goes to the next terminal, or to the one before.
    fn step_terminal(&mut self, is_forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let side = self.typing_side();
        let panels = self.panels_mut();
        panels.layout_mut(side).step(is_forward);
        let active = panels.layout(side).active_terminal().cloned();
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

    pub(super) fn hold_edge(&mut self, edge: Edge, event: &MouseDownEvent, window: &Window, cx: &mut Context<Self>) {
        let (from, before) = match edge {
            Edge::Drawer => (event.position.y, self.drawer_height(window, cx)),
            Edge::Panel => (event.position.x, self.panel_width(window)),
            Edge::Explorer => (event.position.x, self.explorer_width(window)),
        };
        self.around.hold = Some(Hold { edge, from: from.into(), before, has_moved: false });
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
        // All of them grow up or to the left.
        let pointer = match hold.edge {
            Edge::Drawer => event.position.y,
            Edge::Panel | Edge::Explorer => event.position.x,
        };
        let distance = hold.from - f32::from(pointer);
        hold.has_moved |= distance.abs() > 2.;
        if !hold.has_moved {
            return;
        }
        let Hold { edge, before, .. } = *hold;
        // What is kept is a size that it can have, or it would not follow the pointer back at once.
        match edge {
            Edge::Drawer => {
                self.preferences.drawer_height = Some(before + distance);
                self.preferences.drawer_height = Some(self.drawer_height(window, cx));
            }
            Edge::Panel => {
                self.preferences.panel_width = Some(before + distance);
                self.preferences.panel_width = Some(self.panel_width(window));
            }
            Edge::Explorer => {
                self.preferences.explorer_width = Some(before + distance);
                self.preferences.explorer_width = Some(self.explorer_width(window));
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
            match hold.edge {
                Edge::Drawer => self.preferences.drawer_height = None,
                Edge::Panel => self.preferences.panel_width = None,
                Edge::Explorer => self.preferences.explorer_width = None,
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
                cx.listener(|this, event, window, cx| this.hold_edge(Edge::Drawer, event, window, cx)),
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

    pub(super) fn panel(&self, on_act: &OnAct, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let thread = self.panel_thread();
        let side_chat = self.side_chat_pane(on_act, window, cx);
        let (place, panels) = (self.panel_place(window)?, self.panels()?);
        let is_maximized = place == PanelPlace::Maximized;
        let left = if is_maximized && self.docked_width() == 0. { sidebar::AFTER_TOGGLE } else { 8. };
        let panel = Panel {
            layout: panels.layout(Side::Panel),
            view: &|terminal| self.terminal(terminal),
            side_chat,
            name: &|terminal| self.around.name(&thread, terminal),
            side_chat_label: &|chat| Label::side_chat(self.side_chat_name(chat), self.side_chat_mark(chat)),
            left,
            toggles: self.toggles(),
            is_maximized: (!matches!(place, PanelPlace::Sheet(_))).then_some(is_maximized),
            chosen: self.around.chosen,
            files: self.files(on_act, window, cx),
            pull_request: self.shown_pull_request().map(|view| kept(view).into_any_element()),
            look: &|reference| self.pull_request_look(reference, cx),
            ready: self.ready(),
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
                        cx.listener(|this, event, window, cx| this.hold_edge(Edge::Panel, event, window, cx)),
                    )
                    .child(marked(line, GROUP, self.around.holds(Edge::Panel)));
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

    /// Chooses what the panel shows, while it shows nothing.
    fn on_panel_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let held = event.keystroke.modifiers;
        if !self.around.focus.is_focused(window) || held.control || held.alt || held.platform {
            return;
        }
        let is_empty = self.panels().is_some_and(|panels| panels.layout(Side::Panel).is_empty());
        let surface = match &*event.keystroke.key {
            _ if !is_empty => return,
            "down" | "right" => return self.choose_next(true, cx),
            "up" | "left" => return self.choose_next(false, cx),
            "escape" if matches!(self.panel_place(window), Some(PanelPlace::Sheet(_))) => {
                cx.stop_propagation();
                return self.act(&Act::Toggle(Side::Panel), window, cx);
            }
            "enter" => self.around.chosen,
            key => Surface::of_key(key, self.ready()),
        };
        if let Some(surface) = surface {
            cx.stop_propagation();
            self.act(&Act::Open(surface), window, cx);
        }
    }

    fn choose_next(&mut self, is_forward: bool, cx: &mut Context<Self>) {
        self.around.chosen = Surface::next(self.around.chosen, is_forward, self.ready());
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
