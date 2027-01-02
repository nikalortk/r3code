//! What stands around the changes: the bar above them, the tree of files next to them, and the
//! conversations that have no place in them.

use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, Context, CursorStyle, Div, FontWeight, Hsla, InteractiveElement, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, canvas, div, prelude::FluentBuilder, px, uniform_list,
};
use r3code_core::pull_request::{
    diff::Status,
    model::short,
    tree::{self, Row},
};

use super::{
    Popup, PullRequestView, Tab,
    code::TALK_EDGES,
    parts::{self, INSET, Tone},
};
use crate::{
    assets::{Icon, icon, symbol},
    files::file_icon,
    theme::{Fonts, fade, theme},
    ui,
};

const TOOLBAR: f32 = 40.;
/// Bars with more room than this show more words, or buttons instead of a menu.
const ROOM_FOR_BUTTONS: f32 = 512.;
const ROOM_FOR_HEADLINE: f32 = 576.;
const ROOM_FOR_TESTS: f32 = 672.;

const TREE_USUAL: f32 = 320.;
const TREE_LEAST: f32 = 192.;
const TREE_MOST: f32 = 560.;
/// What the tree leaves for the changes.
const CODE_LEAST: f32 = 256.;
/// Where the pointer can take hold of the tree's edge.
const GRIP: f32 = 8.;
const ROW: f32 = 24.;
/// How much further in each folder's files begin.
const STEP: f32 = 12.;

/// How wide the tree is next to the changes, when the user made it this wide.
fn tree_width(page: f32, chosen: Option<f32>) -> f32 {
    let most = TREE_MOST.min(page - CODE_LEAST).max(TREE_LEAST);
    chosen.unwrap_or_else(|| TREE_USUAL.min(page * 0.4)).clamp(TREE_LEAST, most)
}

/// The letter and the color that say what happened to a file.
fn status_look(status: Status) -> (&'static str, Hsla) {
    match status {
        Status::Added => ("A", theme().success),
        Status::Deleted => ("D", theme().error),
        Status::Changed => ("M", theme().link),
        Status::Renamed => ("R", theme().link),
    }
}

/// A button of the bar. `is_on` says whether what it stands for is the case now.
fn tool(id: &'static str, symbol: Icon, is_on: bool, tip: &'static str) -> Stateful<Div> {
    let color = if is_on { theme().foreground } else { theme().muted };
    let button = ui::icon_button(id, symbol, 28., 14., color).cursor_pointer();
    ui::tipped(button.when(is_on, |button| button.bg(theme().accent)), tip)
}

impl PullRequestView {
    /// Above the files: which commits they are from, how many were read, and how they look.
    pub(super) fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let room = self.width - 2. * INSET;
        let has_commits = self.activity.as_ref().is_some_and(|activity| !activity.commits.is_empty());
        let scope = has_commits.then(|| self.scope_button(room, cx));
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .h(px(TOOLBAR))
            .px(px(INSET))
            .border_b_1()
            .border_color(fade(theme().border, 0.6))
            .text_color(theme().muted)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .items_center()
                    .gap(px(12.))
                    .children(scope)
                    .child(self.counts(room, cx)),
            )
            .child(div().flex().flex_none().items_center().gap(px(4.)).children(self.tools(room, cx)))
    }

    /// Says whose changes show, and lets the user choose one commit.
    fn scope_button(&self, room: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let commits = self.activity.iter().flat_map(|activity| &activity.commits);
        let name = match self.code.commit() {
            None => ui::cut_off("All commits"),
            Some(oid) => match commits.into_iter().find(|commit| commit.oid == *oid) {
                Some(commit) if room >= ROOM_FOR_HEADLINE => ui::cut_off(ui::shared(&commit.message_headline)),
                _ => ui::cut_off(short(oid).to_owned()).font_family(Fonts::get(cx).code.clone()),
            },
        };
        let button = parts::button("choose-commits", None, "", Tone::Ghost)
            .flex_shrink(1.)
            .min_w_0()
            .max_w(px(256.))
            .bg(theme().accent_on_background)
            .child(name.min_w_0())
            .child(icon(Icon::ChevronDown, 14., fade(theme().foreground, 0.7)).flex_none());
        parts::live(button, true, cx.listener(|this, _, window, cx| this.show_popup(Popup::Commits, window, cx)))
    }

    /// How many files there are, and how many of them were read.
    fn counts(&self, room: f32, cx: &mut Context<Self>) -> Div {
        let files = &self.code.files;
        let hidden = files.iter().filter(|changed| !self.is_listed(changed)).count();
        let count = if self.code.is_done() {
            parts::counted(files.len(), "file")
        } else {
            format!("{}+ files", files.len()).into()
        };
        let tests = (hidden > 0 && room >= ROOM_FOR_TESTS).then(|| {
            let show = cx.listener(|this, _, _, cx| this.prefer(|preferences| preferences.hides_tests = false, cx));
            div()
                .id("hidden-tests")
                .cursor_pointer()
                .hover(|style| style.text_color(theme().foreground))
                .child(SharedString::from(format!("{} hidden", parts::counted(hidden, "test file"))))
                .on_click(show)
                .into_any_element()
        });
        let is_whole = self.code.commit().is_none();
        let viewed = is_whole.then(|| {
            let viewed = files.iter().filter(|changed| self.has_viewed(&changed.file.path)).count();
            div().child(SharedString::from(format!("{viewed} / {} viewed", files.len()))).into_any_element()
        });
        let no_comments = (!is_whole).then(|| {
            let sign = div().id("no-comments").child(icon(Icon::MessageSquareOff, 14., theme().muted));
            let why = "A comment is anchored to the whole change, so switch to All commits to write one.";
            ui::tipped(sign, why).into_any_element()
        });
        let count = (!files.is_empty()).then(|| div().child(count).into_any_element());
        let mut line = div().flex().items_center().gap(px(6.)).whitespace_nowrap();
        for (index, part) in [count, tests, viewed, no_comments].into_iter().flatten().enumerate() {
            line = line.when(index > 0, |line| line.child(parts::dot())).child(part);
        }
        line
    }

    fn tools(&self, room: f32, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut tools = Vec::new();
        if room < ROOM_FOR_BUTTONS {
            let options = ui::icon_button("diff-options", Icon::Sliders, 28., 14., theme().muted);
            let open = cx.listener(|this, at: &gpui::Bounds<gpui::Pixels>, _, cx| this.open_diff_options(*at, cx));
            tools.push(parts::opener(options, open).into_any_element());
        } else {
            tools.extend(self.look_tools(cx));
        }
        let files = &self.code.files;
        let is_any_open = files.iter().any(|changed| self.is_file_open(&changed.file.path));
        let (fold, tip) = if is_any_open {
            (Icon::ChevronsDownUp, "Collapse all files")
        } else {
            (Icon::ChevronsUpDown, "Expand all files")
        };
        let fold = tool("fold-files", fold, false, tip);
        tools.push(
            fold.on_click(cx.listener(move |this, _, _, cx| this.fold_files(is_any_open, cx))).into_any_element(),
        );
        if files.iter().any(|changed| changed.is_test) {
            let hides = self.preferences.hides_tests;
            let tip = if hides { "Show test files" } else { "Hide test files" };
            let toggle = cx.listener(move |this, _, _, cx| {
                this.code.show_tests_again();
                this.prefer(|preferences| preferences.hides_tests = !hides, cx);
            });
            tools.push(tool("hide-tests", Icon::FlaskOff, hides, tip).on_click(toggle).into_any_element());
        }
        let shows = self.preferences.shows_file_tree;
        let tip = if shows { "Hide file tree" } else { "Show file tree" };
        let toggle = cx.listener(move |this, _, _, cx| {
            this.prefer(|preferences| preferences.shows_file_tree = !shows, cx);
        });
        tools.push(tool("show-tree", Icon::FolderTree, shows, tip).on_click(toggle).into_any_element());
        tools
    }

    /// How the lines look. These are in a menu when there is little room.
    fn look_tools(&self, cx: &mut Context<Self>) -> [AnyElement; 3] {
        let hides = self.code.hides_spaces();
        let tip = if hides { "Show whitespace changes" } else { "Hide whitespace changes" };
        let spaces = tool("hide-spaces", Icon::Pilcrow, hides, tip)
            .on_click(cx.listener(move |this, _, _, cx| this.hide_spaces(!hides, cx)));
        let layouts = [(false, Icon::Rows, "Stacked diff view"), (true, Icon::Columns, "Split diff view")];
        let layouts = layouts.map(|(splits, symbol, tip)| {
            let is_on = self.preferences.splits_changes == splits;
            let pick = cx.listener(move |this, _, _, cx| {
                this.prefer(|preferences| preferences.splits_changes = splits, cx);
            });
            tool(if splits { "split" } else { "stacked" }, symbol, is_on, tip).on_click(pick)
        });
        let wraps = self.preferences.wraps_lines;
        let tip = if wraps { "Disable line wrapping" } else { "Enable line wrapping" };
        let wrap = tool("wrap-lines", Icon::TextWrap, wraps, tip).on_click(cx.listener(move |this, _, _, cx| {
            this.prefer(|preferences| preferences.wraps_lines = !wraps, cx);
        }));
        [
            spaces.into_any_element(),
            div().flex().gap(px(2.)).children(layouts).into_any_element(),
            wrap.into_any_element(),
        ]
    }

    /// What shows when all files are tests, and those are hidden.
    pub(super) fn only_tests(&self, cx: &mut Context<Self>) -> Div {
        let button = parts::live(
            parts::button("show-tests", None, "Show test files", Tone::Outline),
            true,
            cx.listener(|this, _, _, cx| this.prefer(|preferences| preferences.hides_tests = false, cx)),
        );
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(INSET))
            .py(px(20.))
            .child(parts::muted(format!("{} hidden", parts::counted(self.code.files.len(), "test file"))))
            .child(button)
    }

    /// The conversations that have no line to stand below.
    pub(super) fn orphans_section(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let orphans = self.code.orphans.clone();
        if orphans.is_empty() {
            return None;
        }
        let is_open = self.code.shows_orphans;
        let what = if self.code.is_done() { "current diff" } else { "diff loaded so far" };
        let chevron = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let head = div()
            .id("orphans")
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(INSET))
            .py(px(8.))
            .text_color(theme().muted)
            .cursor_pointer()
            .child(SharedString::from(format!("Conversations not on the {what}")))
            .child(icon(chevron, 14., theme().muted))
            .child(orphans.len().to_string())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.code.shows_orphans = !is_open;
                cx.notify();
            }));
        let list = is_open.then(|| {
            let mut list = div().id("orphans-list").max_h(px(256.)).overflow_y_scroll().px(px(4.)).pb(px(4.));
            let mut last: Option<&Arc<str>> = None;
            for talk in orphans.iter() {
                let thread = &talk.thread;
                if let Some(path) = thread.path.as_ref().filter(|path| last != Some(path)) {
                    list = list.child(parts::muted(ui::shared(path)).px(px(12.)).truncate());
                    last = Some(path);
                }
                let line = thread.line.map(|line| parts::muted(format!("Line {line}")).px(px(12.)).pt(px(4.)));
                let is_open = !self.is_toggled(Tab::Code, &thread.id);
                let card = self.line_talk(talk, is_open, self.width - 8. - TALK_EDGES, window, cx);
                list = list.children(line).child(card);
            }
            list
        });
        Some(div().flex_none().border_b_1().border_color(fade(theme().border, 0.6)).child(head).children(list))
    }

    /// How much room the tree takes next to the changes.
    pub(super) fn tree_width(&self) -> f32 {
        if !self.preferences.shows_file_tree || self.code.files.is_empty() {
            return 0.;
        }
        tree_width(self.width, self.preferences.file_tree_width)
    }

    /// Works out again what only depends on the files and the conversations.
    pub(super) fn keep_code_surroundings(&mut self) {
        let shown = self.code.files.iter().filter(|changed| self.is_listed(changed));
        let shown = shown.map(|changed| (&changed.file.path, changed.file.status));
        let rows = tree::rows(shown, &self.code.closed_folders);
        let mut orphans = self.orphans();
        // Those about the same file stand together, in the order in which the files came up.
        let mut paths: Vec<Option<Arc<str>>> = Vec::new();
        for talk in &orphans {
            if !paths.contains(&talk.thread.path) {
                paths.push(talk.thread.path.clone());
            }
        }
        orphans.sort_by_key(|talk| paths.iter().position(|path| *path == talk.thread.path));
        self.code.tree = rows.into();
        self.code.orphans = orphans.into();
    }

    /// The changed files in their folders, at the right of the changes.
    pub(super) fn file_tree(&self, cx: &mut Context<Self>) -> Option<Div> {
        let width = self.tree_width();
        if width <= 0. {
            return None;
        }
        let rows = self.code.tree.clone();
        let list = uniform_list(
            "changed-files",
            rows.len(),
            cx.processor(move |this: &mut Self, range: Range<usize>, _, cx| {
                this.code.tree.clone().get(range).unwrap_or_default().iter().map(|row| tree_row(row, cx)).collect()
            }),
        );
        let is_any_open = rows.iter().any(|row| row.is_open);
        let (all, tip) = if is_any_open {
            (Icon::ChevronsDownUp, "Collapse all folders")
        } else {
            (Icon::ChevronsUpDown, "Expand all folders")
        };
        let all = ui::icon_button("fold-folders", all, 24., 14., theme().muted).cursor_pointer();
        let all = ui::tipped(all, tip).on_click(cx.listener(move |this, _, _, cx| this.fold_folders(is_any_open, cx)));
        let count = rows.iter().filter(|row| row.status.is_some()).count();
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(28.))
            .mb(px(12.))
            .mt(px(8.))
            .pl(px(12.))
            .pr(px(8.))
            .child(div().flex_1().font_weight(FontWeight::MEDIUM).child("Files"))
            .child(parts::muted(count.to_string()))
            .child(all);
        Some(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_none()
                .w(px(width))
                .h_full()
                .border_l_1()
                .border_color(fade(theme().border, 0.6))
                .child(header)
                .child(list.flex_1().min_h_0().pb(px(8.)))
                .child(self.tree_edge(width, cx)),
        )
    }

    /// Lets the user make the tree wider or narrower.
    fn tree_edge(&self, width: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_held = self.code.held_edge.is_some();
        let view = cx.entity();
        let follow = canvas(
            |_, _, _| {},
            move |_, (), window, _| {
                let moved = view.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, _, _, cx| {
                    moved.update(cx, |this, cx| this.move_tree_edge(f32::from(event.position.x), cx));
                });
                window.on_mouse_event(move |_: &MouseUpEvent, _, _, cx| {
                    view.update(cx, |this, cx| {
                        this.code.held_edge = None;
                        cx.emit(super::Wish::Prefer(this.preferences));
                        cx.notify();
                    });
                });
            },
        );
        div()
            .id("tree-edge")
            .absolute()
            .left(px(-GRIP / 2.))
            .top_0()
            .bottom_0()
            .w(px(GRIP))
            .occlude()
            .cursor(CursorStyle::ResizeColumn)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.code.held_edge = Some((f32::from(event.position.x), width));
                    cx.notify();
                }),
            )
            .when(is_held, |edge| edge.child(follow.size_full()))
    }

    fn move_tree_edge(&mut self, x: f32, cx: &mut Context<Self>) {
        let Some((from, width)) = self.code.held_edge else { return };
        let chosen = Some(tree_width(self.width, Some(width + from - x)));
        if self.preferences.file_tree_width != chosen {
            self.preferences.file_tree_width = chosen;
            self.code.forget_lines();
            self.code.rows.list.remeasure();
            cx.notify();
        }
    }

    fn fold_folders(&mut self, is_folded: bool, cx: &mut Context<Self>) {
        let folders = self.code.tree.iter().filter(|row| row.status.is_none()).map(|row| row.path.clone());
        self.code.closed_folders = if is_folded { folders.collect() } else { Default::default() };
        self.rebuild_code(cx);
    }

    fn toggle_folder(&mut self, path: &Arc<str>, cx: &mut Context<Self>) {
        if !self.code.closed_folders.remove(path) {
            self.code.closed_folders.insert(path.clone());
        }
        self.rebuild_code(cx);
    }
}

fn tree_row(row: &Row, cx: &mut Context<PullRequestView>) -> AnyElement {
    let path = row.path.clone();
    let line = div()
        .id(SharedString::from(format!("tree-{path}")))
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(ROW))
        .pl(px(6. + row.depth as f32 * STEP))
        .pr(px(8.))
        .rounded(px(theme().round(6.)))
        .cursor_pointer()
        .hover(|style| style.bg(fade(theme().foreground, 0.07)));
    let name = ui::cut_off(ui::shared(&row.name)).flex_1();
    let line = match row.status {
        None => {
            let chevron = if row.is_open { Icon::ChevronDown } else { Icon::ChevronRight };
            let dot = div().flex_none().size(px(6.)).mr(px(3.)).rounded(px(theme().circle(6.)));
            line.child(icon(chevron, 14., theme().muted).flex_none())
                .child(name)
                .child(dot.bg(fade(theme().link, 0.5)))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_folder(&path, cx)))
        }
        Some(status) => {
            let (letter, color) = status_look(status);
            let (picture, _) = file_icon(&row.path);
            line.text_color(color)
                .child(symbol(picture, 14., color).flex_none())
                .child(name)
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(letter))
                .on_click(cx.listener(move |this, _, _, cx| this.go_to_file(&path, cx)))
        }
    };
    div().w_full().px(px(6.)).child(line).into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_tree_leaves_room_for_the_changes() {
        assert_eq!(tree_width(1000., None), 320.);
        assert_eq!(tree_width(600., None), 240.);
        assert_eq!(tree_width(600., Some(500.)), 344.);
        assert_eq!(tree_width(1400., Some(900.)), 560.);
        assert_eq!(tree_width(300., Some(250.)), 192.);
    }
}
