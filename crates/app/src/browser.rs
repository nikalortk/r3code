//! A tab of the browser: the bar with its address, and the page below it. The server's browser
//! draws the page, and gets what the user does with it.

mod content;
mod page;

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt, App, AppContext, Bounds, ClipboardItem, Context, Div, Entity, EventEmitter, FocusHandle,
    InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, MouseButton, ParentElement, PathPromptOptions, Pixels,
    Point, Render, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Task,
    Transformation, Window, actions, div, percentage, prelude::FluentBuilder, px, relative,
};
use r3code_core::{
    browser::{
        Adjustment, Control, Controller, Download, FileChooser, Input, Key, LocalServer, Page, Room, SelectMenu, Tab,
        Trouble, zoom_step,
    },
    client::{BrowserCommand, Client, Command, PageEvent},
    preferences::Visit,
};

use self::{content::Ask, page::Gesture};
use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    images::Picture,
    theme::{fade, theme},
    ui,
};

const BAR: f32 = 40.;
const FIELD: f32 = 28.;
const FIELD_LINE: f32 = 22.75;
const CONTEXT: Option<&str> = Some("Browser");
/// Pages that load but never show have a problem that only the user can solve.
const STALLED: Duration = Duration::from_secs(10);
/// How long an agent's pointer stays bright after it has moved.
const BRIGHT: Duration = Duration::from_millis(700);

actions!(browser, [Reload, EditAddress, ZoomIn, ZoomOut, ResetZoom]);

/// T3 Code's shortcuts in its browser.
pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    let [reload, address, larger, larger_too, smaller, usual] = ["cmd-r", "cmd-l", "cmd-=", "cmd-+", "cmd--", "cmd-0"];
    #[cfg(not(target_os = "macos"))]
    let [reload, address, larger, larger_too, smaller, usual] =
        ["ctrl-r", "ctrl-l", "ctrl-=", "ctrl-+", "ctrl--", "ctrl-0"];
    cx.bind_keys([
        KeyBinding::new(reload, Reload, CONTEXT),
        KeyBinding::new(address, EditAddress, CONTEXT),
        KeyBinding::new(larger, ZoomIn, CONTEXT),
        KeyBinding::new(larger_too, ZoomIn, CONTEXT),
        KeyBinding::new(smaller, ZoomOut, CONTEXT),
        KeyBinding::new(usual, ResetZoom, CONTEXT),
    ]);
}

/// What the window around a tab has to know.
pub enum Notice {
    /// It gets the keys now.
    Focused,
    /// The user wants the tab's menu at this place in the window.
    Menu(Point<Pixels>),
    /// The page opened another tab.
    Popup(Arc<str>),
    /// The user went to a page.
    Visited(String),
    /// The user no longer wants to be offered a page.
    Forgotten(Arc<str>),
    Problem(&'static str, SharedString),
}

/// What an agent's pointer did last.
struct Agent {
    at: (f32, f32),
    /// Counts the clicks, so that each of them shows.
    clicks: usize,
    is_bright: bool,
    _fade: Task<()>,
}

/// The address while the user writes another one.
struct Address {
    editor: Entity<Editor>,
    _blur: Subscription,
}

pub struct BrowserView {
    key: Key,
    client: Client,
    /// What the server knows of the tab. `None` until it has said so.
    tab: Option<Tab>,
    /// Whether the server draws the page for this app now.
    room: Option<Room>,
    /// Where the page is in the window.
    bounds: Bounds<Pixels>,
    picture: Option<Picture>,
    /// How large the page is, in its own units.
    viewport: Option<(f32, f32)>,
    control: Option<Control>,
    trouble: Option<Trouble>,
    /// The page has loaded, but there is no picture of it.
    is_stalled: bool,
    _stall: Option<Task<()>>,
    /// Gets the keys that are meant for the page.
    focus: FocusHandle,
    gesture: Gesture,
    /// What an input method is composing.
    composing: String,
    address: Option<Address>,
    /// Where the user wanted to go before the page could be used.
    destination: Option<String>,
    agent: Option<Agent>,
    /// The choices of a field, and the one that the arrow keys are on.
    select: Option<(SelectMenu, Option<usize>)>,
    select_scroll: ScrollHandle,
    chooser: Option<FileChooser>,
    download: Option<Download>,
    ask: Option<Ask>,
    has_details: bool,
    /// Offered while nothing is open.
    visits: Vec<Visit>,
    servers: Arc<[LocalServer]>,
}

impl EventEmitter<Notice> for BrowserView {}

impl BrowserView {
    pub fn new(client: Client, key: Key, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        cx.on_focus(&focus, window, |_, _, cx| cx.emit(Notice::Focused)).detach();
        cx.on_blur(&focus, window, |this, _, cx| this.let_go(cx)).detach();
        cx.observe_window_activation(window, |this, window, cx| {
            if !window.is_window_active() {
                this.let_go(cx);
            }
        })
        .detach();
        Self {
            key,
            client,
            tab: None,
            room: None,
            bounds: Bounds::default(),
            picture: None,
            viewport: None,
            control: None,
            trouble: None,
            is_stalled: false,
            _stall: None,
            focus,
            gesture: Gesture::default(),
            composing: String::new(),
            address: None,
            destination: None,
            agent: None,
            select: None,
            select_scroll: ScrollHandle::new(),
            chooser: None,
            download: None,
            ask: None,
            has_details: false,
            visits: Vec::new(),
            servers: Arc::default(),
        }
    }

    /// Lets the user write an address if there is no page yet.
    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_idle() && self.is_on_server() {
            self.edit_address(window, cx);
        } else {
            window.focus(&self.focus, cx);
        }
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        let is_writing = |address: &Address| address.editor.read(cx).is_focused(window);
        self.focus.is_focused(window)
            || self.address.as_ref().is_some_and(is_writing)
            || self.ask.as_ref().is_some_and(|ask| ask.is_focused(window, cx))
    }

    fn send(&self, command: BrowserCommand) {
        self.client.send(Command::Browser(command));
    }

    fn input(&self, input: Input) {
        self.send(BrowserCommand::Input(self.key.clone(), input));
    }

    fn adjust(&self, adjustment: Adjustment) {
        self.send(BrowserCommand::Adjust(self.key.clone(), adjustment));
    }

    fn page(&self) -> &Page {
        self.tab.as_ref().map_or(&Page::Idle, |tab| &tab.page)
    }

    pub fn url(&self) -> Option<&Arc<str>> {
        self.page().url()
    }

    pub fn is_idle(&self) -> bool {
        *self.page() == Page::Idle
    }

    /// Tabs of T3 Code's desktop app can't show here. A new one is on the server.
    fn is_on_server(&self) -> bool {
        self.tab.as_ref().is_none_or(Tab::is_on_server)
    }

    fn is_mine(&self) -> bool {
        self.control.as_ref().is_some_and(Control::is_mine)
    }

    /// Nobody sees it for now. Once it is drawn again, it goes on where it was.
    pub fn leave(&mut self, cx: &mut Context<Self>) {
        if self.room.take().is_some() {
            self.let_go(cx);
            self.send(BrowserCommand::Leave(self.key.clone()));
            self.disconnected();
            self._stall = None;
            cx.notify();
        }
    }

    /// Frees what the graphics card holds of the page.
    pub fn drop_picture(&mut self, window: &mut Window) {
        if let Some(picture) = self.picture.take() {
            _ = window.drop_image(picture.image);
        }
    }

    pub fn set_tab(&mut self, tab: &Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab.as_ref() == Some(tab) {
            return;
        }
        let was_idle = self.is_idle();
        if self.url() != tab.page.url() {
            self.has_details = false;
            self.download = None;
        }
        self.tab = Some(tab.clone());
        if was_idle && !self.is_idle() {
            // The field had the keys while there was nothing else.
            if self.address.as_ref().is_some_and(|address| address.editor.read(cx).is_focused(window)) {
                self.end_address(window, cx);
            }
            self.watch_for_stall(cx);
        }
        cx.notify();
    }

    /// What to offer while no page is open.
    pub fn set_offers(&mut self, visits: &[Visit], servers: &Arc<[LocalServer]>, cx: &mut Context<Self>) {
        if self.visits != visits || self.servers != *servers {
            self.visits = visits.to_vec();
            self.servers = servers.clone();
            cx.notify();
        }
    }

    pub fn handle(&mut self, event: PageEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event {
            PageEvent::Frame(frames) => {
                let Some(picture) = frames.take().and_then(Picture::new) else { return };
                self.drop_picture(window);
                self.picture = Some(picture);
                self.is_stalled = false;
                self._stall = None;
                if !matches!(self.page(), Page::Loading { .. } | Page::Loaded { .. }) {
                    // Nobody would see it.
                    return;
                }
            }
            PageEvent::Viewport { width, height } => self.viewport = Some((width, height)),
            PageEvent::Control(control) => {
                let is_first = self.control.is_none();
                self.trouble = None;
                if control.dialog != self.control.as_ref().and_then(|control| control.dialog.clone()) {
                    let had_keys = self.ask.take().is_some_and(|ask| ask.is_focused(window, cx));
                    self.ask = control.dialog.clone().map(|dialog| Ask::new(dialog, window, cx));
                    match &self.ask {
                        Some(ask) if control.is_mine() && self.focus.is_focused(window) => ask.focus(window, cx),
                        None if had_keys => window.focus(&self.focus, cx),
                        _ => {}
                    }
                }
                if !control.is_mine() {
                    self.select = None;
                }
                self.control = Some(control);
                if is_first {
                    self.watch_for_stall(cx);
                }
                if self.is_mine()
                    && let Some(url) = self.destination.take()
                {
                    self.input(Input::Navigate { url });
                }
            }
            PageEvent::Disconnected => self.disconnected(),
            PageEvent::Trouble(trouble) => {
                self.disconnected();
                self.trouble = Some(trouble);
            }
            PageEvent::Clipboard(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            PageEvent::Pointer { x, y, is_click } => self.follow_agent((x, y), is_click, cx),
            PageEvent::Select(menu) => {
                self.select = menu.map(|menu| {
                    let active = usize::try_from(menu.selected_index).ok().filter(|index| *index < menu.options.len());
                    (menu, active)
                });
                if let Some((_, Some(active))) = &self.select {
                    self.select_scroll.scroll_to_item(*active);
                }
            }
            PageEvent::Files(chooser) => self.chooser = chooser,
            PageEvent::Popup(tab) => return cx.emit(Notice::Popup(tab)),
            PageEvent::Download(download) => self.download = Some(download),
        }
        cx.notify();
    }

    /// What belongs to a connection ends with it.
    fn disconnected(&mut self) {
        self.control = None;
        self.select = None;
        self.chooser = None;
        self.agent = None;
        self.ask = None;
    }

    /// Tells the user if a page has loaded but there is never a picture of it.
    fn watch_for_stall(&mut self, cx: &Context<Self>) {
        self.is_stalled = false;
        self._stall = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(STALLED).await;
            _ = this.update(cx, |this, cx| {
                this.is_stalled = this.picture.is_none() && matches!(this.page(), Page::Loaded { .. });
                cx.notify();
            });
        }));
    }

    fn follow_agent(&mut self, at: (f32, f32), is_click: bool, cx: &Context<Self>) {
        let clicks = self.agent.as_ref().map_or(0, |agent| agent.clicks) + usize::from(is_click);
        let fade = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(BRIGHT).await;
            _ = this.update(cx, |this, cx| {
                if let Some(agent) = &mut this.agent {
                    agent.is_bright = false;
                    cx.notify();
                }
            });
        });
        self.agent = Some(Agent { at, clicks, is_bright: true, _fade: fade });
    }

    // Going somewhere ----------------------------------------------------------------------------

    fn go(&mut self, url: String, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(Notice::Visited(url.clone()));
        if self.is_mine() {
            self.input(Input::Navigate { url });
        } else {
            self.destination = Some(url);
        }
        self.address = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(address) = &self.address else { return };
        let text = address.editor.read(cx).draft().text().to_owned();
        if text.trim().is_empty() {
            return;
        }
        match self.client.browser_settings().resolve(&text) {
            Ok(url) => self.go(url, window, cx),
            Err(error) => cx.emit(Notice::Problem("Could not open this address", error.to_string().into())),
        }
    }

    /// Whether the user can go elsewhere with this tab. Until there is a connection, that waits.
    fn can_navigate(&self) -> bool {
        self.is_on_server() && self.control.as_ref().is_none_or(Control::is_mine)
    }

    fn edit_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_navigate() {
            return window.focus(&self.focus, cx);
        }
        if self.address.is_none() {
            let url = self.url().cloned().unwrap_or_default();
            let editor = cx.new(|cx| Editor::line_with(&url, window, cx));
            let focus = editor.read(cx).focus_handle().clone();
            let blur = cx.on_blur(&focus, window, |this, window, cx| {
                // Another window can have the keys for a while. What is written stays.
                if window.is_window_active() && !this.is_idle() {
                    this.address = None;
                }
                cx.notify();
            });
            self.address = Some(Address { editor, _blur: blur });
        }
        if let Some(address) = &self.address {
            address.editor.update(cx, |editor, cx| editor.focus(window, cx));
        }
        cx.emit(Notice::Focused);
        cx.notify();
    }

    fn end_address(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.address = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn reload(&mut self, cx: &mut Context<Self>) {
        match self.page() {
            Page::Idle => {}
            Page::Loading { .. } => self.input(Input::StopLoading),
            _ => self.input(Input::Reload {}),
        }
        cx.notify();
    }

    fn zoom(&self, is_in: bool) {
        let zoom = self.tab.as_ref().map_or(100, Tab::zoom);
        if let Some(zoom) = zoom_step(zoom, is_in) {
            self.adjust(Adjustment::Zoom(zoom));
        }
    }

    fn open_outside(&self, cx: &App) {
        let is_web = |url: &&Arc<str>| url.starts_with("http://") || url.starts_with("https://");
        if let Some(url) = self.url().filter(is_web) {
            cx.open_url(url);
        }
    }

    // Files --------------------------------------------------------------------------------------

    /// Lets the user choose where a file goes that the page gave.
    fn save(&mut self, download: Download, window: &Window, cx: &mut Context<Self>) {
        let folder = std::env::home_dir().map(|home| home.join("Downloads")).filter(|folder| folder.is_dir());
        let folder = folder.or_else(std::env::home_dir).unwrap_or_else(|| PathBuf::from("/"));
        let chosen = cx.prompt_for_new_path(&folder, Some(&download.file_name));
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            _ = this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(to))) => {
                    this.send(BrowserCommand::Save { key: this.key.clone(), download: download.id, to });
                    this.download = None;
                    cx.notify();
                }
                Ok(Err(error)) => Self::no_file_dialog(&error.to_string(), cx),
                Ok(Ok(None)) | Err(_) => {}
            });
        })
        .detach();
    }

    fn no_file_dialog(reason: &str, cx: &mut Context<Self>) {
        let reason = reason.lines().next().unwrap_or_default().to_owned();
        cx.emit(Notice::Problem("Couldn't open the file dialog", reason.into()));
    }

    fn give_files(&mut self, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        if let Some(chooser) = self.chooser.take() {
            self.send(BrowserCommand::GiveFiles { key: self.key.clone(), chooser: chooser.id, files });
            cx.notify();
        }
    }

    fn choose_files(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(chooser) = &self.chooser else { return };
        let id = chooser.id.clone();
        let options = PathPromptOptions { files: true, directories: false, multiple: chooser.takes_many, prompt: None };
        let chosen = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            _ = this.update(cx, |this, cx| {
                // The page may wait for something else by now.
                if this.chooser.as_ref().is_none_or(|chooser| chooser.id != id) {
                    return;
                }
                match chosen {
                    Ok(Ok(Some(files))) => this.give_files(files, cx),
                    Ok(Err(error)) => Self::no_file_dialog(&error.to_string(), cx),
                    Ok(Ok(None)) | Err(_) => {}
                }
            });
        })
        .detach();
    }

    // How it looks -------------------------------------------------------------------------------

    fn bar(&self, window: &Window, cx: &Context<Self>) -> Div {
        let (can_go_back, can_go_forward) =
            self.tab.as_ref().map_or((false, false), |tab| (tab.can_go_back, tab.can_go_forward));
        let is_mine = self.is_mine();
        let is_loading = matches!(self.page(), Page::Loading { .. });
        let history = |id, symbol, delta: i8, is_enabled: bool| {
            button(id, icon(symbol, 14., theme().muted), is_enabled && is_mine).when(is_enabled && is_mine, |button| {
                button.on_click(cx.listener(move |this, _, _, _| this.input(Input::History { delta })))
            })
        };
        let turning = icon(Icon::RefreshCw, 14., theme().muted);
        let turning = if is_loading {
            turning
                .with_animation("loading", Animation::new(Duration::from_secs(1)).repeat(), |svg, turned| {
                    svg.with_transformation(Transformation::rotate(percentage(turned)))
                })
                .into_any_element()
        } else {
            turning.into_any_element()
        };
        let can_reload = is_mine && !self.is_idle();
        let reload = button("reload", turning, can_reload)
            .when(can_reload, |button| button.on_click(cx.listener(|this, _, _, cx| this.reload(cx))));
        let more = button("more", icon(Icon::EllipsisVertical, 14., theme().muted), self.tab.is_some())
            .on_click(cx.listener(|_, event: &gpui::ClickEvent, _, cx| cx.emit(Notice::Menu(event.position()))));
        let buttons = div()
            .flex()
            .flex_none()
            .gap(px(2.))
            .child(history("back", Icon::ArrowLeft, -1, can_go_back))
            .child(history("forward", Icon::ArrowRight, 1, can_go_forward))
            .child(reload);
        div()
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .h(px(BAR))
            .px(px(8.))
            .border_b_1()
            .border_color(fade(theme().border, 0.6))
            .child(buttons)
            .child(self.field(window, cx))
            .child(button("float", icon(Icon::PictureInPicture, 14., theme().muted), false))
            .child(more)
            .when(is_loading, |bar| bar.child(loading_line(self.url())))
    }

    fn field(&self, window: &Window, cx: &Context<Self>) -> Stateful<Div> {
        const GROUP: &str = "address";
        let top = (FIELD - FIELD_LINE) / 2.;
        let field = div()
            .id(GROUP)
            .group(GROUP)
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(FIELD))
            .overflow_hidden()
            .rounded(px(theme().round(8.)))
            .text_size(px(14.))
            .line_height(px(FIELD_LINE));
        let hint = || div().absolute().left(px(8.)).top(px(top)).text_color(theme().muted).child("Search or enter URL");
        if let Some(address) = &self.address {
            let is_empty = address.editor.read(cx).draft().text().is_empty();
            return field
                .border_1()
                .border_color(if address.editor.read(cx).is_focused(window) { theme().focus } else { theme().border })
                .pl(px(8. - 1. - editor::EDGE))
                .pt(px(top - 1. - editor::EDGE))
                .when(is_empty, |field| field.child(hint().left(px(7.)).top(px(top - 1.))))
                .child(div().h(px(FIELD_LINE + 2. * editor::EDGE)).child(address.editor.clone()))
                .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                    match &*event.keystroke.key {
                        "enter" => this.submit(window, cx),
                        "escape" => this.end_address(window, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }));
        }
        let can_navigate = self.can_navigate();
        let shown = self.url().cloned().or_else(|| self.destination.clone().map(Into::into));
        let label = match shown {
            Some(url) => ui::cut_off(url).px(px(8.)).pt(px(top)).text_color(theme().foreground),
            None => hint(),
        };
        let outside = ui::icon_button("outside", Icon::ExternalLink, 20., 12., theme().muted)
            .absolute()
            .right(px(4.))
            .top(px(4.))
            .bg(theme().accent_on_background)
            .invisible()
            .group_hover(GROUP, |style| style.visible())
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, _, cx| {
                cx.stop_propagation();
                this.open_outside(cx);
            }));
        field
            .child(label)
            .when(can_navigate, |field| {
                field
                    .cursor_text()
                    .hover(|style| style.bg(fade(theme().accent, 0.4)))
                    .on_mouse_down(MouseButton::Left, |_, window, _| window.prevent_default())
                    .on_click(cx.listener(|this, _, window, cx| this.edit_address(window, cx)))
            })
            .when(!can_navigate, |field| field.opacity(0.64))
            .when(self.url().is_some(), |field| field.child(outside))
    }

    /// Says who uses the page, and lets the user take or give that back.
    fn control_bar(&self, cx: &Context<Self>) -> Div {
        let control = self.control.as_ref();
        let words = match control {
            None if self.trouble.is_some() => "Not connected",
            None => "Connecting...",
            Some(control) if !control.can_operate => "Read-only",
            Some(control) => match control.controller {
                Controller::You => "You have control",
                Controller::Agent => "Agent has control",
                Controller::AnotherViewer => "Another viewer has control",
                Controller::Unclaimed => "Watching",
            },
        };
        let button = control.filter(|control| control.can_operate).map(|control| {
            let (label, input) = match control.controller {
                Controller::You => ("Release control", Input::ReleaseControl),
                _ => ("Take control", Input::TakeControl),
            };
            let button = ui::outline_button("control", label);
            if control.controller == Controller::AnotherViewer {
                button.opacity(0.64)
            } else {
                button.cursor_pointer().on_click(cx.listener(move |this, _, _, _| this.input(input.clone())))
            }
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .min_h(px(33.))
            .px(px(8.))
            .py(px(4.))
            .border_b_1()
            .border_color(theme().border)
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().muted)
            .child(words)
            .children(button)
    }
}

impl Render for BrowserView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_on_server = self.is_on_server();
        div()
            .id("browser")
            .key_context("Browser")
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .bg(theme().background)
            .on_action(cx.listener(|this, _: &Reload, _, cx| this.reload(cx)))
            .on_action(cx.listener(|this, _: &EditAddress, window, cx| this.edit_address(window, cx)))
            .on_action(cx.listener(|this, _: &ZoomIn, _, _| this.zoom(true)))
            .on_action(cx.listener(|this, _: &ZoomOut, _, _| this.zoom(false)))
            .on_action(cx.listener(|this, _: &ResetZoom, _, _| this.adjust(Adjustment::Zoom(100))))
            .child(self.bar(window, cx))
            .when(is_on_server, |view| view.child(self.control_bar(cx)))
            .child(self.area(cx))
    }
}

/// A button of the bar. Those that can't do anything now are paler.
fn button(id: &'static str, symbol: impl IntoElement, is_enabled: bool) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(24.))
        .rounded(px(theme().round(6.)))
        .map(|button| if is_enabled { button.hover(|style| style.bg(theme().accent)) } else { button.opacity(0.5) })
        .child(symbol)
}

/// Grows while a page loads, and never quite gets to the end.
fn loading_line(url: Option<&Arc<str>>) -> impl IntoElement {
    let id = SharedString::from(format!("loading-{}", url.map_or("", |url| url)));
    let line = div().absolute().bottom(px(-1.)).left_0().h(px(2.)).bg(theme().primary);
    line.with_animation(id, Animation::new(Duration::from_millis(5300)), |line, passed| {
        let done = 1. - (1. - passed).powi(5);
        line.w(relative(0.04 + 0.86 * done))
    })
}
