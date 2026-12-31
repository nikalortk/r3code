//! The menu that opens with the right mouse button.

use gpui::{
    BoxShadow, Context, DismissEvent, EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, Window, div,
    point, prelude::FluentBuilder, px,
};

use crate::theme::{fade, theme};

const WIDTH: f32 = 208.;
const ROW: f32 = 28.;
/// A line with some space above and below it.
const LINE: f32 = 9.;
/// Between the rows and the menu's edge, which has a border.
const PADDING: f32 = 5.;
/// The least space between the menu and the window's edge.
const MARGIN: f32 = 8.;

/// What the user can choose.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    OpenLink(SharedString),
    CopyLink(SharedString),
    Cut,
    Copy,
    Paste,
    SelectAll,
}

impl Choice {
    /// Returns what the choice is called, and the key that does the same.
    fn label(&self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::OpenLink(_) => ("Open in system browser", None),
            Self::CopyLink(_) => ("Copy Link", None),
            Self::Cut => ("Cut", Some("X")),
            Self::Copy => ("Copy", Some("C")),
            Self::Paste => ("Paste", Some("V")),
            Self::SelectAll => ("Select All", Some("A")),
        }
    }
}

struct Row {
    choice: Choice,
    is_enabled: bool,
    /// Whether a line is above it.
    is_apart: bool,
}

pub struct Menu {
    focus: FocusHandle,
    /// The place in the window that it belongs to.
    at: Point<Pixels>,
    rows: Vec<Row>,
    /// The row that the pointer or the arrow keys are on.
    active: Option<usize>,
}

impl EventEmitter<Choice> for Menu {}
impl EventEmitter<DismissEvent> for Menu {}

impl Menu {
    /// `groups` has the choices, and whether each can be chosen now. A line is between two groups.
    pub fn new(
        at: Point<Pixels>,
        groups: Vec<Vec<(Choice, bool)>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self { focus, at, rows: rows(groups), active: None }
    }

    fn choose(&self, index: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.get(index).filter(|row| row.is_enabled) {
            cx.emit(row.choice.clone());
        }
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        match &*event.keystroke.key {
            "escape" => cx.emit(DismissEvent),
            "up" => self.active = next(&self.rows, self.active, false),
            "down" => self.active = next(&self.rows, self.active, true),
            "enter" | "space" => self.active.into_iter().for_each(|index| self.choose(index, cx)),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Row { choice, is_enabled, is_apart } = &self.rows[index];
        let (is_enabled, (label, key)) = (*is_enabled, choice.label());
        let control = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
        let color = if is_enabled { theme().foreground } else { fade(theme().muted, 0.6) };
        let row = div()
            .id(("choice", index))
            .flex()
            .items_center()
            .justify_between()
            .h(px(ROW))
            .px(px(8.))
            .rounded(px(theme().round(6.)))
            .text_color(color)
            .when(is_enabled && self.active == Some(index), |row| row.bg(theme().accent))
            .when(is_enabled, |row| row.cursor_pointer())
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.active != Some(index) {
                    this.active = Some(index);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(index, cx)))
            .child(label)
            .children(key.map(|key| {
                let color = fade(theme().muted, if is_enabled { 1. } else { 0.6 });
                div().text_size(px(12.)).text_color(color).child(format!("{control}{key}"))
            }));
        let line = is_apart.then(|| div().h(px(1.)).mx(px(8.)).my(px((LINE - 1.) / 2.)).bg(theme().border));
        div().children(line).child(row)
    }
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let left = start(self.at.x.into(), WIDTH, viewport.width.into());
        let top = start(self.at.y.into(), height(&self.rows), viewport.height.into());
        let rows: Vec<_> = (0..self.rows.len()).map(|index| self.row(index, cx)).collect();
        let close = |_: &mut Self, _: &_, _: &mut Window, cx: &mut Context<Self>| cx.emit(DismissEvent);
        let menu = div()
            .absolute()
            .left(px(left))
            .top(px(top))
            .w(px(WIDTH))
            .p(px(PADDING - 1.))
            .rounded(px(theme().round(10.)))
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
            // A press inside must not reach what is behind the menu.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .children(rows);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(close))
            .on_mouse_down(MouseButton::Right, cx.listener(close))
            .child(menu)
    }
}

fn rows(groups: Vec<Vec<(Choice, bool)>>) -> Vec<Row> {
    let groups = groups.into_iter().filter(|group| !group.is_empty()).enumerate();
    let rows = groups.flat_map(|(group, choices)| {
        let choices = choices.into_iter().enumerate();
        choices.map(move |(index, (choice, is_enabled))| Row { choice, is_enabled, is_apart: group > 0 && index == 0 })
    });
    rows.collect()
}

fn height(rows: &[Row]) -> f32 {
    let lines = rows.iter().filter(|row| row.is_apart).count();
    rows.len() as f32 * ROW + lines as f32 * LINE + 2. * PADDING
}

/// Where the menu begins, so that it stays in the window. Without room after the pointer, it is
/// before it, and without room there either, it is as close as it can be.
fn start(at: f32, size: f32, window: f32) -> f32 {
    let furthest = window - size - MARGIN;
    let start = if at > furthest && at - size >= MARGIN { at - size } else { at };
    start.min(furthest).max(MARGIN)
}

/// The next row that can be chosen. After the last one comes the first.
fn next(rows: &[Row], active: Option<usize>, is_down: bool) -> Option<usize> {
    let count = rows.len();
    let first = active.unwrap_or(if is_down { count.saturating_sub(1) } else { 0 });
    let step = |by: usize| if is_down { (first + by) % count } else { (first + count - by) % count };
    (1..=count).map(step).find(|index| rows[*index].is_enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_rows() -> Vec<Row> {
        let link = vec![(Choice::CopyLink("https://example.com".into()), true)];
        rows(vec![Vec::new(), link, vec![(Choice::Copy, false), (Choice::SelectAll, true)]])
    }

    #[test]
    fn lines_are_only_between_groups() {
        let rows = some_rows();
        assert_eq!(rows.iter().map(|row| row.is_apart).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(height(&rows), 3. * ROW + LINE + 2. * PADDING);
    }

    #[test]
    fn keys_skip_what_cannot_be_chosen() {
        let rows = some_rows();
        assert_eq!(
            [next(&rows, None, true), next(&rows, Some(0), true), next(&rows, Some(2), true)],
            [Some(0), Some(2), Some(0)]
        );
        assert_eq!([next(&rows, None, false), next(&rows, Some(2), false)], [Some(2), Some(0)]);
        assert_eq!(next(&[], None, true), None);
    }

    #[test]
    fn it_stays_in_the_window() {
        assert_eq!(start(100., 200., 1000.), 100.);
        assert_eq!(start(900., 200., 1000.), 700.);
        assert_eq!(start(150., 200., 300.), 92.);
        assert_eq!(start(50., 200., 150.), MARGIN);
    }
}
