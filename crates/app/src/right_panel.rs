//! The panel next to a thread: a bar with a tab for everything that is open, and below it the
//! open tab, or else a list of what there could be.

use gpui::{
    AnyElement, Div, Entity, FontWeight, InteractiveElement, MouseButton, MouseDownEvent, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, px,
};
use r3code_core::{
    model::Id,
    terminal::panels::{Group, Kind, Layout, Side},
};

use crate::{
    assets::{Icon, icon},
    header::{self, Toggles},
    panes::{Act, OnAct, Panes, TabLook, on_click, tab},
    terminal::TerminalView,
    theme::{fade, theme},
    ui,
};

const LIST: f32 = 320.;
const ROW: f32 = 32.;
const WIDEST_TAB: f32 = 144.;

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

    /// Whether R3 Code can show it already. Not every thread can have side chats.
    pub fn is_ready(self, can_chat: bool) -> bool {
        self == Self::Terminal || self == Self::SideChat && can_chat
    }

    /// The one that a key stands for.
    pub fn of_key(key: &str, can_chat: bool) -> Option<Self> {
        Self::ALL.into_iter().find(|surface| surface.is_ready(can_chat) && surface.key().eq_ignore_ascii_case(key))
    }

    /// The next one that can be shown, or the one before. After the last one comes the first.
    pub fn next(from: Option<Self>, is_forward: bool, can_chat: bool) -> Option<Self> {
        let ready: Vec<_> = Self::ALL.into_iter().filter(|surface| surface.is_ready(can_chat)).collect();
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
    pub can_chat: bool,
    pub tab: &'a dyn Fn(Kind, &Id) -> TabLook,
    /// Where the bar's content begins.
    pub left: f32,
    /// The buttons that open the drawer and the panel.
    pub toggles: Toggles,
    /// Whether it takes the place of the thread. `None` when it can't.
    pub is_maximized: Option<bool>,
    /// What Enter opens from the list.
    pub chosen: Option<Surface>,
    pub on_act: &'a OnAct,
}

impl Panel<'_> {
    pub fn show(mut self) -> Div {
        let side_chat = self.side_chat.take();
        let content = if self.layout.is_empty() {
            self.list()
        } else if self.layout.active_group().is_some_and(|group| group.kind == Kind::SideChat) {
            div().flex_1().min_h_0().children(side_chat)
        } else {
            let Self { layout, view, on_act, .. } = self;
            // Only the drawer has a list with names.
            let name = &|_: &Id| SharedString::default();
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
            .children(self.layout.groups().iter().filter_map(|group| self.tab(group)));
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
    fn tab(&self, group: &Group) -> Option<Stateful<Div>> {
        let active = self.layout.active();
        let shown = group.members.iter().find(|member| Some(*member) == active);
        let member = shown.or(group.members.first())?.clone();
        let is_active = shown.is_some();
        let press = |act: fn(Id, &MouseDownEvent) -> Act| {
            let (on_act, member) = (self.on_act.clone(), member.clone());
            move |event: &MouseDownEvent, window: &mut gpui::Window, cx: &mut gpui::App| {
                cx.stop_propagation();
                on_act(&act(member.clone(), event), window, cx);
            }
        };
        let look = (self.tab)(group.kind, &member);
        let tab = tab(("surface", &member), look, is_active, Act::Close(member.clone()), self.on_act)
            .gap(px(2.))
            .max_w(px(WIDEST_TAB))
            .hover(|style| style.bg(theme().accent))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_mouse_down(MouseButton::Middle, press(|member, _| Act::Close(member)))
            .on_mouse_down(MouseButton::Right, press(|member, event| Act::TabMenu(member, event.position)))
            .on_click(on_click(self.on_act, Act::Show(member.clone())));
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
        if !surface.is_ready(self.can_chat) {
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
        use Surface::{SideChat, Terminal};
        assert_eq!(Surface::of_key("t", false), Some(Terminal));
        assert_eq!(Surface::of_key("b", true), None);
        assert_eq!([Surface::of_key("s", true), Surface::of_key("s", false)], [Some(SideChat), None]);
        assert_eq!([Surface::next(None, true, false), Surface::next(None, false, false)], [Some(Terminal); 2]);
        assert_eq!(
            [Surface::next(None, true, true), Surface::next(None, false, true)],
            [Some(Terminal), Some(SideChat)]
        );
        assert_eq!(Surface::next(Some(SideChat), true, true), Some(Terminal));
    }

    #[test]
    fn every_key_is_used_once() {
        let mut keys = Surface::ALL.map(Surface::key);
        keys.sort_unstable();
        assert!(keys.windows(2).all(|pair| pair[0] != pair[1]));
    }
}
