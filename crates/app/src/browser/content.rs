//! What shows instead of a page or on top of it: what could be opened, what went wrong, and what
//! the page asks for.

use gpui::{
    AnyElement, App, AppContext, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, ParentElement, SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use r3code_core::{
    browser::{self, Dialog, Download, Input, Page, SelectMenu, Trouble, address},
    client::BrowserCommand,
    theme::css::Part,
    time::{self, Ts},
};

use super::BrowserView;
use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    theme::{Fonts, fade, styled, theme},
    ui,
};

const WIDTH: f32 = 576.;
const MOST_RECENT: usize = 8;
const MENU_ROW: f32 = 28.;
const HIGHEST_MENU: f32 = 320.;
const MENU_PADDING: f32 = 4.;
const CARD_LINE: f32 = 22.75;

/// A page's question, and what the user answers.
pub(super) struct Ask {
    dialog: Dialog,
    focus: FocusHandle,
    /// What a page asks for, or the name that goes with a password.
    text: Option<Entity<Editor>>,
    password: Option<(FocusHandle, String)>,
}

impl Ask {
    pub fn new(dialog: Dialog, window: &mut Window, cx: &mut Context<BrowserView>) -> Self {
        let wants_password = dialog.auth_challenge_id.is_some();
        let text = (wants_password || &*dialog.kind == "prompt")
            .then(|| cx.new(|cx| Editor::line_with(&dialog.default_value, window, cx)));
        let password = wants_password.then(|| (cx.focus_handle(), String::new()));
        Self { dialog, focus: cx.focus_handle(), text, password }
    }

    pub fn is_focused(&self, window: &Window, cx: &App) -> bool {
        self.focus.is_focused(window)
            || self.text.as_ref().is_some_and(|text| text.read(cx).is_focused(window))
            || self.password.as_ref().is_some_and(|(focus, _)| focus.is_focused(window))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<BrowserView>) {
        match &self.text {
            Some(text) => text.update(cx, |text, cx| text.focus(window, cx)),
            None => window.focus(&self.focus, cx),
        }
    }
}

impl BrowserView {
    /// What lies over the page because there is nothing to see of it.
    pub(super) fn cover(&self, cx: &Context<Self>) -> Option<Div> {
        if !self.is_on_server() {
            return Some(Self::over(Self::words("This tab is open in the T3 Code desktop app.")));
        }
        if let Some(trouble) = &self.trouble {
            return Some(Self::over(self.trouble(trouble, cx)));
        }
        match self.page() {
            Page::Idle if self.destination.is_none() => Some(Self::over(self.offers(cx))),
            Page::Failed { url, code, description, download, .. } => {
                let page = match download {
                    Some(download) => self.downloaded(url, download, cx),
                    None => self.unreachable(url, *code, description, cx),
                };
                Some(Self::over(page))
            }
            _ if self.is_stalled => Some(Self::over(Self::words(
                "The server's browser loaded this page but is not drawing it. Try reloading, or open the page in a \
                 browser on this computer.",
            ))),
            _ => None,
        }
    }

    fn trouble(&self, trouble: &Trouble, cx: &Context<Self>) -> Div {
        let (words, command, again) = match trouble {
            Trouble::HostSetup { needs_libraries: false, command } => (
                "This server's host blocks the sandbox its browser runs in. Run this once on the host, then try again:"
                    .into(),
                Some(command.clone()),
                "Try again",
            ),
            Trouble::HostSetup { needs_libraries: true, command } => (
                "This server's host is missing libraries its browser needs. Run this once on the host, then try \
                 again:"
                    .into(),
                Some(command.clone()),
                "Try again",
            ),
            Trouble::Unavailable(reason) => (reason.clone(), None, "Try again"),
            Trouble::Refused => ("Browser connection was refused.".into(), None, "Reconnect"),
        };
        let command = command.map(|command| {
            div()
                .px(px(12.))
                .py(px(8.))
                .rounded(px(theme().round(6.)))
                .bg(theme().inline_code)
                .font(Fonts::get(cx).code())
                .text_size(px(12.))
                .text_color(theme().foreground)
                .child(ui::shared(&command))
        });
        let again = ui::outline_button("again", again).cursor_pointer().on_click(cx.listener(|this, _, _, cx| {
            this.trouble = None;
            this.send(BrowserCommand::Retry(this.key.clone()));
            cx.notify();
        }));
        let content = div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(12.))
            .child(ui::shared(&words))
            .children(command)
            .child(again);
        Self::words(content)
    }

    fn unreachable(&self, url: &str, code: i64, description: &str, cx: &Context<Self>) -> Div {
        let host = address::host(url).unwrap_or_else(|| url.to_owned());
        let label = match description {
            "" if code == 0 => "ERR_FAILED".to_owned(),
            "" => format!("ERR_{}", code.unsigned_abs()),
            description => description.to_owned(),
        };
        let why = format!(": {}.", browser::why(description));
        let host = div().font_weight(FontWeight::SEMIBOLD).text_color(theme().foreground).child(host);
        let details = self.has_details.then(|| {
            let tries = [
                "Checking your connection",
                "Confirming the dev server is running",
                "Checking the proxy and the firewall",
            ];
            let tries = tries.map(|what| div().text_color(theme().muted).child(format!("•  {what}")));
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .mt(px(24.))
                .p(px(16.))
                .rounded(px(theme().round(10.)))
                .border_1()
                .border_color(theme().border)
                .bg(theme().frame)
                .child(div().mb(px(4.)).font_weight(FontWeight::MEDIUM).child("Try:"))
                .children(tries)
        });
        let toggle = ui::outline_button("details", if self.has_details { "Hide details" } else { "Details" })
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| {
                this.has_details = !this.has_details;
                cx.notify();
            }));
        let label = div().mt(px(32.)).text_size(px(12.)).text_color(fade(theme().muted, 0.7)).child(label);
        let reload = solid_button("reload-page", "Reload").on_click(cx.listener(|this, _, _, cx| this.reload(cx)));
        problem_page("This site can't be reached")
            .child(div().flex().flex_wrap().text_color(theme().muted).child(host).child(why))
            .children(details)
            .child(label)
            .child(div().flex().justify_between().mt(px(32.)).child(toggle).child(reload))
    }

    /// The server gave a file that the browser can't show.
    fn downloaded(&self, url: &str, download: &Download, cx: &Context<Self>) -> Div {
        let from = address::host(url).unwrap_or_else(|| url.to_owned());
        let name = div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(theme().foreground)
            .child(ui::shared(&download.file_name));
        let outside = ui::outline_button("open-outside", "Open in browser")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, _, cx| this.open_outside(cx)));
        let download = download.clone();
        let save = solid_button("save-file", "Download")
            .on_click(cx.listener(move |this, _, window, cx| this.save(download.clone(), window, cx)));
        problem_page("This file can't be shown here")
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(4.))
                    .text_color(theme().muted)
                    .child(name)
                    .child(format!("from {from} was downloaded instead.")),
            )
            .child(div().flex().justify_end().gap(px(8.)).mt(px(32.)).child(outside).child(save))
    }

    // What could be opened -----------------------------------------------------------------------

    fn offers(&self, cx: &Context<Self>) -> AnyElement {
        if self.visits.is_empty() && self.servers.is_empty() {
            return nothing_yet().into_any_element();
        }
        let now = Ts::now();
        let heading = |symbol, name: &'static str| {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(theme().muted)
                .child(icon(symbol, 16., theme().muted))
                .child(name)
        };
        let recent = (!self.visits.is_empty()).then(|| {
            let rows = self.visits.iter().take(MOST_RECENT).enumerate().map(|(index, visit)| {
                let forgotten = visit.url.clone();
                let group = SharedString::from(format!("visit-{index}"));
                let forget = ui::icon_button("forget", Icon::X, 24., 14., theme().muted)
                    .invisible()
                    .group_hover(group.clone(), |style| style.visible())
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.stop_propagation();
                        cx.emit(super::Notice::Forgotten(forgotten.clone()));
                    }));
                let (name, when) = (address::short(&visit.url), time::relative(visit.at, now));
                self.offer(group, name.into(), when.into(), &visit.url, index > 0, cx).child(forget)
            });
            let list = list().children(rows);
            div().flex().flex_col().gap(px(12.)).child(heading(Icon::History, "Recently used")).child(list)
        });
        let servers = (!self.servers.is_empty()).then(|| {
            let rows = self.servers.iter().enumerate().map(|(index, server)| {
                let name = server.process_name.as_ref().map_or("Listening".into(), ui::shared);
                let place = format!("{}:{}", server.host, server.port);
                let group = SharedString::from(format!("server-{index}"));
                self.offer(group, name, place.into(), &server.url, index > 0, cx)
            });
            let note = div()
                .px(px(4.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme().muted)
                .child("Select a live local server to open it in this browser tab.");
            let list = list().children(rows);
            div()
                .flex()
                .flex_col()
                .gap(px(12.))
                .child(heading(Icon::RadioTower, "Local servers"))
                .child(list)
                .child(note)
        });
        let column = div().flex().flex_col().w_full().max_w(px(WIDTH)).gap(px(24.)).children(recent).children(servers);
        scrolled("offers").items_center().px(px(20.)).py(px(32.)).child(column).into_any_element()
    }

    /// A page that could be opened.
    fn offer(
        &self,
        group: SharedString,
        name: SharedString,
        more: SharedString,
        url: &str,
        has_line: bool,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let url = url.to_owned();
        let words = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .child(ui::cut_off(name).font_weight(FontWeight::MEDIUM))
            .child(ui::cut_off(more).text_size(px(12.)).line_height(px(16.)).text_color(theme().muted));
        div()
            .id(group.clone())
            .group(group)
            .flex()
            .items_center()
            .gap(px(12.))
            .p(px(12.))
            .cursor_pointer()
            .when(has_line, |row| row.border_t_1().border_color(fade(theme().border, 0.7)))
            .hover(|style| style.bg(fade(theme().accent, 0.5)))
            .on_click(cx.listener(move |this, _, window, cx| this.go(url.clone(), window, cx)))
            .child(small_window(28.))
            .child(words)
    }

    // What a page asks for -----------------------------------------------------------------------

    /// Everything that lies on top of a page.
    pub(super) fn cards(&self, cx: &Context<Self>) -> Option<Div> {
        let is_mine = self.is_mine();
        let asked = self.ask.as_ref().map(|ask| self.question(ask, is_mine, cx));
        let files = self.chooser.as_ref().filter(|_| is_mine).map(|chooser| {
            let (words, choose) = if chooser.takes_many {
                ("The page asks for files.", "Choose files")
            } else {
                ("The page asks for a file.", "Choose file")
            };
            let cancel = ui::outline_button("no-files", "Cancel")
                .cursor_pointer()
                .on_click(cx.listener(|this, _, _, cx| this.give_files(Vec::new(), cx)));
            let choose = solid_button("choose-files", choose)
                .on_click(cx.listener(|this, _, window, cx| this.choose_files(window, cx)));
            card().child(words).child(answers().child(cancel).child(choose))
        });
        let downloaded = self.download.as_ref().map(|download| {
            let save = {
                let download = download.clone();
                ui::outline_button("save-download", "Save")
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, window, cx| this.save(download.clone(), window, cx)))
            };
            let close = ui::icon_button("close-download", Icon::X, 24., 14., theme().muted).on_click(cx.listener(
                |this, _, _, cx| {
                    this.download = None;
                    cx.notify();
                },
            ));
            let row = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(ui::cut_off(format!("Downloaded {}", download.file_name)).flex_1())
                .child(save)
                .child(close);
            card().child(row)
        });
        let cards: Vec<_> = [asked, files, downloaded].into_iter().flatten().collect();
        if cards.is_empty() {
            return None;
        }
        let cards =
            div().absolute().top(px(8.)).left(px(8.)).right(px(8.)).flex().flex_col().gap(px(8.)).children(cards);
        Some(cards)
    }

    fn question(&self, ask: &Ask, is_mine: bool, cx: &Context<Self>) -> Div {
        let message = (!ask.dialog.message.is_empty()).then(|| div().child(ui::shared(&ask.dialog.message)));
        if !is_mine {
            let note = div().text_color(theme().muted).child("Take control to respond.");
            return card().children(message).child(note);
        }
        let named = |name: &'static str, field: Div| {
            let name = div().text_size(px(12.)).line_height(px(16.)).text_color(theme().muted).child(name);
            div().flex().flex_col().gap(px(4.)).child(name).child(field)
        };
        let text = ask.text.as_ref().map(|text| {
            let field = framed().child(div().h(px(CARD_LINE + 2. * editor::EDGE)).child(text.clone()));
            if ask.password.is_some() { named("Username", field) } else { field }
        });
        let password = ask.password.as_ref().map(|(focus, password)| {
            // Only how long it is can be seen.
            let dots = "•".repeat(password.chars().count());
            let field = framed()
                .pl(px(7.))
                .pt(px((28. - CARD_LINE) / 2. - 1.))
                .track_focus(focus)
                .child(ui::cut_off(dots))
                .on_mouse_down(MouseButton::Left, {
                    let focus = focus.clone();
                    move |_, window, cx| window.focus(&focus, cx)
                })
                .on_key_down(cx.listener(Self::write_password));
            named("Password", field)
        });
        let dismiss = ui::outline_button("dismiss", "Dismiss")
            .cursor_pointer()
            .on_click(cx.listener(|this, _, window, cx| this.answer(false, window, cx)));
        let accept =
            solid_button("accept", "Accept").on_click(cx.listener(|this, _, window, cx| this.answer(true, window, cx)));
        card()
            .track_focus(&ask.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                match &*event.keystroke.key {
                    "enter" => this.answer(true, window, cx),
                    "escape" => this.answer(false, window, cx),
                    "tab" => this.next_field(window, cx),
                    _ => return,
                }
                cx.stop_propagation();
            }))
            .children(message)
            .children(text)
            .children(password)
            .child(answers().child(dismiss).child(accept))
    }

    fn next_field(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = &self.ask else { return };
        match &ask.password {
            Some((focus, _)) if !focus.is_focused(window) => window.focus(focus, cx),
            _ => ask.focus(window, cx),
        }
    }

    fn write_password(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((_, password)) = self.ask.as_mut().and_then(|ask| ask.password.as_mut()) else { return };
        let stroke = &event.keystroke;
        let is_command = stroke.modifiers.control || stroke.modifiers.platform;
        match &*stroke.key {
            "enter" | "escape" | "tab" => return,
            "backspace" if is_command => password.clear(),
            "backspace" => drop(password.pop()),
            "v" if is_command => {
                let copied = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
                password.extend(copied.chars().filter(|character| !character.is_control()));
            }
            _ if is_command => return,
            _ => match &stroke.key_char {
                Some(written) => password.push_str(written),
                None => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn answer(&mut self, accept: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(ask) = self.ask.take() else { return };
        let text = ask.text.as_ref().map(|text| text.read(cx).draft().text().to_owned()).filter(|_| accept);
        let wants_password = ask.password.is_some();
        self.input(Input::Dialog {
            dialog_id: ask.dialog.dialog_id,
            accept,
            prompt_text: text.clone().filter(|_| !wants_password),
            auth_challenge_id: ask.dialog.auth_challenge_id,
            username: text.filter(|_| wants_password),
            password: ask.password.map(|(_, password)| password).filter(|_| accept),
        });
        window.focus(&self.focus, cx);
        cx.notify();
    }

    // The choices of a field ---------------------------------------------------------------------

    pub(super) fn choose_by_key(&mut self, key: &str, cx: &mut Context<Self>) {
        let Some((menu, active)) = &mut self.select else { return };
        match key {
            "up" | "down" => *active = next_option(menu, *active, key == "down"),
            "home" => *active = next_option(menu, None, true),
            "end" => *active = next_option(menu, None, false),
            "enter" | "space" => {
                if let Some(index) = *active {
                    return self.choose(index, cx);
                }
            }
            "escape" | "tab" => self.select = None,
            key => {
                let begins = |label: &str| label.trim_start().to_lowercase().starts_with(key);
                let from = active.map_or(0, |active| active + 1);
                let all = menu.options.iter().enumerate();
                let found = all.clone().skip(from).chain(all.take(from));
                let found = found.filter(|(_, option)| !option.is_disabled && begins(&option.label));
                if let Some((index, _)) = found.into_iter().next() {
                    *active = Some(index);
                }
            }
        }
        if let Some((_, Some(active))) = &self.select {
            self.select_scroll.scroll_to_item(*active);
        }
        cx.notify();
    }

    fn choose(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Some((menu, _)) = self.select.take_if(|(menu, _)| !menu.options[index].is_disabled) {
            self.input(Input::SelectMenu { id: menu.id, index });
            cx.notify();
        }
    }

    pub(super) fn menu(&self, cx: &Context<Self>) -> Option<Stateful<Div>> {
        let (menu, active) = self.select.as_ref().filter(|_| self.is_mine())?;
        let ((left, top), scale) = self.on_screen((menu.x, menu.y));
        let bottom = top + menu.height * scale;
        let room = f32::from(self.bounds.size.height);
        let wanted = (menu.options.len() as f32 * MENU_ROW + 2. * MENU_PADDING + 2.).min(HIGHEST_MENU);
        let (top, height) = place_menu(top, bottom, wanted, room);
        let rows = menu.options.iter().enumerate().map(|(index, option)| {
            let is_chosen = usize::try_from(menu.selected_index) == Ok(index);
            div()
                .id(index)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(MENU_ROW))
                .px(px(8.))
                .rounded(px(theme().round(6.)))
                .when(*active == Some(index), |row| row.bg(theme().accent))
                .map(|row| {
                    if option.is_disabled {
                        return row.text_color(fade(theme().muted, 0.64));
                    }
                    row.cursor_pointer()
                        .on_hover(cx.listener(move |this, is_over: &bool, _, cx| {
                            if let Some((_, active)) = this.select.as_mut().filter(|_| *is_over) {
                                *active = Some(index);
                                cx.notify();
                            }
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
                })
                .child(
                    div()
                        .flex_none()
                        .size(px(16.))
                        .when(is_chosen, |mark| mark.child(icon(Icon::Check, 16., theme().foreground))),
                )
                .child(ui::cut_off(&option.label))
        });
        let popup = div()
            .id("select")
            .absolute()
            .left(px(left.max(0.)))
            .top(px(top))
            .h(px(height))
            .min_w(px((menu.width * scale).max(128.)))
            .max_w_full()
            .flex()
            .flex_col()
            .p(px(MENU_PADDING))
            .rounded(px(theme().round(10.)))
            .border_1()
            .border_color(theme().popover_edge)
            .bg(theme().popover)
            .shadow_lg()
            .text_size(px(14.))
            .line_height(px(20.))
            .overflow_y_scroll()
            .track_scroll(&self.select_scroll)
            .occlude()
            .on_any_mouse_down(|_, window, cx| {
                // The page keeps the keys.
                window.prevent_default();
                cx.stop_propagation();
            })
            .children(rows);
        Some(popup)
    }
}

/// Puts a menu below its field, or above it if there is more room. Returns its top and height.
fn place_menu(top: f32, bottom: f32, wanted: f32, room: f32) -> (f32, f32) {
    let below = room - bottom;
    if below >= wanted || below >= top {
        (bottom, wanted.min(below.max(MENU_ROW)))
    } else {
        let height = wanted.min(top);
        (top - height, height)
    }
}

/// The next option that can be chosen. It stops at both ends.
fn next_option(menu: &SelectMenu, active: Option<usize>, is_down: bool) -> Option<usize> {
    let can_choose = |index: &usize| !menu.options[*index].is_disabled;
    let count = menu.options.len();
    let next = match (active, is_down) {
        (None, true) => (0..count).find(can_choose),
        (None, false) => (0..count).rev().find(can_choose),
        (Some(active), true) => (active + 1..count).find(can_choose),
        (Some(active), false) => (0..active).rev().find(can_choose),
    };
    next.or(active)
}

/// The button that most people want.
fn solid_button(id: &'static str, label: &'static str) -> Stateful<Div> {
    styled(div().border_color(theme().primary).bg(theme().primary), Part::Button)
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .h(px(24.))
        .px(px(7.))
        .rounded(px(theme().corner(Part::Button, 8.)))
        .border_1()
        .hover(|style| style.bg(fade(theme().primary, 0.9)))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().primary_text)
        .cursor_pointer()
        .child(label)
}

fn scrolled(id: &'static str) -> Stateful<Div> {
    div().id(id).flex().flex_col().size_full().overflow_y_scroll().text_size(px(14.)).line_height(px(20.))
}

fn problem_page(title: &'static str) -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .max_w(px(WIDTH))
        .mx_auto()
        .px(px(32.))
        .py(px(48.))
        .overflow_hidden()
        .text_size(px(14.))
        .line_height(px(22.75))
        .child(div().mb(px(24.)).child(icon(Icon::PageOff, 48., fade(theme().muted, 0.7))))
        .child(div().mb(px(12.)).text_size(px(24.)).line_height(px(30.)).font_weight(FontWeight::SEMIBOLD).child(title))
}

fn nothing_yet() -> Div {
    let title = div().text_size(px(20.)).line_height(px(28.)).font_weight(FontWeight::SEMIBOLD).child("No preview yet");
    let note = div().text_color(theme().muted).child(
        "Type a URL above, or run a dev script. Local servers this thread starts will show up here automatically.",
    );
    div()
        .flex()
        .flex_col()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .p(px(24.))
        .text_center()
        .text_size(px(14.))
        .line_height(px(20.))
        .child(div().mb(px(16.)).child(small_window(36.)))
        .child(title)
        .child(div().max_w(px(384.)).child(note))
}

/// Rows with lines between them.
fn list() -> Div {
    div()
        .flex()
        .flex_col()
        .overflow_hidden()
        .rounded(px(theme().round(12.)))
        .border_1()
        .border_color(fade(theme().border, 0.7))
}

/// A tiny drawing of a browser.
fn small_window(side: f32) -> Div {
    let dot = |color| div().size(px(3.)).rounded_full().bg(fade(color, 0.8));
    let line = |strength| div().h(px(2.)).rounded_full().bg(fade(theme().muted, strength));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(px(2.))
        .size(px(side))
        .p(px(4.))
        .rounded(px(theme().round(6.)))
        .border_1()
        .border_color(fade(theme().border, 0.6))
        .bg(theme().card)
        .child(
            div()
                .flex()
                .gap(px(2.))
                .mb(px(1.))
                .child(dot(theme().danger))
                .child(dot(theme().warning))
                .child(dot(theme().success)),
        )
        .child(line(0.3))
        .child(line(0.2).w(gpui::relative(0.6)))
}

fn card() -> Div {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .p(px(12.))
        .rounded(px(theme().round(10.)))
        .border_1()
        .border_color(theme().border)
        .bg(theme().popover)
        .shadow_lg()
        .text_size(px(14.))
        .line_height(px(20.))
        .occlude()
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
}

fn answers() -> Div {
    div().flex().justify_end().gap(px(8.))
}

/// A field in a card.
fn framed() -> Div {
    div()
        .h(px(28.))
        .overflow_hidden()
        .pl(px(7. - editor::EDGE))
        .pt(px((28. - CARD_LINE) / 2. - 1. - editor::EDGE))
        .line_height(px(CARD_LINE))
        .rounded(px(theme().round(8.)))
        .border_1()
        .border_color(theme().border)
}

#[cfg(test)]
mod tests {
    use r3code_core::browser::SelectOption;

    use super::*;

    #[test]
    fn menus_open_where_there_is_room() {
        assert_eq!(place_menu(100., 120., 200., 600.), (120., 200.));
        assert_eq!(place_menu(500., 520., 200., 600.), (300., 200.));
        assert_eq!(place_menu(100., 120., 300., 250.), (120., 130.), "where there is more of it");
    }

    #[test]
    fn options_that_cannot_be_chosen_are_skipped() {
        let option = |is_disabled| SelectOption { label: "a".into(), is_disabled };
        let options = vec![option(true), option(false), option(true), option(false)];
        let menu = SelectMenu { id: "1".into(), options, selected_index: 1, x: 0., y: 0., width: 10., height: 10. };
        assert_eq!([next_option(&menu, Some(1), true), next_option(&menu, Some(3), true)], [Some(3), Some(3)]);
        assert_eq!([next_option(&menu, Some(1), false), next_option(&menu, None, false)], [Some(1), Some(3)]);
    }
}
