//! The dialog that asks which project a new thread is for.

use std::sync::Arc;

use gpui::{
    AppContext, Context, DismissEvent, Div, Entity, EventEmitter, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div,
    point, prelude::FluentBuilder, px,
};
use r3code_core::{
    model::{Id, Project},
    models::Models,
    shell::Shell,
    time::Ts,
};
use rustc_hash::FxHashMap;

use crate::{
    assets::{Icon, icon},
    dialog::{self, CONTROL},
    editor::Editor,
    images::Images,
    theme::theme,
    ui,
};

const ALT: &str = if cfg!(target_os = "macos") { "⌥" } else { "Alt" };

/// What the user picked.
#[derive(Clone)]
pub enum Picked {
    Project(Id),
    /// A thread without a project.
    Without,
    /// One that is not there yet.
    Add,
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    Project(usize),
    Without,
    Add,
}

pub struct ProjectPicker {
    images: Entity<Images>,
    /// The computer they are on.
    computer: Option<SharedString>,
    projects: Vec<Arc<Project>>,
    has_scratch: bool,
    /// The project that the user is in now. It comes first.
    current: Option<Id>,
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
        computer: Option<SharedString>,
        shell: &Shell,
        models: &Models,
        current: Option<Id>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        let search = cx.new(|cx| Editor::line(window, cx));
        search.update(cx, |search, cx| search.focus(window, cx));
        cx.observe(&search, |this, _, cx| this.search(cx)).detach();
        let projects = listed(shell, models, current.as_ref());
        let mut picker = Self {
            images,
            computer,
            projects,
            has_scratch: models.has_scratch(),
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
            Some(Row::Project(project)) => cx.emit(Picked::Project(self.projects[*project].id.clone())),
            Some(Row::Without) => cx.emit(Picked::Without),
            Some(Row::Add) => cx.emit(Picked::Add),
            None => {}
        }
    }

    /// The rows that Ctrl and a number pick.
    fn numbered(&self) -> impl Iterator<Item = usize> {
        let projects = self.rows.iter().enumerate().filter(|(_, row)| matches!(row, Row::Project(_)));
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
                let is_current = self.current.as_ref() == Some(&project.id);
                let parts = is_current.then(|| "Current".into()).into_iter();
                let parts: Vec<SharedString> =
                    parts.chain(self.computer.clone()).chain([ui::shared(&project.workspace_root)]).collect();
                let symbol = ui::project_icon(&project, 16., false, &self.images, window, cx).into_any_element();
                let keys = number.map(|number| vec![CONTROL.into(), SharedString::from(number.to_string())]);
                (symbol, ui::shared(&project.title), Some(parts.join(" · ")), project.pinned_at.is_some(), keys)
            }
            Row::Without => {
                let symbol = icon(Icon::MessageSquareDashed, 16., theme().muted).into_any_element();
                (symbol, "No project".into(), None, false, Some([CONTROL, ALT, "N"].map(Into::into).into()))
            }
            Row::Add => {
                (icon(Icon::FolderPlus, 16., theme().muted).into_any_element(), "Add project".into(), None, false, None)
            }
        };
        let pin = (is_active || is_pinned) && matches!(self.rows[index], Row::Project(_));
        let pin_color = if is_pinned { theme().foreground } else { theme().muted };
        dialog::row(is_active)
            .id(("project", index))
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.active != index {
                    this.active = index;
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(index, cx)))
            .child(symbol)
            .child(
                div().flex().flex_col().flex_1().min_w_0().child(ui::cut_off(title)).children(about.map(dialog::about)),
            )
            .when(pin, |row| {
                let pin = div().flex().flex_none().items_center().justify_center().size(px(24.));
                row.child(pin.child(icon(Icon::Pin, 14., pin_color)))
            })
            .children(
                keys.map(|keys| div().flex().flex_none().gap(px(4.)).children(keys.into_iter().map(dialog::keycap))),
            )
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
                all.child(dialog::label("Projects")).child(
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
            .when(is_empty, |all| all.child(dialog::note("No matching projects.")))
    }
}

impl Render for ProjectPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_empty = self.search.read(cx).draft().text().is_empty();
        let back = dialog::back_button().on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        let dialog = dialog::dialog(window)
            // A press inside must not reach the backdrop.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(dialog::field(back, &self.search, is_empty, "Search...".into()))
            .child(self.list(window, cx))
            .child(dialog::footer(Some("Select")));
        dialog::backdrop(window)
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .child(dialog)
    }
}

/// The projects to choose from: first the one the user is in, then those that are pinned, and then
/// those with the latest threads.
fn listed(shell: &Shell, models: &Models, current: Option<&Id>) -> Vec<Arc<Project>> {
    let mut used: FxHashMap<&str, Ts> = FxHashMap::default();
    for thread in &shell.threads {
        if let Some(project) = thread.project_id.as_deref() {
            let at = thread.latest_user_authored_message_at.unwrap_or(thread.created_at);
            used.entry(project).and_modify(|last| *last = at.max(*last)).or_insert(at);
        }
    }
    let projects = shell.projects.iter();
    let mut projects: Vec<_> =
        projects.filter(|project| project.archived_at.is_none() && !models.is_scratch(project)).cloned().collect();
    projects.sort_by_key(|project| {
        let last = std::cmp::Reverse(used.get(&*project.id).copied());
        (current != Some(&project.id), project.pinned_at.is_none(), last)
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
            Row::Without | Row::Add => false,
        });
        let place = (pinned.count() + 1).min(rows.len());
        rows.insert(place, Row::Without);
    }
    if fits("Add project") {
        rows.push(Row::Add);
    }
    rows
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
        use Row::{Add, Project, Without};
        let some = projects(&[("Aurora", false), ("Lantern", false)]);
        assert_eq!(rows(&some, true, ""), [Project(0), Without, Project(1), Add]);
        assert_eq!(rows(&some, false, ""), [Project(0), Project(1), Add]);
        let pinned = projects(&[("Aurora", true), ("Lantern", false), ("Notes", false)]);
        assert_eq!(rows(&pinned, true, ""), [Project(0), Project(1), Without, Project(2), Add]);
        assert_eq!(rows(&[], true, ""), [Without, Add]);
    }

    #[test]
    fn a_search_finds_names_and_folders() {
        let some = projects(&[("Aurora", false), ("Lantern", false)]);
        assert_eq!(rows(&some, true, "lan"), [Row::Project(1)]);
        assert_eq!(rows(&some, true, "work aur"), [Row::Project(0)]);
        assert_eq!(rows(&some, true, "no pro"), [Row::Without]);
        assert_eq!(rows(&some, true, "add"), [Row::Add]);
        assert!(rows(&some, true, "unknown").is_empty());
    }
}
