//! The popup that says which projects and environments the sidebar lists.

use std::{cell::Cell, rc::Rc, sync::Arc};

use gpui::{
    AppContext, BoxShadow, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Render, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder, px,
};
use r3code_core::groups::{Filter, Group, Listed, Source};

use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    images::Images,
    root::TogglePin,
    sidebar::{self, Place},
    theme::{fade, theme},
    ui,
};

const WIDTH: f32 = 288.;
/// Between the popup and its button, and between the popup and the window's edge.
const GAP: f32 = 4.;
const MARGIN: f32 = 8.;
const SEARCH: f32 = 43.;
const ROW: f32 = 32.;
/// Between the rows and the list's edge.
const PADDING: f32 = 4.;
const HIGHEST_LIST: f32 = 320.;
/// The list never gets lower than this, whatever the window has room for.
const LOWEST_LIST: f32 = 2. * ROW + 2. * PADDING;
/// The note that stands in for a list without rows.
const NOTE: f32 = 36.;
const LINE: f32 = 28.;
const HIGHEST_PANEL: f32 = 224.;
const BAR: f32 = 6.;
const SHORTEST_THUMB: f32 = 24.;
/// Where rows fade out at the list's edge. Rows that the keys go to stay clear of it.
const FADE: f32 = 24.;
const PIN: &str = "pin";

pub enum FilterEvent {
    Set(Filter),
    /// The project is named by its group's key.
    Pin {
        project: Arc<str>,
        is_pinned: bool,
    },
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    /// It is there as in T3 Code, but R3 Code can't add projects yet.
    Add,
    All,
    Project(Arc<str>),
}

/// The list's scroll bar while the user drags it.
#[derive(Clone, Copy)]
struct Drag {
    /// Where the pointer took hold, and how far the list was scrolled then.
    from: f32,
    offset: f32,
}

pub struct FilterMenu {
    images: Entity<Images>,
    listed: Arc<Listed>,
    /// Where the sidebar with its button is.
    place: Place,
    /// The projects' keys, in the order from when the popup opened. A project that gets pinned
    /// doesn't run away from the pointer.
    order: Vec<Arc<str>>,
    search: Entity<Editor>,
    query: String,
    rows: Vec<Row>,
    /// The row that the pointer or the keys are on.
    active: Option<usize>,
    scroll: ScrollHandle,
    /// How high the list is, which depends on the window.
    height: Rc<Cell<f32>>,
    drag: Option<Drag>,
    /// Whether the environments show.
    is_expanded: bool,
}

impl EventEmitter<FilterEvent> for FilterMenu {}
impl EventEmitter<DismissEvent> for FilterMenu {}

impl FilterMenu {
    pub fn new(
        images: Entity<Images>,
        listed: Arc<Listed>,
        place: Place,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| Editor::line(window, cx));
        search.update(cx, |search, cx| search.focus(window, cx));
        cx.observe(&search, |this, _, cx| this.search(cx)).detach();
        let order = kept_order(&[], &listed.groups);
        let rows = rows(&order, &listed.groups, "");
        let chosen = listed.chosen();
        let first = chosen.first().map_or(Row::All, |group| Row::Project(group.key.clone()));
        let first = rows.iter().position(|row| *row == first);
        let scroll = ScrollHandle::new();
        if let Some(first) = first.filter(|_| !chosen.is_empty()) {
            // It begins in the middle, as far as the list can be scrolled.
            let middle = PADDING + (first as f32 + 0.5) * ROW;
            scroll.set_offset(point(px(0.), px((HIGHEST_LIST / 2. - middle).min(0.))));
        }
        Self {
            images,
            place,
            order,
            search,
            query: String::new(),
            rows,
            // Among several, none is more important than the others.
            active: first.filter(|_| chosen.len() < 2),
            scroll,
            height: Rc::new(Cell::new(HIGHEST_LIST)),
            drag: None,
            is_expanded: listed.is_excluding(),
            listed,
        }
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        cx.notify();
    }

    /// Finds the rows for what is there now. The highlight stays on its row.
    pub fn set_listed(&mut self, listed: Arc<Listed>, cx: &mut Context<Self>) {
        let active = self.active.and_then(|active| self.rows.get(active)).cloned();
        self.order = kept_order(&self.order, &listed.groups);
        self.rows = rows(&self.order, &listed.groups, &self.query);
        self.active = active.and_then(|active| self.rows.iter().position(|row| *row == active));
        self.listed = listed;
        cx.notify();
    }

    /// Finds what the user is looking for, if that changed.
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).draft().text().trim().to_lowercase();
        if self.query != query {
            self.rows = rows(&self.order, &self.listed.groups, &query);
            self.active = (!self.rows.is_empty() && !query.is_empty()).then_some(0);
            self.query = query;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    /// Shows only this row's threads. With `adds`, it changes whether they show next to others,
    /// and the popup stays.
    fn choose(&self, index: usize, adds: bool, cx: &mut Context<Self>) {
        let mut filter = self.listed.filter.clone();
        match self.rows.get(index) {
            Some(Row::All) => filter.projects.clear(),
            Some(Row::Project(key)) if adds => {
                filter.toggle(key);
                cx.emit(FilterEvent::Set(filter));
                return;
            }
            Some(Row::Project(key)) => filter.projects = vec![key.clone()],
            Some(Row::Add) | None => return,
        }
        cx.emit(FilterEvent::Set(filter));
        cx.emit(DismissEvent);
    }

    fn toggle_pin(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(Row::Project(key)) = self.rows.get(index)
            && let Some(group) = self.listed.group(key).filter(|group| self.listed.can_pin(group))
        {
            cx.emit(FilterEvent::Pin { project: key.clone(), is_pinned: !group.is_pinned });
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let has_others = modifiers.control || modifiers.alt || modifiers.platform;
        match (&*event.keystroke.key, self.active) {
            ("enter", active) if !has_others => {
                // Only projects can be added to others.
                let fits = |active: &usize| !modifiers.shift || matches!(self.rows[*active], Row::Project(_));
                if let Some(active) = active.filter(fits) {
                    self.choose(active, modifiers.shift, cx);
                }
            }
            _ if modifiers.modified() => return,
            ("escape", _) => cx.emit(DismissEvent),
            ("up", active) => self.go_to(step(active, self.rows.len(), true)),
            ("down", active) => self.go_to(step(active, self.rows.len(), false)),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Highlights a row, and scrolls to it if it is not in view.
    fn go_to(&mut self, row: Option<usize>) {
        self.active = row;
        if let Some(row) = row {
            let bar = Bar::new(self.rows.len(), self.height.get(), -f32::from(self.scroll.offset().y));
            self.scroll.set_offset(point(px(0.), px(-bar.showing(row))));
        }
    }

    fn search_field(&self, cx: &Context<Self>) -> Div {
        let is_blank = self.search.read(cx).draft().text().is_empty();
        let hint = div().absolute().left(px(editor::EDGE)).top(px(1.5)).text_color(fade(theme().muted, 0.72));
        div().flex_none().h(px(SEARCH)).px(px(12.)).pt(px(9.)).child(
            div()
                .flex()
                .items_center()
                .h(px(33.))
                .pb(px(6.))
                .border_b_1()
                // The field has the focus for as long as the popup is there.
                .border_color(theme().primary)
                .child(icon(Icon::Search, 16., fade(theme().muted, 0.55)))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_w_0()
                        .h(px(26.))
                        .ml(px(4.))
                        .pt(px(1.5 - editor::EDGE))
                        .line_height(px(22.75))
                        .when(is_blank, |field| field.child(hint.child("Search projects...")))
                        .child(self.search.clone()),
                ),
        )
    }

    fn row(&self, index: usize, chosen: &[&Group], window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_active = self.active == Some(index);
        let group = if let Row::Project(key) = &self.rows[index] { self.listed.group(key) } else { None };
        let (picture, label, is_chosen) = match group {
            Some(group) => {
                let picture = ui::group_icon(&group.project, group, 16., false, &self.images, window, cx);
                let is_chosen = chosen.iter().any(|chosen| chosen.key == group.key);
                (picture.into_any_element(), ui::shared(&group.label), is_chosen)
            }
            None if self.rows[index] == Row::Add => {
                (icon(Icon::FolderPlus, 16., theme().muted).into_any_element(), "Add project".into(), false)
            }
            None => {
                let picture = icon(Icon::Folder, 16., theme().muted).into_any_element();
                (picture, "All projects".into(), chosen.is_empty())
            }
        };
        let row = div()
            .id(("filter", index))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(ROW))
            .px(px(8.))
            .rounded(px(theme().round(6.)))
            .cursor_pointer()
            .when(is_active, |row| row.bg(fade(theme().foreground, 0.09)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.active != Some(index) && this.drag.is_none() {
                    this.active = Some(index);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.choose(index, event.modifiers().shift, cx);
            }))
            .child(div().relative().flex_none().child(picture).when(is_chosen, |picture| picture.child(chosen_badge())))
            .child(ui::cut_off(label));
        let Some(group) = group else { return row };
        let (can_pin, is_pinned) = (self.listed.can_pin(group), group.is_pinned);
        let actions = div()
            .flex()
            .flex_none()
            // The row is not chosen with these.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // R3 Code has no page for a project's settings yet.
            .when(is_active, |actions| {
                actions.child(ui::icon_button(("settings", index), Icon::Settings, 24., 14., theme().muted))
            })
            .when(can_pin && (is_active || is_pinned), |actions| {
                actions.child(
                    pin_button(index, is_pinned)
                        .on_click(cx.listener(move |this, _, _, cx| this.toggle_pin(index, cx))),
                )
            });
        row.children(self.machine(group).map(|machine| icon(machine, 14., theme().muted)))
            .child(div().flex_1())
            .child(actions)
    }

    /// Another computer that has the project, if there are projects on several.
    fn machine(&self, group: &Group) -> Option<Icon> {
        let mut projects = self.listed.groups.iter().flat_map(|group| &group.members);
        let first = &projects.next()?.environment;
        if projects.all(|project| project.environment == *first) {
            return None;
        }
        let here = self.listed.sources.first().map(Source::id);
        let others = group.members.iter().filter(|member| Some(&member.environment) != here);
        let sources = others.filter_map(|member| self.listed.source(&member.environment));
        let environment = &sources.min_by_key(|source| &source.environment.label)?.environment;
        Some(ui::machine_icon(environment.platform.machine.as_deref()))
    }

    fn list(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let height = self.height.get();
        if self.rows.is_empty() {
            let note = div().flex().flex_none().items_center().justify_center().h(px(height));
            return note.text_color(theme().muted).child("No matching projects.");
        }
        let bar = Bar::new(self.rows.len(), height, -f32::from(self.scroll.offset().y));
        let chosen = self.listed.chosen();
        let rows: Vec<_> = (0..self.rows.len()).map(|index| self.row(index, &chosen, window, cx)).collect();
        let list = div()
            .id("filter-projects")
            .size_full()
            .flex()
            .flex_col()
            .p(px(PADDING))
            .when(bar.furthest > 0., |list| list.pr(px(BAR + 2.)))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_hover(cx.listener(|this, is_over: &bool, _, cx| {
                if !is_over && this.active.take().is_some() {
                    cx.notify();
                }
            }))
            .children(rows);
        let popover = theme().popover;
        let edge = move |angle: f32| {
            let gradient =
                linear_gradient(angle, linear_color_stop(popover, 0.), linear_color_stop(fade(popover, 0.), 1.));
            div().absolute().left_0().right(px(BAR + 2.)).h(px(FADE)).bg(gradient)
        };
        div()
            .relative()
            .flex_none()
            .h(px(height))
            .child(list)
            .when(bar.offset > 1., |list| list.child(edge(180.).top_0()))
            .when(bar.furthest - bar.offset > 1., |list| list.child(edge(0.).bottom_0()))
            .when(bar.furthest > 0., |list| {
                let (top, length) = bar.thumb();
                let press = cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.drag = Some(Drag { from: event.position.y.into(), offset: bar.offset });
                    cx.stop_propagation();
                });
                let thumb = div().size_full().rounded(px(theme().circle(BAR))).bg(theme().scroll_thumb);
                list.child(
                    div()
                        .id("filter-thumb")
                        .absolute()
                        .top(px(top))
                        .right(px(1.))
                        .w(px(BAR))
                        .h(px(length))
                        .on_mouse_down(MouseButton::Left, press)
                        .child(thumb),
                )
            })
    }

    fn drag_to(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let bar = Bar::new(self.rows.len(), self.height.get(), drag.offset);
        let offset = bar.dragged(f32::from(event.position.y) - drag.from);
        self.scroll.set_offset(point(px(0.), px(-offset)));
        cx.notify();
    }

    /// With only one environment, there is nothing to choose.
    fn has_environments(&self) -> bool {
        self.listed.sources.len() > 1 || self.listed.is_excluding()
    }

    fn panel_height(&self) -> f32 {
        if self.is_expanded { ((self.listed.sources.len() + 1) as f32 * LINE).min(HIGHEST_PANEL) } else { 0. }
    }

    fn environments(&self, cx: &mut Context<Self>) -> Div {
        let Listed { sources, filter, .. } = &*self.listed;
        let shown = sources.iter().filter(|source| !filter.excludes(source.id())).count();
        let chevron = if self.is_expanded { Icon::ChevronUp } else { Icon::ChevronDown };
        let line = |id: SharedString| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(8.))
                .h(px(LINE))
                .px(px(8.))
                .rounded(px(theme().round(6.)))
                .cursor_pointer()
                .hover(|style| style.bg(theme().accent))
        };
        let title = line("environments".into())
            .child(icon(Icon::Server, 16., theme().muted))
            .child(ui::cut_off(label(sources, filter)).flex_1())
            .child(icon(chevron, 14., theme().muted))
            .on_click(cx.listener(|this, _, _, cx| {
                this.is_expanded = !this.is_expanded;
                cx.notify();
            }));
        let state = if shown == sources.len() {
            Check::Yes
        } else if shown > 0 {
            Check::Some
        } else {
            Check::No
        };
        let all = line("all-environments".into()).child(checkbox(state)).child("All environments").on_click(
            cx.listener(|this, _, _, cx| {
                let mut filter = this.listed.filter.clone();
                filter.toggle_all_environments(&this.listed);
                cx.emit(FilterEvent::Set(filter));
            }),
        );
        let lines = sources.iter().enumerate().map(|(index, source)| {
            let (id, environment) = (source.id().clone(), &source.environment);
            line(format!("environment-{id}").into())
                .child(checkbox(if filter.excludes(&id) { Check::No } else { Check::Yes }))
                .child(icon(ui::machine_icon(environment.platform.machine.as_deref()), 14., theme().muted))
                .child(ui::cut_off(ui::shared(&environment.label)).flex_1())
                .when(index == 0, |line| {
                    let note = div().flex_none().text_size(px(12.)).text_color(theme().muted);
                    line.child(note.child("This machine"))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut filter = this.listed.filter.clone();
                    filter.toggle_environment(&id, &this.listed);
                    cx.emit(FilterEvent::Set(filter));
                }))
        });
        div().flex_none().p(px(PADDING)).border_t_1().border_color(fade(theme().border, 0.7)).child(title).when(
            self.is_expanded,
            |footer| {
                let panel = div().id("environment-list").flex().flex_col().h(px(self.panel_height()));
                footer.child(panel.overflow_y_scroll().child(all).children(lines))
            },
        )
    }
}

impl Render for FilterMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let (left, button_bottom) = sidebar::filter_place(self.place);
        let width = WIDTH.min(f32::from(viewport.width) - 2. * MARGIN);
        let left = left.min(f32::from(viewport.width) - width - MARGIN);
        let top = button_bottom + GAP;
        let has_environments = self.has_environments();
        let footer = if has_environments { 1. + 2. * PADDING + LINE + self.panel_height() } else { 0. };
        let room = f32::from(viewport.height) - top - MARGIN - SEARCH - footer - 2.;
        let content = if self.rows.is_empty() { NOTE } else { Bar::content(self.rows.len()) };
        self.height.set(content.min(HIGHEST_LIST).min(room.max(LOWEST_LIST)));
        let popup = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(width))
            .flex()
            .flex_col()
            .overflow_hidden()
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(theme().popover_edge)
            .bg(theme().popover)
            .shadow(vec![BoxShadow {
                color: theme().dialog_shadow,
                offset: point(px(0.), px(8.)),
                blur_radius: px(24.),
                spread_radius: px(0.),
                inset: false,
            }])
            .text_size(px(14.))
            .line_height(px(20.))
            // A press inside must not reach what is behind the popup.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .child(self.search_field(cx))
            .child(self.list(window, cx))
            .when(has_environments, |popup| popup.child(self.environments(cx)));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            // Here it is about the highlighted project, not about the open thread.
            .on_action(cx.listener(|this, _: &TogglePin, _, cx| {
                if let Some(active) = this.active {
                    this.toggle_pin(active, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .on_mouse_move(cx.listener(|this, event, _, cx| this.drag_to(event, cx)))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
            .child(popup)
    }
}

/// A scroll bar next to rows.
#[derive(Clone, Copy, Debug)]
struct Bar {
    height: f32,
    offset: f32,
    /// How far the rows can be scrolled.
    furthest: f32,
}

impl Bar {
    fn new(rows: usize, height: f32, offset: f32) -> Self {
        let furthest = (Self::content(rows) - height).max(0.);
        Self { height, offset: offset.clamp(0., furthest), furthest }
    }

    /// How high all rows are together.
    fn content(rows: usize) -> f32 {
        rows as f32 * ROW + 2. * PADDING
    }

    fn length(&self) -> f32 {
        (self.height * self.height / (self.height + self.furthest)).max(SHORTEST_THUMB)
    }

    /// Where the thumb begins, and how long it is.
    fn thumb(&self) -> (f32, f32) {
        let length = self.length();
        (if self.furthest > 0. { self.offset / self.furthest * (self.height - length) } else { 0. }, length)
    }

    /// How far the rows are scrolled after the thumb was moved this much.
    fn dragged(&self, distance: f32) -> f32 {
        let room = (self.height - self.length()).max(1.);
        (self.offset + distance / room * self.furthest).clamp(0., self.furthest)
    }

    /// How far to scroll to have this row in view, with as little movement as possible.
    fn showing(&self, row: usize) -> f32 {
        let top = PADDING + row as f32 * ROW;
        let (least, most) = (top + ROW + FADE - self.height, top - FADE);
        self.offset.max(least).min(most.max(0.)).clamp(0., self.furthest)
    }
}

/// The next row for an arrow key. Between the last one and the first one, there is none.
fn step(active: Option<usize>, count: usize, is_up: bool) -> Option<usize> {
    let next = match (active, is_up) {
        (None, true) => count.checked_sub(1),
        (None, false) => Some(0),
        (Some(active), true) => active.checked_sub(1),
        (Some(active), false) => Some(active + 1),
    };
    next.filter(|next| *next < count)
}

/// Projects keep their places. Those that are new come at the end.
fn kept_order(order: &[Arc<str>], groups: &[Group]) -> Vec<Arc<str>> {
    let open = || groups.iter().filter(|group| !group.is_archived).map(|group| &group.key);
    let kept = order.iter().filter(|key| open().any(|other| other == *key));
    kept.chain(open().filter(|key| !order.contains(key))).cloned().collect()
}

/// What a search leaves of the list.
fn rows(order: &[Arc<str>], groups: &[Group], query: &str) -> Vec<Row> {
    let fits = |key: &&Arc<str>| {
        let group = groups.iter().find(|group| group.key == **key);
        query.is_empty() || group.is_some_and(|group| group.label.to_lowercase().contains(query))
    };
    let others = if query.is_empty() { vec![Row::Add, Row::All] } else { Vec::new() };
    others.into_iter().chain(order.iter().filter(fits).cloned().map(Row::Project)).collect()
}

/// Sums up which environments show.
fn label(sources: &[Source], filter: &Filter) -> SharedString {
    let shown: Vec<_> = sources.iter().filter(|source| !filter.excludes(source.id())).collect();
    match &*shown {
        shown if shown.len() == sources.len() => "All environments".into(),
        [] => "No environments".into(),
        [only] => ui::shared(&only.environment.label),
        shown => format!("{} environments", shown.len()).into(),
    }
}

/// Marks the icon of a project that shows.
fn chosen_badge() -> Div {
    div()
        .absolute()
        .right(px(-6.))
        .bottom(px(-6.))
        .flex()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(theme().circle(16.)))
        .bg(theme().popover)
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(12.))
                .rounded(px(theme().circle(12.)))
                .bg(theme().primary)
                .child(icon(Icon::Check, 8., theme().send_icon)),
        )
}

fn pin_button(index: usize, is_pinned: bool) -> Stateful<Div> {
    let button = ui::icon_button((PIN, index), Icon::Pin, 24., 14., theme().muted);
    if !is_pinned {
        return button;
    }
    // The pin that is there turns into one that takes it away.
    let place = || div().absolute().inset_0().flex().items_center().justify_center();
    div()
        .id((PIN, index))
        .group(PIN)
        .relative()
        .flex_none()
        .size(px(24.))
        .rounded(px(theme().round(8.)))
        .hover(|style| style.bg(theme().accent))
        .child(place().child(icon(Icon::Pin, 14., theme().muted)).group_hover(PIN, |style| style.invisible()))
        .child(
            place()
                .child(icon(Icon::PinOff, 14., theme().foreground))
                .invisible()
                .group_hover(PIN, |style| style.visible()),
        )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Yes,
    Some,
    No,
}

fn checkbox(check: Check) -> Div {
    let mark = (check == Check::Yes).then(|| icon(Icon::Check, 12., theme().send_icon));
    let is_checked = check == Check::Yes;
    let edge = if is_checked { theme().primary } else { fade(theme().foreground, 0.55) };
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(px(16.))
        .rounded(px(theme().round(4.)))
        .border_1()
        .border_color(edge)
        .bg(if is_checked { theme().primary } else { theme().background })
        .children(mark)
        .when(check == Check::Some, |field| field.child(div().w(px(8.)).h(px(1.5)).bg(theme().foreground)))
}

#[cfg(test)]
mod tests {
    use r3code_core::{model::Project, shell::Shell};

    use super::*;

    /// Projects that come in this order, the first one being archived on request.
    fn groups(names: &[&str], archived: Option<&str>) -> Vec<Group> {
        let projects = names.iter().enumerate().map(|(index, name)| {
            let archived_at = if archived == Some(*name) { r#","archivedAt":"2026-01-01T00:00:00.000Z""# } else { "" };
            let updated_at = format!("2026-01-{:02}T00:00:00.000Z", 28 - index);
            let raw = format!(
                r#"{{"id":"{name}","title":"{name}","workspaceRoot":"{name}","updatedAt":"{updated_at}"{archived_at}}}"#
            );
            Arc::new(serde_json::from_str::<Project>(&raw).unwrap())
        });
        let shell = Shell { projects: projects.collect(), threads: Vec::new() };
        Listed::new(shell.into(), Vec::new(), Filter::default()).groups
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        let name = |row| match row {
            &Row::Add => "Add",
            &Row::All => "All",
            Row::Project(key) => key.trim_start_matches(':'),
        };
        rows.iter().map(name).collect()
    }

    #[test]
    fn rows_stay_while_the_popup_is_open() {
        let before = groups(&["Aurora", "Lantern", "Notes"], None);
        let order = kept_order(&[], &before);
        assert_eq!(names(&rows(&order, &before, "")), ["Add", "All", "Aurora", "Lantern", "Notes"]);
        // One moved to the top, one is new and one was archived.
        let after = groups(&["Notes", "Quill", "Aurora", "Lantern"], Some("Lantern"));
        let order = kept_order(&order, &after);
        assert_eq!(names(&rows(&order, &after, "")), ["Add", "All", "Aurora", "Notes", "Quill"]);
        assert_eq!(names(&rows(&order, &after, "no")), ["Notes"]);
        assert!(rows(&order, &after, "unknown").is_empty());
    }

    #[test]
    fn the_arrow_keys_go_around() {
        let goes = |is_up| {
            let steps = std::iter::successors(Some(None), |active| Some(step(*active, 3, is_up)));
            steps.take(6).collect::<Vec<_>>()
        };
        assert_eq!(goes(false), [None, Some(0), Some(1), Some(2), None, Some(0)]);
        assert_eq!(goes(true), [None, Some(2), Some(1), Some(0), None, Some(2)]);
        assert_eq!([step(None, 0, true), step(None, 0, false)], [None; 2]);
    }

    #[test]
    fn the_scroll_bar_goes_from_one_end_to_the_other() {
        assert_eq!(Bar::new(3, 104., 0.).furthest, 0.);
        let bar = Bar::new(20, 320., 0.);
        let (top, length) = bar.thumb();
        assert_eq!((top, bar.furthest), (0., 328.));
        assert_eq!(bar.dragged(320. - length), 328.);
        assert_eq!(bar.dragged(-10.), 0.);
        let end = Bar::new(20, 320., 1000.);
        assert_eq!(end.thumb().0, 320. - length);
    }

    #[test]
    fn rows_come_into_view() {
        let bar = Bar::new(20, 320., 100.);
        assert_eq!(bar.showing(5), 100., "it already is");
        assert_eq!(bar.showing(2), 44.);
        assert_eq!(bar.showing(12), 100. + FADE);
        assert_eq!([bar.showing(0), bar.showing(19)], [0., bar.furthest]);
    }

    #[test]
    fn the_footer_names_what_shows() {
        let source = |id: &str| {
            let raw = format!(r#"{{"environmentId":"{id}","label":"{id}"}}"#);
            Source { environment: Arc::new(serde_json::from_str(&raw).unwrap()), models: Arc::default() }
        };
        let sources = ["Desk", "Laptop", "Shed"].map(source);
        let label = |excluded: &[&str]| {
            let excluded_environments = excluded.iter().map(|id| Arc::from(*id)).collect();
            label(&sources, &Filter { excluded_environments, ..Filter::default() })
        };
        assert_eq!(&*label(&[]), "All environments");
        assert_eq!(&*label(&["Desk"]), "2 environments");
        assert_eq!(&*label(&["Desk", "Shed"]), "Laptop");
        assert_eq!(&*label(&["Desk", "Shed", "Laptop"]), "No environments");
    }
}
