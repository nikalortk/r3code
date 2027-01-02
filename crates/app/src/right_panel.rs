//! The panel next to a thread: a bar with a tab for everything that is open, and below it the
//! open tab, or else a list of what there could be.

use gpui::{
    AnyElement, Div, Entity, FontWeight, Hsla, InteractiveElement, MouseButton, MouseDownEvent, ParentElement,
    SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use r3code_core::{
    files::name_of,
    model::Id,
    pull_request::Reference,
    terminal::panels::{Layout, Page, Side, Tab},
};

use crate::{
    assets::{Icon, Symbol, icon},
    files::file_icon,
    header::{self, Toggles},
    panes::{Act, Label, OnAct, Panes, on_click, tab},
    terminal::TerminalView,
    theme::{fade, theme},
    ui,
};

const LIST: f32 = 320.;
const ROW: f32 = 32.;
const WIDEST_TAB: f32 = 144.;

/// What the thread allows the panel to show, of what not every thread has.
#[derive(Clone, Copy, Debug, Default)]
pub struct Ready {
    pub pull_request: bool,
    pub side_chat: bool,
}

impl Ready {
    pub const ALL: Self = Self { pull_request: true, side_chat: true };
}

/// What the panel can show.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Surface {
    Browser,
    Terminal,
    Files,
    Diff,
    PullRequest,
    LinkedItems,
    Device,
    Subagents,
    SideChat,
}

impl Surface {
    pub const ALL: [Self; 9] = [
        Self::Browser,
        Self::Terminal,
        Self::Files,
        Self::Diff,
        Self::PullRequest,
        Self::LinkedItems,
        Self::Device,
        Self::Subagents,
        Self::SideChat,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser",
            Self::Terminal => "Terminal",
            Self::Files => "Files",
            Self::Diff => "Diff",
            Self::PullRequest => "Pull request",
            Self::LinkedItems => "Linked items",
            Self::Device => "Device",
            Self::Subagents => "Subagents",
            Self::SideChat => "Side chat",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Self::Browser => "B",
            Self::Terminal => "T",
            Self::Files => "F",
            Self::Diff => "D",
            Self::PullRequest => "P",
            Self::LinkedItems => "L",
            Self::Device => "M",
            Self::Subagents => "A",
            Self::SideChat => "S",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Self::Browser => Icon::Earth,
            Self::Terminal => Icon::SquareTerminal,
            Self::Files => Icon::Files,
            Self::Diff => Icon::FileDiff,
            Self::PullRequest => Icon::PullRequest,
            Self::LinkedItems => Icon::LinkHorizontal,
            Self::Device => Icon::Smartphone,
            Self::Subagents => Icon::Bot,
            Self::SideChat => Icon::MessagesSquare,
        }
    }

    /// Whether R3 Code can show it already, for a thread that is ready for this much.
    pub fn is_ready(self, ready: Ready) -> bool {
        match self {
            Self::Terminal | Self::Files => true,
            Self::PullRequest => ready.pull_request,
            Self::SideChat => ready.side_chat,
            _ => false,
        }
    }

    /// The one that a key stands for.
    pub fn of_key(key: &str, ready: Ready) -> Option<Self> {
        Self::ALL.into_iter().find(|surface| surface.is_ready(ready) && surface.key().eq_ignore_ascii_case(key))
    }

    /// The next one that can be shown, or the one before. After the last one comes the first.
    pub fn next(from: Option<Self>, is_forward: bool, ready: Ready) -> Option<Self> {
        let ready: Vec<_> = Self::ALL.into_iter().filter(|surface| surface.is_ready(ready)).collect();
        let place = from.and_then(|from| ready.iter().position(|surface| *surface == from));
        let next = match place {
            Some(place) if is_forward => (place + 1) % ready.len(),
            Some(place) => (place + ready.len() - 1) % ready.len(),
            None if is_forward => 0,
            None => ready.len().checked_sub(1)?,
        };
        ready.get(next).copied()
    }
}

/// What the panel shows, and how.
pub struct Panel<'a> {
    pub layout: &'a Layout,
    pub view: &'a dyn Fn(&Id) -> Option<Entity<TerminalView>>,
    /// The side chat, if that is what shows.
    pub side_chat: Option<AnyElement>,
    /// What a terminal is called.
    pub name: &'a dyn Fn(&Id) -> SharedString,
    /// What a side chat's tab says.
    pub side_chat_label: &'a dyn Fn(&Id) -> Label,
    /// Where the bar's content begins.
    pub left: f32,
    /// The buttons that open the drawer and the panel.
    pub toggles: Toggles,
    /// Whether it takes the place of the thread. `None` when it can't.
    pub is_maximized: Option<bool>,
    /// What Enter opens from the list.
    pub chosen: Option<Surface>,
    /// The open file with the explorer next to it, if that is what shows.
    pub files: Option<Div>,
    /// The page of the pull request that shows.
    pub pull_request: Option<AnyElement>,
    /// The icon and the colour that a pull request has in its state.
    pub look: &'a dyn Fn(&Reference) -> (Icon, Hsla),
    pub ready: Ready,
    pub on_act: &'a OnAct,
}

impl Panel<'_> {
    pub fn show(mut self) -> Div {
        let side_chat = self.side_chat.take();
        let content = if let Some(files) = self.files.take() {
            files.flex_1().min_h_0()
        } else if let Some(page) = self.pull_request.take() {
            div().flex_1().min_h_0().child(page)
        } else if self.layout.is_empty() {
            self.list()
        } else if matches!(self.layout.active(), Some(Page::SideChat(_))) {
            div().flex_1().min_h_0().children(side_chat)
        } else {
            let Self { layout, view, name, on_act, .. } = self;
            div().flex_1().min_h_0().child(Panes { side: Side::Panel, layout, view, name, on_act }.show())
        };
        div().flex().flex_col().size_full().bg(theme().background).child(self.bar()).child(content)
    }

    fn bar(&self) -> Div {
        let on_act = self.on_act.clone();
        let add = ui::icon_button("add-surface", Icon::Plus, 24., 14., theme().muted)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |event, window, cx| on_act(&Act::Offer(event.position()), window, cx));
        let tabs = div()
            .id("surfaces")
            .flex()
            .items_center()
            .flex_shrink(1.)
            .min_w_0()
            .gap(px(4.))
            .overflow_x_scroll()
            .children(self.layout.tabs().iter().filter_map(|tab| self.tab(tab)));
        let maximize = self.is_maximized.map(|is_maximized| {
            let symbol = if is_maximized { Icon::Minimize } else { Icon::Maximize };
            header::button("maximize", symbol).on_click(on_click(self.on_act, Act::Maximize))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(header::HEIGHT))
            .pl(px(self.left))
            .pr(px(13.))
            .gap(px(4.))
            .bg(theme().header)
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move())
            .child(tabs)
            .child(add)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_none()
                    .gap(px(4.))
                    .pl(px(8.))
                    .children(maximize)
                    .children(self.toggles.show(self.on_act)),
            )
    }

    /// Terminals next to each other share a tab, which has the name of the one that is used.
    fn tab(&self, shown: &Tab) -> Option<Stateful<Div>> {
        let active = self.layout.active();
        let used = shown.pages().into_iter().find(|page| Some(page) == active);
        let is_active = used.is_some();
        let page = used.or(shown.first())?;
        let (id, label) = match &page {
            Page::Terminal(terminal) => {
                (format!("surface-{terminal}"), Label::new(Icon::SquareTerminal, (self.name)(terminal)))
            }
            Page::SideChat(chat) => (format!("surface-{chat}"), (self.side_chat_label)(chat)),
            Page::Explorer => {
                ("surface-files".into(), Label::new(Surface::Files.icon(), Surface::Files.label().into()))
            }
            Page::File(path) => {
                let (symbol, color) = file_icon(path);
                let name = SharedString::new(name_of(path));
                (format!("file-{path}"), Label { symbol, color: Some(color), dot: None, name })
            }
            Page::PullRequest(reference) => {
                let (symbol, color) = (self.look)(reference);
                let name = format!("#{}", reference.number).into();
                let id = format!("pull-request-{}-{}", reference.repository, reference.number);
                (id, Label { symbol: Symbol::Icon(symbol), color: Some(color), dot: None, name })
            }
        };
        let press = |act: fn(Page, &MouseDownEvent) -> Act| {
            let (on_act, page) = (self.on_act.clone(), page.clone());
            move |event: &MouseDownEvent, window: &mut gpui::Window, cx: &mut gpui::App| {
                cx.stop_propagation();
                on_act(&act(page.clone(), event), window, cx);
            }
        };
        // One that the next file takes the place of is written like this.
        let is_preview = matches!(shown, Tab::File { is_kept: false, .. });
        let (on_act, clicked) = (self.on_act.clone(), page.clone());
        let tab = tab(id.into(), label, is_active, Act::Close(page.clone()), self.on_act)
            .when(is_preview, |tab| tab.italic())
            .gap(px(2.))
            .max_w(px(WIDEST_TAB))
            .hover(|style| style.bg(theme().accent))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, press(|page, _| Act::Close(page)))
            .on_mouse_down(MouseButton::Right, press(|page, event| Act::TabMenu(page, event.position)))
            .on_click(move |event, window, cx| {
                cx.stop_propagation();
                match &clicked {
                    Page::File(path) if event.click_count() > 1 => on_act(&Act::Keep(path.clone()), window, cx),
                    _ => on_act(&Act::Show(clicked.clone()), window, cx),
                }
            });
        Some(tab)
    }

    /// What the panel could show.
    fn list(&self) -> Div {
        let title = div()
            .mb(px(12.))
            .text_center()
            .text_size(px(14.))
            .line_height(px(20.))
            .font_weight(FontWeight::MEDIUM)
            .child("Open a surface");
        let rows = div().flex().flex_col().gap(px(2.)).children(Surface::ALL.map(|surface| self.choice(surface)));
        let list = div().w_full().max_w(px(LIST)).py(px(24.)).child(title).child(rows);
        div()
            .flex()
            .flex_1()
            .min_h_0()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .px(px(24.))
            .pb(px(header::HEIGHT))
            .child(list)
    }

    fn choice(&self, surface: Surface) -> Stateful<Div> {
        let row = div()
            .id(surface.label())
            .flex()
            .items_center()
            .gap(px(10.))
            .h(px(ROW))
            .px(px(10.))
            .rounded(px(theme().round(8.)))
            .text_size(px(14.))
            .line_height(px(20.))
            .child(icon(surface.icon(), 16., theme().foreground).flex_none())
            .child(ui::cut_off(surface.label()).flex_1())
            .child(key_hint(surface.key()));
        if !surface.is_ready(self.ready) {
            return row.opacity(0.5);
        }
        let on_act = self.on_act.clone();
        row.cursor_pointer()
            .when(self.chosen == Some(surface), |row| row.bg(fade(theme().accent, 0.6)))
            .hover(|style| style.bg(fade(theme().accent, 0.6)))
            .on_hover(move |is_over, window, cx| on_act(&Act::PointAt(is_over.then_some(surface)), window, cx))
            .on_click(on_click(self.on_act, Act::Open(surface)))
    }
}

/// A key that does the same as what it is next to.
fn key_hint(key: &'static str) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .h(px(20.))
        .min_w(px(20.))
        .px(px(4.))
        .rounded(px(theme().round(4.)))
        .bg(fade(theme().foreground, 0.07))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .child(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_only_open_what_works() {
        use Surface::{Browser, Files, PullRequest, SideChat, Terminal};
        let none = Ready::default();
        let all = Ready::ALL;
        assert_eq!(Surface::of_key("t", none), Some(Terminal));
        assert_eq!(Surface::of_key("F", none), Some(Files));
        assert_eq!(Surface::of_key("b", all), None);
        assert!(!Browser.is_ready(all));
        assert_eq!([Surface::of_key("s", all), Surface::of_key("s", none)], [Some(SideChat), None]);
        assert_eq!([Surface::of_key("p", all), Surface::of_key("p", none)], [Some(PullRequest), None]);
        let ends = |ready| [Surface::next(None, true, ready), Surface::next(None, false, ready)];
        assert_eq!(ends(none), [Some(Terminal), Some(Files)]);
        assert_eq!(ends(all), [Some(Terminal), Some(SideChat)]);
        assert_eq!(ends(Ready { side_chat: false, ..all }), [Some(Terminal), Some(PullRequest)]);
        assert_eq!(Surface::next(Some(Files), true, all), Some(PullRequest));
        assert_eq!(Surface::next(Some(PullRequest), true, all), Some(SideChat));
        assert_eq!(Surface::next(Some(SideChat), true, all), Some(Terminal));
    }

    #[test]
    fn every_key_is_used_once() {
        let mut keys = Surface::ALL.map(Surface::key);
        keys.sort_unstable();
        assert!(keys.windows(2).all(|pair| pair[0] != pair[1]));
    }
}
