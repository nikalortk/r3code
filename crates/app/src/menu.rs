//! The menu that opens with the right mouse button.

use gpui::{
    BoxShadow, Context, DismissEvent, Div, EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    MouseButton, MouseMoveEvent, ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement,
    Styled, Window, div, point, prelude::FluentBuilder, px, transparent_black,
};
use r3code_core::pull_request::model::{Action, MergeMethod, Verdict};

use crate::{
    assets::{Icon, icon},
    right_panel::Surface,
    text::Type,
    theme::{Fonts, fade, theme},
};

const ROW: f32 = 28.;
const TEXT: f32 = 14.;
const LINE_HEIGHT: f32 = 20.;
const KEY_TEXT: f32 = 12.;
/// Between a row's edge and its text.
const INSET: f32 = 8.;
/// Between a choice and the key that does the same.
const KEY_GAP: f32 = 24.;
const ARROW: f32 = 16.;
const ICON: f32 = 16.;
const ICON_GAP: f32 = 8.;
/// A line with some space above and below it.
const LINE: f32 = 9.;
/// Between the rows and the menu's edge, which has a border.
const PADDING: f32 = 5.;
/// The least space between the menu and the window's edge.
const MARGIN: f32 = 8.;
/// Between a row and the menu that it opens.
const MORE_GAP: f32 = 4.;
const LEAST_WIDTH: f32 = 208.;
const LEAST_MORE_WIDTH: f32 = 128.;

/// What the user can choose.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    OpenLink(SharedString),
    /// One that leads to a file.
    OpenFile(SharedString),
    CopyLink(SharedString),
    Cut,
    Copy,
    Paste,
    SelectAll,

    // About a thread in the list.
    Pin,
    Unpin,
    Snooze,
    Wake,
    Settle,
    Unsettle,
    Rename,
    RegenerateTitle,
    MoveToProject,
    ContinueElsewhere,
    CopyThreadLink,
    CopyOther,
    CopyThreadId,
    CopyBranch,
    CopyPath,
    Archive,
    Delete,

    // About a terminal.
    AddToChat,
    JumpToLatest,

    // About a file.
    OpenInNewTab,
    CopyFilePath,
    CopyMention,

    // About the panel next to a thread.
    Open(Surface),
    CloseTab,
    CloseOtherTabs,
    CloseTabsToTheRight,
    CloseAllTabs,

    PullRequest(Pick),
}

/// What the user can choose about a pull request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pick {
    Refresh,
    Ask,
    Explain,
    FixFindings,
    Run(Action),
    /// How to merge, and whether it is done so now.
    Method(MergeMethod, bool),
    /// What the button says, which names the host.
    OpenOnHost(&'static str),
    CopyLink,
    CopyNumber,
    /// Whether comments of bots show now.
    Bots(bool),
    /// The same for conversations that are resolved, and reviews that were dismissed.
    Resolved(bool),
    Verdict(Verdict, bool),
}

impl Pick {
    fn label(self) -> &'static str {
        match self {
            Self::Refresh => "Refresh",
            Self::Ask => "Ask a question",
            Self::Explain => "Explain this PR",
            Self::FixFindings => "Fix findings in this thread",
            Self::Run(action) => match action {
                Action::Merge => "Merge now",
                Action::Ready => "Ready for review",
                Action::Draft => "Convert to draft",
                Action::Close => "Close",
                Action::Reopen => "Reopen",
                Action::EnableAutoMerge => "Enable auto-merge",
                Action::DisableAutoMerge => "Disable auto-merge",
                Action::UpdateBranch => "Update branch",
                Action::Revert => "Revert changes",
                Action::DeleteBranch => "Delete branch",
                Action::ApproveWorkflows => "Approve workflows to run",
                Action::Unknown => "",
            },
            Self::Method(method, _) => method.label(),
            Self::OpenOnHost(label) => label,
            Self::CopyLink => "Copy link",
            Self::CopyNumber => "Copy PR number",
            Self::Bots(_) => "Bot comments",
            Self::Resolved(_) => "Resolved or dismissed",
            Self::Verdict(verdict, _) => match verdict {
                Verdict::Comment | Verdict::Unknown => "Comment",
                Verdict::Approve => "Approve",
                Verdict::RequestChanges => "Request changes",
            },
        }
    }

    /// Choices that are on have a check mark. Those that are off leave room for it.
    fn icon(self) -> Icon {
        match self {
            Self::Refresh => Icon::RefreshCw,
            Self::Ask => Icon::MessageSquarePlus,
            Self::Explain => Icon::Info,
            Self::FixFindings => Icon::Hammer,
            Self::Run(action) => match action {
                Action::Merge | Action::EnableAutoMerge => Icon::GitMerge,
                Action::Ready | Action::Reopen => Icon::PullRequest,
                Action::Draft => Icon::PullRequestDraft,
                Action::Close => Icon::PullRequestClosed,
                Action::DisableAutoMerge => Icon::X,
                Action::UpdateBranch => Icon::GitBranch,
                Action::Revert => Icon::Undo,
                Action::DeleteBranch => Icon::Trash,
                Action::ApproveWorkflows | Action::Unknown => Icon::CirclePlay,
            },
            Self::OpenOnHost(_) => Icon::ExternalLink,
            Self::CopyLink | Self::CopyNumber => Icon::Copy,
            Self::Method(..) | Self::Bots(_) | Self::Resolved(_) | Self::Verdict(..) => Icon::Check,
        }
    }

    /// Whether it is something that can be on, but is not.
    fn is_off(self) -> bool {
        matches!(self, Self::Method(_, false) | Self::Bots(false) | Self::Resolved(false) | Self::Verdict(_, false))
    }

    fn is_destructive(self) -> bool {
        matches!(self, Self::Run(Action::Close | Action::DeleteBranch))
    }
}

impl Choice {
    /// Returns what the choice is called, and the key that does the same.
    fn label(&self) -> (&'static str, Option<&'static str>) {
        match self {
            Self::OpenLink(_) => ("Open in system browser", None),
            Self::OpenFile(_) => ("Open file", None),
            Self::CopyLink(_) => ("Copy Link", None),
            Self::Cut => ("Cut", Some("X")),
            Self::Copy => ("Copy", Some("C")),
            Self::Paste => ("Paste", Some("V")),
            Self::SelectAll => ("Select All", Some("A")),
            Self::Pin => ("Pin", Some("Shift+P")),
            Self::Unpin => ("Unpin", Some("Shift+P")),
            Self::Snooze => ("Snooze", None),
            Self::Wake => ("Wake", None),
            Self::Settle => ("Settle", Some("Shift+S")),
            Self::Unsettle => ("Un-settle", Some("Shift+S")),
            Self::Rename => ("Rename…", None),
            Self::RegenerateTitle => ("Regenerate title", None),
            Self::MoveToProject => ("Move to project…", None),
            Self::ContinueElsewhere => ("Continue on another machine…", None),
            Self::CopyThreadLink => ("Copy link", None),
            Self::CopyOther => ("Copy other", None),
            Self::CopyThreadId => ("Thread ID", None),
            Self::CopyBranch => ("Branch", None),
            Self::CopyPath => ("Path", None),
            Self::Archive => ("Archive", None),
            Self::Delete => ("Delete…", None),
            Self::AddToChat => ("Add to chat", None),
            Self::JumpToLatest => ("Jump to latest", None),
            Self::OpenInNewTab => ("Open in new tab", None),
            Self::CopyFilePath => ("Copy path", None),
            Self::CopyMention => ("Copy mention", None),
            Self::Open(surface) => (surface.label(), None),
            Self::CloseTab => ("Close", None),
            Self::CloseOtherTabs => ("Close others", None),
            Self::CloseTabsToTheRight => ("Close to the right", None),
            Self::CloseAllTabs => ("Close all", None),
            Self::PullRequest(pick) => (pick.label(), None),
        }
    }

    fn icon(&self) -> Option<Icon> {
        match self {
            Self::Open(surface) => Some(surface.icon()),
            Self::PullRequest(pick) => Some(pick.icon()),
            _ => None,
        }
    }

    /// Whether the icon only leaves room for the check mark that others have.
    fn is_off(&self) -> bool {
        matches!(self, Self::PullRequest(pick) if pick.is_off())
    }

    /// Whether something is lost for good.
    fn is_destructive(&self) -> bool {
        *self == Self::Delete || matches!(self, Self::PullRequest(pick) if pick.is_destructive())
    }
}

/// A choice in a menu.
#[derive(Clone, Debug, PartialEq)]
pub struct Item {
    choice: Choice,
    is_enabled: bool,
    /// What does the same outside of the menu.
    key: Option<&'static str>,
    /// Whether it leads to more choices, even if it can't be chosen now.
    has_more: bool,
    more: Vec<Vec<Item>>,
}

impl Item {
    pub fn new(choice: Choice, is_enabled: bool) -> Self {
        let key = choice.label().1;
        Self { choice, is_enabled, key, has_more: false, more: Vec::new() }
    }

    /// Leads to another menu with these choices.
    pub fn with_more(self, more: Vec<Vec<Self>>) -> Self {
        Self { has_more: true, more, ..self }
    }

    /// Leaves out the key, which would do something else here.
    pub fn without_key(self) -> Self {
        Self { key: None, ..self }
    }

    /// Has another key than usual.
    pub fn with_key(self, key: &'static str) -> Self {
        Self { key: Some(key), ..self }
    }

    #[cfg(test)]
    pub fn choice(&self) -> &Choice {
        &self.choice
    }

    #[cfg(test)]
    pub fn is_enabled(&self) -> bool {
        self.is_enabled
    }

    fn key(&self) -> Option<String> {
        // This one only works while the menu is open.
        if let Choice::Open(surface) = self.choice {
            return Some(surface.key().into());
        }
        let key = self.key?;
        Some(match key.strip_prefix("Shift+") {
            _ if !cfg!(target_os = "macos") => format!("Ctrl+{key}"),
            Some(key) => format!("⇧⌘{key}"),
            None => format!("⌘{key}"),
        })
    }
}

struct Row {
    item: Item,
    /// Whether a line is above it.
    is_apart: bool,
}

/// A row in the menu itself or in the one next to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Spot {
    Main(usize),
    More(usize),
}

/// The menu that a row has opened.
struct More {
    parent: usize,
    rows: Vec<Row>,
    /// The row that the pointer or the arrow keys are on. Without one, they are on the parent.
    active: Option<usize>,
    /// Where the pointer was on the parent last. On its way from there it may cross other rows.
    left_at: Point<Pixels>,
}

pub struct Menu {
    focus: FocusHandle,
    /// The place in the window that it belongs to.
    at: Point<Pixels>,
    rows: Vec<Row>,
    /// The row that the pointer or the arrow keys are on.
    active: Option<usize>,
    more: Option<More>,
}

impl EventEmitter<Choice> for Menu {}
impl EventEmitter<DismissEvent> for Menu {}

/// Where a menu is in the window.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Place {
    left: f32,
    top: f32,
    width: f32,
}

impl Menu {
    /// A line is between two groups.
    pub fn new(at: Point<Pixels>, groups: Vec<Vec<Item>>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        Self { focus, at, rows: rows(groups), active: None, more: None }
    }

    fn item(&self, spot: Spot) -> Option<&Item> {
        let row = match spot {
            Spot::Main(index) => self.rows.get(index),
            Spot::More(index) => self.more.as_ref()?.rows.get(index),
        };
        row.map(|row| &row.item).filter(|item| item.is_enabled)
    }

    /// The row that Enter chooses.
    fn current(&self) -> Option<Spot> {
        let more = self.more.as_ref().and_then(|more| more.active);
        more.map(Spot::More).or(self.active.map(Spot::Main))
    }

    fn choose(&mut self, spot: Spot, cx: &mut Context<Self>) {
        let Some(item) = self.item(spot) else { return };
        match spot {
            Spot::Main(index) if item.has_more => {
                if self.more.as_ref().is_none_or(|more| more.parent != index) {
                    self.open_more(index, self.at);
                }
                if let Some(more) = &mut self.more {
                    more.active = next(&more.rows, None, true);
                }
                cx.notify();
            }
            _ => cx.emit(item.choice.clone()),
        }
    }

    /// Shows what a row leads to, or nothing if it leads nowhere.
    fn open_more(&mut self, parent: usize, left_at: Point<Pixels>) {
        self.active = Some(parent);
        match &mut self.more {
            Some(more) if more.parent == parent => (more.active, more.left_at) = (None, left_at),
            _ => {
                let item = self.item(Spot::Main(parent)).filter(|item| item.has_more);
                self.more = item.map(|item| More { parent, rows: rows(item.more.clone()), active: None, left_at });
            }
        }
    }

    fn point_at(&mut self, spot: Spot, pointer: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let before = (self.current(), self.more.as_ref().map(|more| more.parent));
        match spot {
            Spot::Main(index) => {
                if self.is_on_the_way(index, pointer, window, cx) {
                    return;
                }
                self.open_more(index, pointer);
            }
            Spot::More(index) => {
                if let Some(more) = &mut self.more {
                    (self.active, more.active) = (Some(more.parent), Some(index));
                }
            }
        }
        if before != (self.current(), self.more.as_ref().map(|more| more.parent)) {
            cx.notify();
        }
    }

    /// Whether the pointer only crosses a row to get to the menu that another one has opened.
    fn is_on_the_way(&self, index: usize, pointer: Point<Pixels>, window: &Window, cx: &Context<Self>) -> bool {
        let is_outside = |more: &&More| more.active.is_none() && more.parent != index;
        let Some(more) = self.more.as_ref().filter(is_outside) else { return false };
        let (main, Some(place)) = self.places(window, cx) else { return false };
        let edge = if place.left > main.left { place.left } else { place.left + place.width };
        let [from, to] = [more.left_at, pointer].map(|at| (f32::from(at.x), f32::from(at.y)));
        leads_to(from, to, edge, (place.top, place.top + height(&more.rows)))
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let is_inside = self.more.as_ref().is_some_and(|more| more.active.is_some());
        match &*event.keystroke.key {
            "escape" | "left" if is_inside => self.more = None,
            "escape" => cx.emit(DismissEvent),
            "right" if !is_inside => {
                let leads_on = |spot: &Spot| self.item(*spot).is_some_and(|item| item.has_more);
                if let Some(spot) = self.current().filter(leads_on) {
                    self.choose(spot, cx);
                }
            }
            key @ ("up" | "down") => {
                let is_down = key == "down";
                match &mut self.more {
                    Some(more) if is_inside => more.active = next(&more.rows, more.active, is_down),
                    _ => (self.active, self.more) = (next(&self.rows, self.active, is_down), None),
                }
            }
            "enter" | "space" => {
                if let Some(spot) = self.current() {
                    self.choose(spot, cx);
                }
            }
            key => {
                let Some(surface) = Surface::of_key(key) else { return };
                let Some(index) = self.rows.iter().position(|row| row.item.choice == Choice::Open(surface)) else {
                    return;
                };
                self.choose(Spot::Main(index), cx);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// Where the menu is, and the one next to it.
    fn places(&self, window: &Window, cx: &Context<Self>) -> (Place, Option<Place>) {
        let viewport = window.viewport_size();
        let (right, bottom) = (viewport.width.into(), viewport.height.into());
        let width = width(&self.rows, LEAST_WIDTH, window, Fonts::get(cx));
        let left = start(self.at.x.into(), width, right);
        let main = Place { left, top: start(self.at.y.into(), height(&self.rows), bottom), width };
        let more = self.more.as_ref().map(|more| {
            let width = self::width(&more.rows, LEAST_MORE_WIDTH, window, Fonts::get(cx));
            let top = main.top + top_of(&self.rows, more.parent);
            let top = top.min(bottom - height(&more.rows) - MARGIN).max(MARGIN);
            Place { left: beside(main, width, right), top, width }
        });
        (main, more)
    }

    fn row(&self, spot: Spot, row: &Row, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let Row { item, is_apart } = row;
        let (is_enabled, is_destructive) = (item.is_enabled, item.choice.is_destructive());
        let is_active = match spot {
            Spot::Main(index) => self.active == Some(index),
            Spot::More(index) => self.more.as_ref().is_some_and(|more| more.active == Some(index)),
        };
        let color = match is_enabled {
            true if is_destructive => theme().error,
            true => theme().foreground,
            false => fade(theme().muted, 0.64),
        };
        let symbol_color = if item.choice.is_off() { transparent_black() } else { color };
        let quiet = fade(theme().muted, if is_enabled { 1. } else { 0.64 });
        let id = match spot {
            Spot::Main(index) => ("choice", index),
            Spot::More(index) => ("more-choice", index),
        };
        let row = div()
            .id(id)
            .flex()
            .items_center()
            .h(px(ROW))
            .px(px(INSET))
            .rounded(px(theme().round(6.)))
            .text_color(color)
            .when(is_enabled && is_active, |row| {
                row.bg(if is_destructive { fade(theme().danger, 0.1) } else { theme().accent })
            })
            .when(is_enabled, |row| row.cursor_pointer())
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                this.point_at(spot, event.position, window, cx);
            }))
            .on_click(cx.listener(move |this, _, _, cx| this.choose(spot, cx)))
            .children(item.choice.icon().map(|symbol| div().mr(px(ICON_GAP)).child(icon(symbol, ICON, symbol_color))))
            .child(div().flex_1().whitespace_nowrap().child(item.choice.label().0))
            .children(item.key().map(|key| div().text_size(px(KEY_TEXT)).text_color(quiet).child(key)))
            .when(item.has_more, |row| {
                row.child(div().mr(px(-2.)).child(icon(Icon::ChevronRight, ARROW, fade(quiet, 0.8))))
            });
        let line = is_apart.then(|| div().h(px(1.)).mx(px(INSET)).my(px((LINE - 1.) / 2.)).bg(theme().border));
        div().children(line).child(row)
    }
}

/// What rows lie on.
fn panel(Place { left, top, width }: Place) -> Div {
    div()
        .absolute()
        .left(px(left))
        .top(px(top))
        .w(px(width))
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
        .text_size(px(TEXT))
        .line_height(px(LINE_HEIGHT))
        // What is behind it must not notice the pointer, or a press.
        .occlude()
        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
}

impl Render for Menu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (main, place) = self.places(window, cx);
        let all = self.rows.iter().enumerate();
        let rows: Vec<_> = all.map(|(index, row)| self.row(Spot::Main(index), row, cx)).collect();
        let more = self.more.as_ref().zip(place).map(|(more, place)| {
            let all = more.rows.iter().enumerate();
            let rows: Vec<_> = all.map(|(index, row)| self.row(Spot::More(index), row, cx)).collect();
            panel(place).children(rows)
        });
        let close = |_: &mut Self, _: &_, _: &mut Window, cx: &mut Context<Self>| cx.emit(DismissEvent);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(close))
            .on_mouse_down(MouseButton::Right, cx.listener(close))
            .child(panel(main).children(rows))
            .children(more)
    }
}

fn rows(groups: Vec<Vec<Item>>) -> Vec<Row> {
    let groups = groups.into_iter().filter(|group| !group.is_empty()).enumerate();
    let rows = groups.flat_map(|(group, items)| {
        let items = items.into_iter().enumerate();
        items.map(move |(index, item)| Row { item, is_apart: group > 0 && index == 0 })
    });
    rows.collect()
}

/// As wide as the longest row, but not less than `least`.
fn width(rows: &[Row], least: f32, window: &Window, fonts: &Fonts) -> f32 {
    let look = |size| Type { size, ..Type::body() };
    let extent = |text: &str, size| f32::from(look(size).shape(text, window, fonts).width);
    let widths = rows.iter().map(|Row { item, .. }| {
        let key = item.key().map_or(0., |key| KEY_GAP + extent(&key, KEY_TEXT));
        let arrow = if item.has_more { INSET + ARROW - 2. } else { 0. };
        let icon = item.choice.icon().map_or(0., |_| ICON + ICON_GAP);
        icon + extent(item.choice.label().0, TEXT) + key + arrow
    });
    (widths.fold(0., f32::max) + 2. * (INSET + PADDING)).ceil().max(least)
}

fn height(rows: &[Row]) -> f32 {
    top_of(rows, rows.len()) + PADDING
}

/// How far below the menu's edge a row begins.
fn top_of(rows: &[Row], index: usize) -> f32 {
    let lines = rows.iter().take(index + 1).filter(|row| row.is_apart).count();
    PADDING + index as f32 * ROW + lines as f32 * LINE
}

/// Where the menu begins, so that it stays in the window. Without room after the pointer, it is
/// before it, and without room there either, it is as close as it can be.
fn start(at: f32, size: f32, window: f32) -> f32 {
    let furthest = window - size - MARGIN;
    let start = if at > furthest && at - size >= MARGIN { at - size } else { at };
    start.min(furthest).max(MARGIN)
}

/// Where a menu of this width begins next to another, on the right or else on the side with more room.
fn beside(main: Place, width: f32, window: f32) -> f32 {
    let right = main.left + main.width - PADDING + MORE_GAP;
    let left = main.left + PADDING - MORE_GAP;
    let is_left = right + width > window - MARGIN && left > window - right;
    let start = if is_left { left - width } else { right };
    start.min(window - width - MARGIN).max(MARGIN)
}

/// Whether the way from one point to another goes on to an edge, between two heights there.
fn leads_to(from: (f32, f32), to: (f32, f32), edge: f32, (top, bottom): (f32, f32)) -> bool {
    let way = (to.0 - from.0) / (edge - from.0);
    way > 0. && way <= 1. && (from.1 + (top - from.1) * way..=from.1 + (bottom - from.1) * way).contains(&to.1)
}

/// The next row that can be chosen. After the last one comes the first.
fn next(rows: &[Row], active: Option<usize>, is_down: bool) -> Option<usize> {
    let count = rows.len();
    let first = active.unwrap_or(if is_down { count.saturating_sub(1) } else { 0 });
    let step = |by: usize| if is_down { (first + by) % count } else { (first + count - by) % count };
    (1..=count).map(step).find(|index| rows[*index].item.is_enabled)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some_rows() -> Vec<Row> {
        let link = vec![Item::new(Choice::CopyLink("https://example.com".into()), true)];
        rows(vec![Vec::new(), link, vec![Item::new(Choice::Copy, false), Item::new(Choice::SelectAll, true)]])
    }

    #[test]
    fn lines_are_only_between_groups() {
        let rows = some_rows();
        assert_eq!(rows.iter().map(|row| row.is_apart).collect::<Vec<_>>(), [false, true, false]);
        assert_eq!(height(&rows), 3. * ROW + LINE + 2. * PADDING);
        assert_eq!([top_of(&rows, 0), top_of(&rows, 1)], [PADDING, PADDING + ROW + LINE]);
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

    #[test]
    fn another_menu_opens_where_there_is_room() {
        let main = |left| Place { left, top: 0., width: 200. };
        assert_eq!(beside(main(100.), 128., 1000.), 299.);
        assert_eq!(beside(main(780.), 128., 1000.), 653.);
        assert_eq!(beside(main(50.), 128., 300.), 164.);
    }

    #[test]
    fn the_pointer_can_cross_other_rows() {
        let leads = |to| leads_to((100., 50.), to, 200., (45., 150.));
        assert!(leads((150., 80.)));
        assert!(!leads((150., 120.)), "too far down");
        assert!(!leads((100., 60.)), "straight down");
        assert!(!leads((90., 60.)), "away from it");
        // It may also be on the left.
        assert!(leads_to((100., 50.), (50., 80.), 0., (45., 150.)));
    }
}
