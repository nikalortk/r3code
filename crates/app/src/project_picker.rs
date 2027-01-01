//! The dialog that asks which project a new thread is for.

use std::sync::Arc;

use gpui::{
    AppContext, BoxShadow, Context, DismissEvent, Div, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, Window, div, point, prelude::FluentBuilder, px,
};
use r3code_core::{
    groups::Listed,
    model::{Host, Key, Project},
    time::Ts,
};
use rustc_hash::FxHashMap;

use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    images::Images,
    theme::{fade, theme},
    ui,
};

const WIDTH: f32 = 576.;
const HIGHEST: f32 = 420.;
const CONTROL: &str = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl" };
const ALT: &str = if cfg!(target_os = "macos") { "⌥" } else { "Alt" };

/// What the user picked. `None` stands for a thread without a project.
pub struct Picked(pub Option<Key>);

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Project(usize),
    Without,
}

pub struct ProjectPicker {
    images: Entity<Images>,
    /// What the computers that they are on are called.
    computers: Vec<(Host, SharedString)>,
    projects: Vec<Arc<Project>>,
    has_scratch: bool,
    /// The project that the user is in now. It comes first.
    current: Option<Key>,
    search: Entity<Editor>,
    query: String,
    rows: Vec<Row>,
    active: usize,
    scroll: ScrollHandle,
}

impl EventEmitter<Picked> for ProjectPicker {}
impl EventEmitter<DismissEvent> for ProjectPicker {}

impl ProjectPicker {
    pub fn new(
        images: Entity<Images>,
        all: &Listed,
        current: Option<Key>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| Editor::line(window, cx));
        search.update(cx, |search, cx| search.focus(window, cx));
        cx.observe(&search, |this, _, cx| this.search(cx)).detach();
        let projects = listed(all, current.as_ref());
        let name = |host: Host, label: &Arc<str>| if host == Host::LOCAL { "Local".into() } else { ui::shared(label) };
        let computers = all.known.iter().map(|known| (known.host, name(known.host, &known.label))).collect();
        let has_scratch = all.known(Host::LOCAL).is_some_and(|known| known.models.has_scratch());
        let mut picker = Self {
            images,
            computers,
            projects,
            has_scratch,
            current,
            search,
            query: String::new(),
            rows: Vec::new(),
            active: 0,
            scroll: ScrollHandle::new(),
        };
        picker.rows = rows(&picker.projects, picker.has_scratch, "");
        picker
    }

    /// Finds what the user is looking for, if that changed.
    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).draft().text().trim().to_lowercase();
        if self.query != query {
            self.rows = rows(&self.projects, self.has_scratch, &query);
            self.query = query;
            self.active = 0;
            self.scroll.set_offset(point(px(0.), px(0.)));
        }
        cx.notify();
    }

    fn pick(&self, index: usize, cx: &mut Context<Self>) {
        match self.rows.get(index) {
            Some(Row::Project(project)) => cx.emit(Picked(Some(self.projects[*project].key()))),
            Some(Row::Without) => cx.emit(Picked(None)),
            None => {}
        }
    }

    /// The rows that Ctrl and a number pick.
    fn numbered(&self) -> impl Iterator<Item = usize> {
        let projects = self.rows.iter().enumerate().filter(|(_, row)| **row != Row::Without);
        projects.map(|(index, _)| index).take(9)
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let count = self.rows.len().max(1);
        match &*event.keystroke.key {
            key if modifiers.secondary(cx) && !modifiers.alt && !modifiers.shift => {
                let Some(number) = key.parse::<usize>().ok().filter(|number| *number > 0) else { return };
                if let Some(index) = self.numbered().nth(number - 1) {
                    self.pick(index, cx);
                }
            }
            _ if modifiers.modified() => return,
            // The field only leaves this key to us when there is nothing to erase.
            "escape" | "backspace" => cx.emit(DismissEvent),
            "up" => self.active = (self.active + count - 1) % count,
            "down" => self.active = (self.active + 1) % count,
            "enter" => self.pick(self.active, cx),
            _ => return,
        }
        self.scroll.scroll_to_item(self.active);
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, index: usize, number: Option<usize>, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_active = index == self.active;
        let (symbol, title, about, is_pinned, keys) = match self.rows[index] {
            Row::Project(project) => {
                let project = self.projects[project].clone();
                let is_current = self.current.as_ref() == Some(&project.key());
                let computer = self.computers.iter().find(|(host, _)| *host == project.host);
                let parts = is_current.then(|| "Current".into()).into_iter();
                let parts: Vec<SharedString> = parts
                    .chain(computer.map(|(_, name)| name.clone()))
                    .chain([ui::shared(&project.workspace_root)])
                    .collect();
                let symbol = ui::project_icon(&project, 16., false, &self.images, window, cx).into_any_element();
                let keys = number.map(|number| vec![CONTROL.into(), SharedString::from(number.to_string())]);
                (symbol, ui::shared(&project.title), Some(parts.join(" · ")), project.pinned_at.is_some(), keys)
            }
            Row::Without => {
                let symbol = icon(Icon::MessageSquareDashed, 16., theme().muted).into_any_element();
                (symbol, "No project".into(), None, false, Some([CONTROL, ALT, "N"].map(Into::into).into()))
            }
        };
        let pin = (is_active || is_pinned) && self.rows[index] != Row::Without;
        let pin_color = if is_pinned { theme().foreground } else { theme().muted };
        div()
            .id(("project", index))
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .min_h(px(28.))
            .px(px(8.))
            .py(px(6.))
            .rounded(px(theme().round(8.)))
            .cursor_pointer()
            .when(is_active, |row| row.bg(fade(theme().foreground, 0.08)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.active != index {
                    this.active = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(index, cx)))
            .child(symbol)
            .child(div().flex().flex_col().flex_1().min_w_0().child(ui::cut_off(title).line_height(px(20.))).children(
                about.map(|about| {
                    ui::cut_off(about).text_size(px(12.)).line_height(px(16.)).text_color(fade(theme().muted, 0.7))
                }),
            ))
            .when(pin, |row| {
                let pin = div().flex().flex_none().items_center().justify_center().size(px(24.));
                row.child(pin.child(icon(Icon::Pin, 14., pin_color)))
            })
            .children(keys.map(|keys| div().flex().flex_none().gap(px(4.)).children(keys.into_iter().map(keycap))))
    }

    fn list(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let numbered: Vec<usize> = self.numbered().collect();
        let list = (0..self.rows.len()).map(|index| {
            let number = numbered.iter().position(|numbered| *numbered == index).map(|place| place + 1);
            self.row(index, number, window, cx).into_any_element()
        });
        let list: Vec<_> = list.collect();
        let is_empty = list.is_empty();
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .when(!is_empty, |all| {
                let label = div().flex_none().px(px(16.)).pt(px(14.)).pb(px(6.));
                let label = label.text_size(px(12.)).line_height(px(16.)).font_weight(FontWeight::MEDIUM);
                all.child(label.text_color(theme().muted).child("Projects")).child(
                    div()
                        .id("projects")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_h_0()
                        .px(px(8.))
                        .pb(px(8.))
                        .overflow_y_scroll()
                        .track_scroll(&self.scroll)
                        .children(list),
                )
            })
            .when(is_empty, |all| {
                let note = div().py(px(40.)).flex().justify_center().text_color(theme().muted);
                all.child(note.child("No matching projects."))
            })
    }
}

impl Render for ProjectPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let height = f32::from(window.viewport_size().height);
        let top = (height * 0.25).min(height * 0.9 - HIGHEST).max(height * 0.1);
        let is_empty = self.search.read(cx).draft().text().is_empty();
        let back = cx.listener(|_, _, _, cx| cx.emit(DismissEvent));
        let search = div()
            .flex()
            .flex_none()
            .items_center()
            .px(px(8.))
            .py(px(6.))
            .child(ui::icon_button("back", Icon::ArrowLeft, 32., 16., theme().muted).cursor_pointer().on_click(back))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(34.))
                    .pt(px((34. - 22.75) / 2. - editor::EDGE))
                    .line_height(px(22.75))
                    .when(is_empty, |field| {
                        let hint = div().absolute().left(px(editor::EDGE)).top(px((34. - 22.75) / 2.));
                        field.child(hint.text_color(theme().muted).child("Search..."))
                    })
                    .child(self.search.clone()),
            );
        let dialog = div()
            .id("project-dialog")
            .flex()
            .flex_col()
            .w(px(WIDTH))
            .max_w(window.viewport_size().width - px(32.))
            .max_h(px(HIGHEST.min(height * 0.8)))
            .overflow_hidden()
            .rounded(px(theme().round(16.)))
            .border_1()
            .border_color(theme().border)
            .bg(theme().background)
            .shadow(vec![BoxShadow {
                color: theme().dialog_shadow,
                offset: point(px(0.), px(24.)),
                blur_radius: px(64.),
                spread_radius: px(-24.),
                inset: false,
            }])
            .text_size(px(14.))
            // A press inside must not reach the backdrop.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(search)
            .child(self.list(window, cx))
            .child(footer());
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(top))
            .bg(fade(theme().background, 0.64))
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .child(dialog)
    }
}

/// The projects to choose from: first the one the user is in, then those that are pinned, and then
/// those with the latest threads.
fn listed(all: &Listed, current: Option<&Key>) -> Vec<Arc<Project>> {
    let mut used: FxHashMap<(Host, &str), Ts> = FxHashMap::default();
    for thread in &all.all.threads {
        if let Some(project) = thread.project_id.as_deref() {
            let at = thread.latest_user_authored_message_at.unwrap_or(thread.created_at);
            used.entry((thread.host, project)).and_modify(|last| *last = at.max(*last)).or_insert(at);
        }
    }
    let projects = all.all.projects.iter();
    let mut projects: Vec<_> =
        projects.filter(|project| project.archived_at.is_none() && !all.is_scratch(project)).cloned().collect();
    projects.sort_by_key(|project| {
        let last = std::cmp::Reverse(used.get(&(project.host, &*project.id)).copied());
        (current != Some(&project.key()), project.pinned_at.is_none(), last)
    });
    projects
}

/// What a search leaves of the list. Every word has to be in a project's name or folder.
fn rows(projects: &[Arc<Project>], has_scratch: bool, query: &str) -> Vec<Row> {
    let fits = |text: &str| {
        let text = text.to_lowercase();
        query.split_whitespace().all(|word| text.contains(word))
    };
    let found = projects.iter().enumerate();
    let found = found.filter(|(_, project)| fits(&format!("{} {}", project.title, project.workspace_root)));
    let mut rows: Vec<Row> = found.map(|(index, _)| Row::Project(index)).collect();
    if has_scratch && fits("No project") {
        // It follows the pinned projects and one more.
        let pinned = rows.iter().take_while(|row| match row {
            Row::Project(index) => projects[*index].pinned_at.is_some(),
            Row::Without => false,
        });
        let place = (pinned.count() + 1).min(rows.len());
        rows.insert(place, Row::Without);
    }
    rows
}

fn keycap(key: SharedString) -> Div {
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

/// Says what the keys do.
fn footer() -> Div {
    let key = |key: &'static str| keycap(key.into()).bg(fade(theme().foreground, 0.08)).text_color(theme().foreground);
    let arrow =
        |symbol| keycap("".into()).bg(fade(theme().foreground, 0.08)).child(icon(symbol, 12., theme().foreground));
    let hint = |keys: Vec<Div>, label: &'static str| {
        div().flex().items_center().gap(px(6.)).child(div().flex().gap(px(4.)).children(keys)).child(label)
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .px(px(16.))
        .py(px(10.))
        .gap(px(12.))
        .border_t_1()
        .border_color(fade(theme().foreground, 0.07))
        .bg(fade(theme().foreground, 0.025))
        .rounded_b(px(theme().round(15.)))
        .text_size(px(14.))
        .line_height(px(20.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .child(hint(vec![arrow(Icon::ArrowUp), arrow(Icon::ArrowDown)], "Navigate"))
        .child(hint(vec![key("Enter")], "Select"))
        .child(hint(vec![key("Backspace")], "Back"))
        .child(hint(vec![key("Esc")], "Back"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn projects(titles: &[(&str, bool)]) -> Vec<Arc<Project>> {
        let project = |(title, is_pinned): &(&str, bool)| {
            let pinned = if *is_pinned { r#","pinnedAt":"2026-01-01T00:00:00.000Z""# } else { "" };
            let raw = format!(r#"{{"id":"{title}","title":"{title}","workspaceRoot":"/work/{title}"{pinned}}}"#);
            Arc::new(serde_json::from_str(&raw).unwrap())
        };
        titles.iter().map(project).collect()
    }

    #[test]
    fn doing_without_a_project_comes_after_the_first_one() {
        use Row::{Project, Without};
        let some = projects(&[("Aurora", false), ("Lantern", false)]);
        assert_eq!(rows(&some, true, ""), [Project(0), Without, Project(1)]);
        assert_eq!(rows(&some, false, ""), [Project(0), Project(1)]);
        let pinned = projects(&[("Aurora", true), ("Lantern", false), ("Notes", false)]);
        assert_eq!(rows(&pinned, true, ""), [Project(0), Project(1), Without, Project(2)]);
        assert_eq!(rows(&[], true, ""), [Without]);
    }

    #[test]
    fn a_search_finds_names_and_folders() {
        let some = projects(&[("Aurora", false), ("Lantern", false)]);
        assert_eq!(rows(&some, true, "lan"), [Row::Project(1)]);
        assert_eq!(rows(&some, true, "work aur"), [Row::Project(0)]);
        assert_eq!(rows(&some, true, "no pro"), [Row::Without]);
        assert!(rows(&some, true, "unknown").is_empty());
    }
}
