//! The browser in the panel next to a thread.

use std::sync::Arc;

use gpui::{AppContext, Context, Entity, Pixels, Point, SharedString, Window};
use r3code_core::{
    browser::{Adjustment, Appearance, Key, LocalServer, Tab, zoom_step},
    client::{BrowserCommand, BrowserEvent, Command, PageEvent},
    model::Id,
    terminal::panels::{Page, Side},
    time::Ts,
};
use rustc_hash::FxHashMap;

use super::{Root, drafts::Problem};
use crate::{
    browser::{BrowserView, Notice},
    menu::{Choice, Item},
    panes::Act,
    right_panel::Surface,
};

/// Pages that nobody sees show their last picture as soon as they are back. More than these have
/// to wait for a new one.
const MOST_HIDDEN: usize = 6;

/// What is known about the tabs of all threads that were open.
#[derive(Default)]
pub(super) struct Browsers {
    /// The thread that the server tells about.
    followed: Option<Id>,
    tabs: FxHashMap<Id, Arc<[Tab]>>,
    views: FxHashMap<Key, Entity<BrowserView>>,
    /// The views, with the one that was shown last at the end.
    recent: Vec<Key>,
    servers: Arc<[LocalServer]>,
}

impl Browsers {
    fn tab(&self, key: &Key) -> Option<&Tab> {
        self.tabs.get(&key.thread)?.iter().find(|tab| tab.id == key.tab)
    }

    pub fn name(&self, thread: &Id, tab: &Id) -> SharedString {
        self.tab(&Key { thread: thread.clone(), tab: tab.clone() })
            .map_or_else(|| "Browser".into(), |tab| tab.name().into())
    }
}

impl Root {
    fn browse(&self, command: BrowserCommand) {
        self.client.send(Command::Browser(command));
    }

    fn browser_key(&self, tab: &Id) -> Key {
        Key { thread: self.panel_thread(), tab: tab.clone() }
    }

    fn browser_view(&self, tab: &Id) -> Option<Entity<BrowserView>> {
        self.around.browsers.views.get(&self.browser_key(tab)).cloned()
    }

    /// The page that the user can see.
    pub(super) fn shown_browser(&self) -> Option<Entity<BrowserView>> {
        self.browser_view(self.panels()?.shown_browser()?)
    }

    /// Opens another tab, which shows as soon as the server has it.
    pub(super) fn open_browser(&mut self, cx: &mut Context<Self>) {
        let has_browser = |environment: &Arc<r3code_core::model::Environment>| environment.capabilities.server_browser;
        if !self.environment.as_ref().is_some_and(has_browser) {
            let reason = match &self.environment {
                Some(_) => "This version of T3 Code has no browser on its server. Update T3 Code.",
                None => "T3 Code is not connected.",
            };
            return self.complain(&self.open.clone(), Problem::new("Couldn't open the browser", reason), cx);
        }
        let settings = self.client.browser_settings();
        self.browse(BrowserCommand::Open { thread: self.panel_thread(), url: None, settings });
    }

    /// Shows the last page, or hides the one that shows.
    pub(super) fn toggle_browser(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(panels) = self.panels() else { return self.act(&Act::Open(Surface::Browser), window, cx) };
        if panels.shown_browser().is_some() {
            return self.act(&Act::Toggle(Side::Panel), window, cx);
        }
        let layout = panels.layout(Side::Panel);
        let recent = self
            .around
            .browsers
            .recent
            .iter()
            .rev()
            .find(|key| layout.tab_of(&Page::Browser(key.tab.clone())).is_some())
            .map(|key| key.tab.clone());
        match recent.or_else(|| layout.browsers().next_back().cloned()) {
            Some(tab) => self.show_browser(&tab, window, cx),
            None => self.act(&Act::Open(Surface::Browser), window, cx),
        }
    }

    fn show_browser(&mut self, tab: &Id, window: &mut Window, cx: &mut Context<Self>) {
        self.panels_mut().open_browser(tab);
        self.arrange(window, cx);
        self.focus_browser(tab, window, cx);
    }

    pub(super) fn focus_browser(&self, tab: &Id, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.browser_view(tab) {
            view.update(cx, |view, cx| view.focus(window, cx));
        }
    }

    /// Makes sure that the page that shows has a view, and that the others cost little.
    pub(super) fn arrange_browsers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let thread = self.panel_thread();
        if self.around.browsers.followed.as_ref() != Some(&thread) {
            self.around.browsers.followed = Some(thread.clone());
            self.browse(BrowserCommand::Follow(Some(thread)));
        }
        let shown = self.panels().and_then(|panels| panels.shown_browser()).cloned().map(|tab| self.browser_key(&tab));
        if let Some(key) = &shown {
            if !self.around.browsers.views.contains_key(key) {
                let view = self.new_browser(key, window, cx);
                self.around.browsers.views.insert(key.clone(), view);
            }
            self.around.browsers.recent.retain(|known| known != key);
            self.around.browsers.recent.push(key.clone());
        }
        let hidden: Vec<Key> =
            self.around.browsers.recent.iter().filter(|key| Some(*key) != shown.as_ref()).cloned().collect();
        for (index, key) in hidden.iter().enumerate() {
            if index + MOST_HIDDEN < hidden.len() {
                self.forget_browser(key, window, cx);
            } else if let Some(view) = self.around.browsers.views.get(key) {
                view.update(cx, |view, cx| view.leave(cx));
            }
        }
        self.offer_pages(cx);
    }

    fn new_browser(&self, key: &Key, window: &mut Window, cx: &mut Context<Self>) -> Entity<BrowserView> {
        let client = self.client.clone();
        let tab = self.around.browsers.tab(key).cloned();
        let view = cx.new(|cx| {
            let mut view = BrowserView::new(client, key.clone(), window, cx);
            if let Some(tab) = &tab {
                view.set_tab(tab, window, cx);
            }
            view
        });
        let key = key.clone();
        cx.subscribe_in(&view, window, move |this, _, notice, window, cx| match notice {
            Notice::Focused => this.use_browser(&key.tab, cx),
            Notice::Menu(at) => this.open_page_menu(&key, *at, window, cx),
            Notice::Popup(tab) if this.panel_thread() == key.thread => this.show_browser(tab, window, cx),
            Notice::Popup(_) => {}
            Notice::Visited(url) => {
                if let Some(project) = this.panel_project() {
                    this.preferences.remember_visit(&project, url, Ts::now());
                    // If that fails, only the next start doesn't know the page.
                    _ = this.preferences.store();
                }
            }
            Notice::Forgotten(url) => {
                if let Some(project) = this.panel_project() {
                    this.preferences.forget_visit(&project, url);
                    _ = this.preferences.store();
                    this.offer_pages(cx);
                }
            }
            Notice::Problem(title, reason) => {
                this.complain(&this.open.clone(), Problem::new(*title, reason.clone()), cx);
            }
        })
        .detach();
        view
    }

    /// Notices that the user clicked or typed in a page.
    fn use_browser(&mut self, tab: &Id, cx: &mut Context<Self>) {
        self.around.typing_in = Some(Page::Browser(tab.clone()));
        cx.notify();
    }

    /// The project that the panel's pages belong to.
    fn panel_project(&self) -> Option<Id> {
        match &self.open {
            Some(id) => Some(self.project_of(self.shell.thread(id)?)?.id.clone()),
            None => Some(self.project()?.id.clone()),
        }
    }

    /// An empty tab shows what could be opened in it. Only then the server has to look for that.
    fn offer_pages(&self, cx: &mut Context<Self>) {
        let empty = self.shown_browser().filter(|view| view.read(cx).is_idle());
        self.browse(BrowserCommand::FindServers(empty.is_some()));
        if let Some(view) = empty {
            let visits = self.panel_project().and_then(|project| self.preferences.visits.get(&project));
            let visits = visits.map_or(&[][..], Vec::as_slice);
            view.update(cx, |view, cx| view.set_offers(visits, &self.around.browsers.servers, cx));
        }
    }

    pub(super) fn handle_page(&self, key: &Key, event: PageEvent, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(view) = self.around.browsers.views.get(key) {
            view.update(cx, |view, cx| view.handle(event, window, cx));
        }
    }

    pub(super) fn handle_browser(&mut self, event: BrowserEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            BrowserEvent::Tabs { thread, tabs } => self.follow_tabs(&thread, tabs, window, cx),
            BrowserEvent::Opened { thread, result: Ok(tab) } => {
                if thread == self.panel_thread() {
                    self.show_browser(&tab.id, window, cx);
                } else if let Some(panels) = self.around.panels.get_mut(&thread) {
                    panels.open_browser(&tab.id);
                }
            }
            BrowserEvent::Opened { result: Err(reason), .. } => {
                self.complain(&self.open.clone(), Problem::new("Couldn't open the browser", reason), cx);
            }
            BrowserEvent::NotChanged(reason) => {
                self.complain(&self.open.clone(), Problem::new("Unable to change the browser tab", reason), cx);
            }
            BrowserEvent::FileProblem(reason) => {
                self.complain(&self.open.clone(), Problem::new("Couldn't hand over the file", reason), cx);
            }
            BrowserEvent::Servers(servers) => {
                self.around.browsers.servers = servers;
                self.offer_pages(cx);
            }
            BrowserEvent::Page(key, event) => self.handle_page(&key, event, window, cx),
        }
    }

    /// The server has another list of a thread's tabs.
    fn follow_tabs(&mut self, thread: &Id, tabs: Arc<[Tab]>, window: &mut Window, cx: &mut Context<Self>) {
        let key = |tab: &Id| Key { thread: thread.clone(), tab: tab.clone() };
        if self.panel_thread() == *thread {
            // There is none yet if nothing was ever open around this thread.
            self.panels_mut();
        }
        let Some(panels) = self.around.panels.get_mut(thread) else { return };
        let gone = panels.follow_browsers(&tabs);
        for tab in &*tabs {
            if let Some(view) = self.around.browsers.views.get(&key(&tab.id)) {
                view.update(cx, |view, cx| view.set_tab(tab, window, cx));
            }
        }
        self.around.browsers.tabs.insert(thread.clone(), tabs);
        let mut had_keys = false;
        for tab in &gone {
            had_keys |= self.forget_browser(&key(tab), window, cx);
        }
        self.arrange(window, cx);
        if had_keys {
            self.focus_next(window, cx);
        }
    }

    /// Drops what is known about a page. Returns whether it had the keys.
    fn forget_browser(&mut self, key: &Key, window: &mut Window, cx: &mut Context<Self>) -> bool {
        self.around.browsers.recent.retain(|known| known != key);
        let Some(view) = self.around.browsers.views.remove(key) else { return false };
        view.update(cx, |view, cx| {
            let had_keys = view.is_focused(window, cx);
            view.leave(cx);
            view.drop_picture(window);
            had_keys
        })
    }

    pub(super) fn forget_browsers(&mut self, thread: &Id, window: &mut Window, cx: &mut Context<Self>) {
        self.around.browsers.tabs.remove(thread);
        let keys: Vec<Key> = self.around.browsers.views.keys().filter(|key| key.thread == *thread).cloned().collect();
        for key in keys {
            self.forget_browser(&key, window, cx);
        }
    }

    /// Closes tabs for good.
    pub(super) fn close_browsers(&mut self, tabs: &[Id], window: &mut Window, cx: &mut Context<Self>) {
        let mut had_keys = false;
        for tab in tabs {
            let key = self.browser_key(tab);
            had_keys |= self.forget_browser(&key, window, cx);
            self.panels_mut().close_browser(tab);
            self.browse(BrowserCommand::Close(key));
        }
        self.arrange(window, cx);
        if had_keys {
            self.focus_next(window, cx);
        }
    }

    pub(super) fn draw_browsers_again(&self, cx: &mut Context<Self>) {
        for view in self.around.browsers.views.values() {
            view.update(cx, |_, cx| cx.notify());
        }
    }

    fn open_page_menu(&mut self, key: &Key, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.around.browsers.tab(key) else { return };
        let (has_page, is_here, zoom) = (tab.page.url().is_some(), tab.is_on_server(), tab.zoom());
        let appearance =
            |appearance| Item::new(Choice::Appear(appearance), true).with_mark(tab.appearance == appearance);
        let appearances = [Appearance::System, Appearance::Light, Appearance::Dark].map(appearance).into();
        let groups = vec![
            vec![
                Item::new(Choice::HardReload, has_page && is_here),
                Item::new(Choice::ShowDeviceToolbar, false),
                Item::new(Choice::Appearance, is_here).with_more(vec![appearances]),
            ],
            vec![
                Item::new(Choice::ZoomIn, is_here && zoom_step(zoom, true).is_some()),
                Item::new(Choice::ZoomOut, is_here && zoom_step(zoom, false).is_some()),
                Item::new(Choice::ResetZoom(zoom), is_here && zoom != 100),
            ],
            vec![
                Item::new(Choice::Profile, false).with_more(Vec::new()),
                Item::new(Choice::ClearCookies, is_here),
                Item::new(Choice::ClearCache, is_here),
            ],
        ];
        let key = key.clone();
        let choose = move |this: &mut Self, choice: &Choice, _: &mut Window, _: &mut Context<Self>| {
            let adjustment = match choice {
                Choice::HardReload => Some(Adjustment::HardReload),
                Choice::Appear(appearance) => Some(Adjustment::Appearance(*appearance)),
                Choice::ZoomIn => zoom_step(zoom, true).map(Adjustment::Zoom),
                Choice::ZoomOut => zoom_step(zoom, false).map(Adjustment::Zoom),
                Choice::ResetZoom(_) => Some(Adjustment::Zoom(100)),
                Choice::ClearCookies => Some(Adjustment::ClearCookies),
                Choice::ClearCache => Some(Adjustment::ClearCache),
                _ => None,
            };
            if let Some(adjustment) = adjustment {
                this.browse(BrowserCommand::Adjust(key.clone(), adjustment));
            }
        };
        self.open_menu(at, groups, choose, window, cx);
    }
}
