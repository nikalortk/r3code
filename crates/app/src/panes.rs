//! Terminals next to each other, with the buttons that they have in common, and tabs.

use std::{rc::Rc, sync::Arc};

use gpui::{
    App, ClickEvent, Div, Entity, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::{
    model::Id,
    side_chat::Mark,
    terminal::panels::{Group, Layout, Page, Side, Split},
};

use crate::{
    assets::{Icon, Symbol, icon, symbol},
    right_panel::Surface,
    root::kept,
    terminal::TerminalView,
    theme::{fade, theme},
    ui,
};

/// Of the list that there is for more than one terminal.
const LIST: f32 = 144.;
const BUTTON_ROW: f32 = 22.;
const TAB: f32 = 24.;
const TAB_ICON: f32 = 12.;
const DOT: f32 = 6.;

/// What the user does with the drawer and the panel.
#[derive(Clone, Debug)]
pub enum Act {
    /// Opens one of them, or closes it.
    Toggle(Side),
    /// Opens the card with the thread's details, or closes it.
    Details,
    /// Gives the panel the place of the thread, or gives that back.
    Maximize,
    Split(Side, Split),
    Add(Side),
    Close(Page),
    Show(Page),
    /// Keeps the tab of a file when the next one opens.
    Keep(Arc<str>),
    /// Offers what the panel could show, at this place in the window.
    Offer(Point<Pixels>),
    /// Asks for the menu of a tab.
    TabMenu(Page, Point<Pixels>),
    /// The pointer is on one of the things that the panel could show, or on none.
    PointAt(Option<Surface>),
    Open(Surface),
    /// Shows a side chat that is already there.
    OpenSideChat(Id),
    File(FileAct),
}

/// What the bar above a file does.
#[derive(Clone, Debug)]
pub enum FileAct {
    /// Shows a folder among the others.
    Folder(Arc<str>),
    /// Breaks long lines, or no longer does.
    Wrap,
    /// Changes between the text and what it is meant to look like.
    Render,
    Copy,
    /// Opens the list of files next to it, or closes it.
    Explorer,
}

pub type OnAct = Rc<dyn Fn(&Act, &mut Window, &mut App)>;

pub fn on_click(on_act: &OnAct, act: Act) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
    let on_act = on_act.clone();
    move |_, window, cx| {
        cx.stop_propagation();
        on_act(&act, window, cx);
    }
}

/// What the drawer or the panel shows of its terminals.
pub struct Panes<'a> {
    pub side: Side,
    pub layout: &'a Layout,
    pub view: &'a dyn Fn(&Id) -> Option<Entity<TerminalView>>,
    pub name: &'a dyn Fn(&Id) -> SharedString,
    pub on_act: &'a OnAct,
}

impl Panes<'_> {
    pub fn show(&self) -> Div {
        // The panel has tabs instead of the list.
        let has_list = self.side == Side::Drawer && self.layout.terminals().nth(1).is_some();
        let panes = self.layout.active_group().map(|group| self.group(group));
        let area = div().relative().flex_1().min_w_0().h_full().children(panes);
        let area = area.when(!has_list, |area| area.child(self.toolbar()));
        div().flex().size_full().gap(px(if has_list { 6. } else { 0. })).bg(theme().background).child(area).when(
            has_list,
            |row| {
                let list = div()
                    .flex()
                    .flex_col()
                    .flex_none()
                    .w(px(LIST))
                    .h_full()
                    .border_l_1()
                    .border_color(fade(theme().border, 0.7))
                    .bg(fade(theme().frame, 0.2))
                    .child(self.button_row())
                    .child(self.list());
                row.child(list)
            },
        )
    }

    /// The terminals that show at the same time. All of them are equally large.
    fn group(&self, group: &Group) -> Div {
        let is_stacked = group.split == Split::Stacked;
        let panes = group.terminals.iter().enumerate().map(|(index, terminal)| {
            let is_active = self.layout.active_terminal() == Some(terminal);
            div()
                .flex_1()
                .min_w_0()
                .min_h_0()
                .overflow_hidden()
                .border_color(if is_active { theme().border } else { fade(theme().border, 0.7) })
                .when(index > 0, |pane| if is_stacked { pane.border_t_1() } else { pane.border_l_1() })
                .children((self.view)(terminal).map(|view| kept(&view)))
        });
        div().flex().size_full().when(is_stacked, |row| row.flex_col()).children(panes)
    }

    /// The buttons, as an id, a symbol, what they do, and whether they can do it.
    fn buttons(&self) -> Vec<(&'static str, Icon, Act, bool)> {
        let can_split = self.layout.can_split();
        let split = |split| Act::Split(self.side, split);
        let mut buttons = vec![
            ("split-right", Icon::SquareSplitHorizontal, split(Split::SideBySide), can_split),
            ("split-down", Icon::SquareSplitVertical, split(Split::Stacked), can_split),
            ("new-terminal", Icon::Plus, Act::Add(self.side), true),
        ];
        if let Some(active) = self.layout.active_terminal() {
            buttons.push(("close-terminal", Icon::Trash, Act::Close(Page::Terminal(active.clone())), true));
        }
        if self.side == Side::Drawer {
            buttons.push(("hide-terminals", Icon::X, Act::Toggle(Side::Drawer), true));
        }
        buttons
    }

    fn button(&self, (id, symbol, act, is_enabled): (&'static str, Icon, Act, bool), size: f32) -> Stateful<Div> {
        let color = fade(theme().foreground, 0.9);
        div()
            .id((id, self.side as usize))
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .map(|button| {
                if is_enabled {
                    button.hover(|style| style.bg(theme().accent)).on_click(on_click(self.on_act, act))
                } else {
                    button.opacity(0.64)
                }
            })
            .child(icon(symbol, size, color))
    }

    /// Lies over the upper right corner of a terminal.
    fn toolbar(&self) -> impl IntoElement {
        let line = || div().w(px(1.)).h(px(16.)).bg(fade(theme().border, 0.8));
        let buttons = self.buttons().into_iter().enumerate().flat_map(|(index, button)| {
            let line = (index > 0).then(|| line().into_any_element());
            line.into_iter().chain([self.button(button, 13.).p(px(4.)).into_any_element()])
        });
        div()
            .absolute()
            .top(px(8.))
            .right(px(8.))
            .flex()
            .items_center()
            .overflow_hidden()
            .rounded(px(theme().round(6.)))
            .border_1()
            .border_color(fade(theme().border, 0.8))
            .bg(theme().background)
            .shadow_xs()
            .occlude()
            .cursor_default()
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .children(buttons)
    }

    fn button_row(&self) -> Div {
        let buttons = self.buttons().into_iter().enumerate().map(|(index, button)| {
            let button = self.button(button, 13.).h_full().px(px(4.));
            button.when(index > 0, |button| button.border_l_1().border_color(fade(theme().border, 0.7)))
        });
        div()
            .flex()
            .flex_none()
            .justify_end()
            .h(px(BUTTON_ROW))
            .border_b_1()
            .border_color(fade(theme().border, 0.7))
            .children(buttons)
    }

    fn list(&self) -> impl IntoElement {
        let is_grouped = self.layout.groups().any(|group| group.terminals.len() > 1);
        let groups = self.layout.groups().map(|group| {
            let header = is_grouped.then(|| group_header(group));
            let tabs = group.terminals.iter().map(|terminal| self.tab(terminal));
            div().flex().flex_col().flex_none().children(header).children(tabs)
        });
        div()
            .id("terminal-list")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .gap(px(4.))
            .p(px(4.))
            .overflow_y_scroll()
            .children(groups)
    }

    fn tab(&self, terminal: &Id) -> Stateful<Div> {
        let is_active = self.layout.active_terminal() == Some(terminal);
        let page = Page::Terminal(terminal.clone());
        let label = Label::new(Icon::SquareTerminal, (self.name)(terminal));
        tab(format!("terminal-{terminal}").into(), label, is_active, Act::Close(page.clone()), self.on_act)
            .gap(px(4.))
            .hover(|style| style.bg(fade(theme().accent, if is_active { 1. } else { 0.7 })))
            .on_click(on_click(self.on_act, Act::Show(page)))
    }
}

fn group_header(group: &Group) -> Div {
    let (symbol, name) = match group.split {
        _ if group.terminals.len() == 1 => (Icon::Square, "Single"),
        Split::Stacked => (Icon::SquareSplitVertical, "Stacked"),
        Split::SideBySide => (Icon::SquareSplitHorizontal, "Side by side"),
    };
    div()
        .flex()
        .items_center()
        .gap(px(4.))
        .h(px(22.))
        .px(px(6.))
        .text_size(px(11.))
        .line_height(px(16.))
        .text_color(theme().muted)
        .child(icon(symbol, 12., theme().muted))
        .child(ui::cut_off(name).flex_1())
        .child(SharedString::from(group.terminals.len().to_string()))
}

/// What a tab says.
pub struct Label {
    pub symbol: Symbol,
    /// Of the symbol, unless it is that of the text.
    pub color: Option<Hsla>,
    /// The color of the dot at the symbol.
    pub dot: Option<Hsla>,
    pub name: SharedString,
}

impl Label {
    pub fn new(icon: Icon, name: SharedString) -> Self {
        Self { symbol: Symbol::Icon(icon), color: None, dot: None, name }
    }

    pub fn side_chat(name: SharedString, mark: Option<Mark>) -> Self {
        let dot = mark.map(|mark| match mark {
            Mark::Working => theme().muted,
            Mark::Asks => theme().dot_working,
        });
        Self { dot, ..Self::new(Icon::MessagesSquare, name) }
    }
}

/// A tab's name. Under the pointer, its icon becomes a button that closes it. `group` is a name
/// that no other tab has.
pub fn tab(group: SharedString, label: Label, is_active: bool, close: Act, on_act: &OnAct) -> Stateful<Div> {
    let color = if is_active { theme().foreground } else { theme().muted };
    let picture = symbol(label.symbol, TAB_ICON, label.color.unwrap_or(color));
    let button = div()
        .id("close")
        .relative()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(theme().round(4.)))
        .hover(|style| style.bg(theme().accent))
        .child(div().relative().group_hover(group.clone(), |style| style.invisible()).child(picture).children(
            label.dot.map(|dot| {
                let dot = div().size(px(DOT)).rounded(px(theme().circle(DOT))).bg(dot);
                dot.absolute().top(px(-2.)).right(px(-2.))
            }),
        ))
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .invisible()
                .group_hover(group.clone(), |style| style.visible())
                .child(icon(Icon::X, TAB_ICON, color)),
        )
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(on_click(on_act, close));
    div()
        .id(group.clone())
        .group(group)
        .flex()
        .flex_none()
        .items_center()
        .h(px(TAB))
        .pl(px(4.))
        .pr(px(8.))
        .rounded(px(theme().round(6.)))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(color)
        .when(is_active, |tab| tab.bg(theme().accent))
        .child(button)
        .child(ui::cut_off(label.name))
}
