//! The popup that says which projects and environments the sidebar lists.

use std::sync::Arc;

use gpui::{
    AppContext, BoxShadow, ClickEvent, Context, DismissEvent, Div, Entity, EventEmitter, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement, Render, ScrollHandle,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, point,
    prelude::FluentBuilder, px,
};
use r3code_core::{
    groups::{Filter, Group, Known, Listed},
    model::Host,
};

use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    images::Images,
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
const LINE: f32 = 28.;
const HIGHEST_PANEL: f32 = 224.;
const BAR: f32 = 6.;
const SHORTEST_THUMB: f32 = 24.;
const FADE: f32 = 16.;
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
    active: usize,
    scroll: ScrollHandle,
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
        let is_expanded = listed.known.iter().any(|known| listed.filter.excludes(known));
        let chosen = listed.chosen().first().map(|group| Row::Project(group.key.clone()));
        let mut menu = Self {
            images,
            order: Vec::new(),
            listed,
            place,
            search,
            query: String::new(),
            rows: Vec::new(),
            active: 0,
            scroll: ScrollHandle::new(),
            drag: None,
            is_expanded,
        };
        menu.follow();
        menu.active = menu.rows.iter().position(|row| Some(row) == chosen.as_ref()).unwrap_or(0);
        menu.scroll.scroll_to_item(menu.active);
        menu
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        self.place = place;
        cx.notify();
    }

    pub fn set_listed(&mut self, listed: Arc<Listed>, cx: &mut Context<Self>) {
        self.listed = listed;
        self.follow();
        cx.notify();
    }

    /// Finds the rows for what is listed now. The highlight stays on its row.
    fn follow(&mut self) {
        let active = self.rows.get(self.active).cloned();
        self.order = kept_order(&self.order, &self.listed.groups);
        self.rows = rows(&self.order, &self.listed.groups, &self.query);
        let place = self.rows.iter().position(|row| Some(row) == active.as_ref());
        self.active = place.unwrap_or(self.active.min(self.rows.len().saturating_sub(1)));
    }

    /// Finds what the user is looking for, if that changed.
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).draft().text().trim().to_lowercase();
        if self.query != query {
            self.rows = rows(&self.order, &self.listed.groups, &query);
            self.query = query;
            self.active = 0;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    fn group(&self, key: &Arc<str>) -> Option<&Group> {
        self.listed.groups.iter().find(|group| group.key == *key)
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
            None => return,
        }
        cx.emit(FilterEvent::Set(filter));
        cx.emit(DismissEvent);
    }

    fn can_pin(&self, group: &Group) -> bool {
        let can_pin = |host: Host| self.listed.known(host).is_some_and(|known| known.can_pin);
        group.members.iter().any(|member| can_pin(member.host))
    }

    fn toggle_pin(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(Row::Project(key)) = self.rows.get(index)
            && let Some(group) = self.group(key).filter(|group| self.can_pin(group))
        {
            cx.emit(FilterEvent::Pin { project: key.clone(), is_pinned: !group.is_pinned });
        }
    }

    /// Lets the threads of these environments show, and those of all others not.
    fn exclude(&self, excluded: Vec<Arc<str>>, cx: &mut Context<Self>) {
        let mut filter = self.listed.filter.clone();
        filter.exclude(excluded, &self.listed.groups, &self.listed.known);
        cx.emit(FilterEvent::Set(filter));
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let count = self.rows.len().max(1);
        let has_others = modifiers.control || modifiers.alt || modifiers.platform;
        match &*event.keystroke.key {
            "p" if modifiers.secondary(cx) && modifiers.shift && !modifiers.alt => self.toggle_pin(self.active, cx),
            "enter" if !has_others => self.choose(self.active, modifiers.shift, cx),
            _ if modifiers.modified() => return,
            "escape" => cx.emit(DismissEvent),
            "up" => self.active = (self.active + count - 1) % count,
            "down" => self.active = (self.active + 1) % count,
            _ => return,
        }
        self.scroll.scroll_to_item(self.active);
        cx.stop_propagation();
        cx.notify();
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

    fn row(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let is_active = index == self.active;
        let chosen = self.listed.chosen();
        let (picture, label, is_chosen, group) = match &self.rows[index] {
            Row::All => {
                let picture = icon(Icon::Folder, 16., theme().muted).into_any_element();
                (picture, "All projects".into(), chosen.is_empty(), None)
            }
            Row::Project(key) => {
                let group = self.group(key)?;
                let picture = ui::project_icon(&group.project, 16., false, &self.images, window, cx);
                let is_chosen = chosen.iter().any(|chosen| chosen.key == *key);
                (picture.into_any_element(), ui::shared(&group.label), is_chosen, Some(group))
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
                if this.active != index && this.drag.is_none() {
                    this.active = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                this.choose(index, event.modifiers().shift, cx);
            }))
            .child(div().relative().flex_none().child(picture).when(is_chosen, |picture| picture.child(chosen_badge())))
            .child(ui::cut_off(label));
        let Some(group) = group else { return Some(row) };
        let (can_pin, is_pinned) = (self.can_pin(group), group.is_pinned);
        Some(
            row.children(self.machine(group).map(|machine| icon(machine, 14., theme().muted)))
                .child(div().flex_1())
                .when(is_active, |row| {
                    let settings = ui::icon_button(("settings", index), Icon::Settings, 24., 14., theme().muted);
                    row.child(settings.on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()))
                })
                .when(can_pin && (is_active || is_pinned), |row| {
                    row.child(
                        pin_button(index, is_pinned)
                            .when(is_active, |pin| pin.ml(px(-8.)))
                            // The row is not chosen with this.
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_pin(index, cx))),
                    )
                }),
        )
    }

    /// Another computer that has the project, if there are projects on several.
    fn machine(&self, group: &Group) -> Option<Icon> {
        let mut members = self.listed.groups.iter().flat_map(|group| &group.members);
        let first = members.next()?.host;
        if members.all(|member| member.host == first) {
            return None;
        }
        let others = group.members.iter().filter(|member| member.host != Host::LOCAL);
        let known = others.filter_map(|member| self.listed.known(member.host)).min_by_key(|known| &known.label)?;
        Some(ui::machine_icon(known.machine.as_deref()))
    }

    fn list(&self, height: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        if self.rows.is_empty() {
            let note = div().flex().flex_none().items_center().justify_center().h(px(height));
            return note.text_color(theme().muted).child("No matching projects.");
        }
        let bar = Bar::new(self.rows.len(), height, -f32::from(self.scroll.offset().y));
        let rows: Vec<_> = (0..self.rows.len()).filter_map(|index| self.row(index, window, cx)).collect();
        let list = div()
            .id("filter-projects")
            .size_full()
            .flex()
            .flex_col()
            .p(px(PADDING))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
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

    fn drag_to(&mut self, event: &MouseMoveEvent, height: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let bar = Bar::new(self.rows.len(), height, drag.offset);
        let offset = bar.dragged(f32::from(event.position.y) - drag.from);
        self.scroll.set_offset(point(px(0.), px(-offset)));
        cx.notify();
    }

    /// Everything that can be left out. With only one environment, there is nothing to choose.
    fn has_environments(&self) -> bool {
        self.listed.known.len() > 1 || self.listed.known.iter().any(|known| self.listed.filter.excludes(known))
    }

    fn panel_height(&self) -> f32 {
        if self.is_expanded { ((self.listed.known.len() + 1) as f32 * LINE).min(HIGHEST_PANEL) } else { 0. }
    }

    fn environments(&self, cx: &mut Context<Self>) -> Div {
        let Listed { known, filter, .. } = &*self.listed;
        let shown = known.iter().filter(|known| !filter.excludes(known)).count();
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
            .child(ui::cut_off(label(known, filter)).flex_1())
            .child(icon(chevron, 14., theme().muted))
            .on_click(cx.listener(|this, _, _, cx| {
                this.is_expanded = !this.is_expanded;
                cx.notify();
            }));
        let state = if shown == known.len() {
            Check::Yes
        } else if shown > 0 {
            Check::Some
        } else {
            Check::No
        };
        let all = line("all-environments".into()).child(checkbox(state)).child("All environments").on_click(
            cx.listener(move |this, _, _, cx| {
                let ids = this.listed.known.iter().map(|known| known.id.clone());
                this.exclude(if state == Check::Yes { ids.collect() } else { Vec::new() }, cx);
            }),
        );
        let lines = known.iter().map(|known| {
            let (id, is_excluded) = (known.id.clone(), filter.excludes(known));
            line(format!("environment-{id}").into())
                .child(checkbox(if is_excluded { Check::No } else { Check::Yes }))
                .child(icon(ui::machine_icon(known.machine.as_deref()), 14., theme().muted))
                .child(ui::cut_off(ui::shared(&known.label)).flex_1())
                .when(known.host == Host::LOCAL, |line| {
                    let note = div().flex_none().text_size(px(12.)).text_color(theme().muted);
                    line.child(note.child("This machine"))
                })
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut excluded = this.listed.filter.excluded_environments.clone();
                    excluded.retain(|other| *other != id);
                    if !is_excluded {
                        excluded.push(id.clone());
                    }
                    this.exclude(excluded, cx);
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
        let left = left.min(f32::from(viewport.width) - WIDTH - MARGIN);
        let top = button_bottom + GAP;
        let has_environments = self.has_environments();
        let footer = if has_environments { 1. + 2. * PADDING + LINE + self.panel_height() } else { 0. };
        let room = f32::from(viewport.height) - top - MARGIN - SEARCH - footer - 2.;
        // The note about an empty list is as high as two rows.
        let content = self.rows.len().max(2) as f32 * ROW + 2. * PADDING;
        let content = if self.rows.len() == 1 { content - ROW } else { content };
        let height = content.min(HIGHEST_LIST).min(room.max(LOWEST_LIST));
        let popup = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(WIDTH))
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
            .child(self.list(height, window, cx))
            .when(has_environments, |popup| popup.child(self.environments(cx)));
        div()
            .absolute()
            .inset_0()
            .occlude()
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .on_mouse_down(MouseButton::Right, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .on_mouse_move(cx.listener(move |this, event, _, cx| this.drag_to(event, height, cx)))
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
        let furthest = (rows as f32 * ROW + 2. * PADDING - height).max(0.);
        Self { height, offset: offset.clamp(0., furthest), furthest }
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
    let all = query.is_empty().then_some(Row::All);
    all.into_iter().chain(order.iter().filter(fits).cloned().map(Row::Project)).collect()
}

/// Sums up which environments show.
fn label(known: &[Known], filter: &Filter) -> SharedString {
    let shown: Vec<_> = known.iter().filter(|known| !filter.excludes(known)).collect();
    match &*shown {
        shown if shown.len() == known.len() => "All environments".into(),
        [] => "No environments".into(),
        [only] => ui::shared(&only.label),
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
    let color = if is_pinned { theme().foreground } else { theme().muted };
    let button = div()
        .id((PIN, index))
        .group(PIN)
        .relative()
        .flex_none()
        .size(px(24.))
        .rounded(px(theme().round(8.)))
        .cursor_pointer()
        .hover(|style| style.bg(theme().accent));
    let place = || div().absolute().inset_0().flex().items_center().justify_center();
    let pin = place().child(icon(Icon::Pin, 14., color));
    if !is_pinned {
        return button.child(pin);
    }
    let pin_off = place().child(icon(Icon::PinOff, 14., color));
    button
        .child(pin.group_hover(PIN, |style| style.invisible()))
        .child(pin_off.invisible().group_hover(PIN, |style| style.visible()))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    Yes,
    Some,
    No,
}

fn checkbox(check: Check) -> Div {
    let mark = match check {
        Check::Yes => Some(icon(Icon::Check, 12., theme().send_icon)),
        Check::Some | Check::No => None,
    };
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
    use r3code_core::model::Project;

    use super::*;

    fn group(name: &str, is_archived: bool) -> Group {
        let raw = format!(r#"{{"id":"{name}","title":"{name}","workspaceRoot":"/{name}"}}"#);
        let project: Arc<Project> = Arc::new(serde_json::from_str(&raw).unwrap());
        Group {
            key: name.into(),
            label: name.into(),
            members: vec![project.clone()],
            project,
            is_pinned: false,
            is_archived,
        }
    }

    fn names(rows: &[Row]) -> Vec<&str> {
        let name = |row| match row {
            &Row::All => "All",
            Row::Project(key) => &**key,
        };
        rows.iter().map(name).collect()
    }

    #[test]
    fn rows_stay_while_the_popup_is_open() {
        let before = [group("Aurora", false), group("Lantern", false), group("Notes", false)];
        let order = kept_order(&[], &before);
        assert_eq!(names(&rows(&order, &before, "")), ["All", "Aurora", "Lantern", "Notes"]);
        // One got pinned, one is new and one was archived.
        let after = [group("Notes", false), group("Quill", false), group("Aurora", false), group("Lantern", true)];
        let order = kept_order(&order, &after);
        assert_eq!(names(&rows(&order, &after, "")), ["All", "Aurora", "Notes", "Quill"]);
        assert_eq!(names(&rows(&order, &after, "no")), ["Notes"]);
        assert!(rows(&order, &after, "unknown").is_empty());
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
    fn the_footer_names_what_shows() {
        let known = |id: &str| Known { id: id.into(), label: id.into(), ..Known::default() };
        let known = [known("Desk"), known("Laptop"), known("Shed")];
        let label = |excluded: &[&str]| {
            let excluded_environments = excluded.iter().map(|id| Arc::from(*id)).collect();
            label(&known, &Filter { excluded_environments, ..Filter::default() })
        };
        assert_eq!(&*label(&[]), "All environments");
        assert_eq!(&*label(&["Desk"]), "2 environments");
        assert_eq!(&*label(&["Desk", "Shed"]), "Laptop");
        assert_eq!(&*label(&["Desk", "Shed", "Laptop"]), "No environments");
    }
}
