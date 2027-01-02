//! The third tab: what changed in each file, with the conversations about its lines.

use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, FontWeight, HitboxBehavior, InteractiveElement, IntoElement,
    MouseMoveEvent, ParentElement, Pixels, Point, ScrollEvent, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, canvas, div, list, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Command, DiffEvent, DiffRequest},
    pull_request::{
        change::{Kind, LineComment},
        conversation::Conversation,
        diff::{Colors, File, Line, RowKind, Status},
        model::{Viewed, ViewedFile, short},
        status::readable_failure,
    },
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    Popup, PullRequestView, Row, Rows, Tab,
    fields::Field,
    header,
    parts::{self, INSET, Tone},
    sheet::Sheet,
};
use crate::{
    assets::{Icon, icon},
    theme::{Fonts, fade, theme},
    ui,
};

/// Lines are painted in groups of at most this many, so that only those on the screen are set.
const GROUP: usize = 60;
/// Far more than fit on a screen.
const MOST_SHEETS: usize = 128;
const HEADER: f32 = 32.;
const GAP: f32 = 24.;
/// Around and inside of a conversation.
const MARGIN: f32 = 12.;
const PADDING: f32 = 12.;

/// Why a file shows no lines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Nothing {
    Binary,
    /// There are too many for the host to send them with the others.
    Withheld {
        is_loading: bool,
    },
    OnlyMoved,
    Empty,
}

#[derive(Clone, Debug, PartialEq)]
pub enum CodeRow {
    Header {
        file: usize,
        path: Arc<str>,
        is_open: bool,
        is_viewed: bool,
    },
    Lines {
        file: usize,
        rows: Range<usize>,
    },
    Gap {
        file: usize,
        row: usize,
        count: u32,
    },
    Nothing {
        file: usize,
        why: Nothing,
    },
    Talk {
        conversation: Arc<Conversation>,
        is_open: bool,
    },
    /// A comment that waits for its review.
    Waiting {
        index: usize,
        comment: LineComment,
    },
    /// The comment that is being written.
    Draft,
    More,
    Failed,
    Truncated,
}

impl Row for CodeRow {
    fn is_same(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Header { path, .. }, Self::Header { path: other, .. }) => path == other,
            (Self::Talk { conversation, .. }, Self::Talk { conversation: other, .. }) => {
                conversation.thread.id == other.thread.id
            }
            (Self::Nothing { file, .. }, Self::Nothing { file: other, .. }) => file == other,
            _ => self == other,
        }
    }
}

/// A line that the user writes about.
#[derive(Clone, Debug, PartialEq)]
pub struct Draft {
    pub path: Arc<str>,
    pub old_path: Option<Arc<str>>,
    pub line: Line,
}

struct Changed {
    file: Arc<File>,
    /// They come later than the file.
    colors: Option<Arc<Colors>>,
}

#[derive(Clone, Debug, PartialEq)]
enum State {
    Unasked,
    Loading,
    Done,
    Failed(SharedString),
}

pub struct Code {
    pub rows: Rows<CodeRow>,
    /// Only what this commit changed.
    commit: Option<Arc<str>>,
    request: Option<Arc<DiffRequest>>,
    /// Files that were asked for by themselves.
    alone: Vec<Arc<DiffRequest>>,
    state: State,
    /// Whether the files are still those of an earlier request.
    is_stale: bool,
    is_truncated: bool,
    files: Vec<Changed>,
    viewed: FxHashMap<Arc<str>, Viewed>,
    /// Files that the user opened or closed.
    folded: FxHashMap<Arc<str>, bool>,
    /// Conversations whose other replies are on their way.
    pub awaited_replies: FxHashSet<Arc<str>>,
    pub draft: Option<Draft>,
    sheets: FxHashMap<(usize, usize), Rc<Sheet>>,
    /// How far the code of a file is scrolled to the side, and how wide it is.
    moved: FxHashMap<usize, (f32, f32)>,
    /// The line that the pointer moved to last.
    hovered: Option<(usize, usize)>,
}

/// Divides the lines of a file where something stands between them.
fn groups(file: &File, index: usize, mut between: FxHashMap<usize, Vec<CodeRow>>) -> Vec<CodeRow> {
    let mut rows = Vec::new();
    let mut start = 0;
    let close = |rows: &mut Vec<CodeRow>, range: Range<usize>| {
        if !range.is_empty() {
            rows.push(CodeRow::Lines { file: index, rows: range });
        }
    };
    for (at, row) in file.rows.iter().enumerate() {
        if let RowKind::Gap(count) = row.kind {
            close(&mut rows, start..at);
            rows.push(CodeRow::Gap { file: index, row: at, count });
            start = at + 1;
            continue;
        }
        let below = between.remove(&at);
        if below.is_some() || at + 1 - start == GROUP {
            close(&mut rows, start..at + 1);
            start = at + 1;
            rows.extend(below.into_iter().flatten());
        }
    }
    close(&mut rows, start..file.rows.len());
    rows
}

impl Code {
    pub fn new() -> Self {
        Self {
            rows: Rows::new(),
            commit: None,
            request: None,
            alone: Vec::new(),
            state: State::Unasked,
            is_stale: false,
            is_truncated: false,
            files: Vec::new(),
            viewed: FxHashMap::default(),
            folded: FxHashMap::default(),
            awaited_replies: FxHashSet::default(),
            draft: None,
            sheets: FxHashMap::default(),
            moved: FxHashMap::default(),
            hovered: None,
        }
    }

    pub fn has_failed(&self) -> bool {
        matches!(self.state, State::Failed(_))
    }

    pub fn is_unasked(&self) -> bool {
        self.state == State::Unasked
    }

    pub fn commit(&self) -> Option<&Arc<str>> {
        self.commit.as_ref()
    }

    /// Shows only what a commit changed, or everything again.
    pub fn choose(&mut self, commit: Option<Arc<str>>) {
        if self.commit != commit {
            self.commit = commit;
            self.files.clear();
            self.forget_lines();
        }
    }

    /// Sets all lines again.
    pub fn forget_lines(&mut self) {
        self.sheets.clear();
        self.moved.clear();
    }

    pub fn set_viewed(&mut self, files: &[ViewedFile]) {
        self.viewed = files.iter().map(|file| (file.path.clone(), file.state)).collect();
    }

    /// Takes in a part of the changes. Returns whether there are other rows now.
    pub fn set_diff(&mut self, request: &Arc<DiffRequest>, event: DiffEvent) -> bool {
        let is_main = self.request.as_ref().is_some_and(|own| Arc::ptr_eq(own, request));
        let alone = self.alone.iter().position(|own| Arc::ptr_eq(own, request));
        match event {
            DiffEvent::Page { page, is_last } if is_main => {
                if std::mem::take(&mut self.is_stale) {
                    self.files.clear();
                    self.forget_lines();
                    self.rows.list.remeasure();
                    self.is_truncated = false;
                }
                self.is_truncated |= page.is_truncated;
                self.files.extend(page.files.into_iter().map(|file| Changed { file, colors: None }));
                if is_last {
                    self.state = State::Done;
                }
                true
            }
            DiffEvent::Page { page, .. } if alone.is_some() => {
                for file in page.files {
                    let place = self.files.iter().position(|known| known.file.path == file.path);
                    // When it is still missing, asking once more would not help.
                    if let Some(place) = place.filter(|_| !file.rows.is_empty()) {
                        self.files[place] = Changed { file, colors: None };
                        self.sheets.retain(|(of, _), _| *of != place);
                    }
                }
                true
            }
            DiffEvent::Colors { file, colors } => {
                if let Some(place) = self.files.iter().position(|known| Arc::ptr_eq(&known.file, &file)) {
                    self.files[place].colors = Some(colors);
                    self.sheets.retain(|(of, _), _| *of != place);
                }
                false
            }
            DiffEvent::Failed(reason) if is_main => {
                const HINT: &str = "Try again, or view the changes on the host.";
                self.state = State::Failed(readable_failure(&reason, HINT).into());
                true
            }
            DiffEvent::Failed(_) if alone.is_some() => {
                self.alone.retain(|own| !Arc::ptr_eq(own, request));
                true
            }
            DiffEvent::Page { .. } | DiffEvent::Failed(_) => false,
        }
    }

    fn why_empty(&self, file: &File) -> Option<Nothing> {
        if file.is_binary {
            Some(Nothing::Binary)
        } else if file.is_withheld {
            let is_loading = self.alone.iter().any(|request| request.path.as_ref() == Some(&file.path));
            Some(Nothing::Withheld { is_loading })
        } else if file.rows.is_empty() {
            Some(if file.status == Status::Renamed { Nothing::OnlyMoved } else { Nothing::Empty })
        } else {
            None
        }
    }

    /// The lines of a row, set as they are painted.
    fn sheet(
        &mut self,
        file: usize,
        rows: &Range<usize>,
        wrap: Option<f32>,
        window: &Window,
        fonts: &Fonts,
    ) -> Option<Rc<Sheet>> {
        let key = (file, rows.start);
        if let Some(known) = self.sheets.get(&key).filter(|known| known.rows == *rows) {
            return Some(known.clone());
        }
        if self.sheets.len() >= MOST_SHEETS {
            self.sheets.clear();
        }
        let changed = self.files.get(file)?;
        let sheet = Sheet::new(&changed.file, changed.colors.as_deref(), rows.clone(), wrap, window, fonts);
        let (_, widest) = self.moved.entry(file).or_default();
        *widest = widest.max(sheet.widest);
        let sheet = Rc::new(sheet);
        self.sheets.insert(key, sheet.clone());
        Some(sheet)
    }
}

impl PullRequestView {
    pub(super) fn load_diff(&mut self, cx: &mut Context<Self>) {
        let commit = self.code.commit.clone();
        let request = Arc::new(DiffRequest { reference: self.reference.clone(), commit, path: None });
        self.code.request = Some(request.clone());
        self.code.alone.clear();
        self.code.state = State::Loading;
        self.code.is_stale = true;
        self.client.send(Command::LoadDiff(request));
        self.rebuild_code(cx);
    }

    /// Reads the changes again, if they were there before.
    pub(super) fn load_diff_again(&mut self, cx: &mut Context<Self>) {
        if !self.code.is_unasked() {
            self.load_diff(cx);
        }
    }

    /// Asks for a file that did not come with the others.
    fn load_file(&mut self, path: &Arc<str>, cx: &mut Context<Self>) {
        let (commit, path) = (self.code.commit.clone(), Some(path.clone()));
        let request = Arc::new(DiffRequest { reference: self.reference.clone(), commit, path });
        self.code.alone.push(request.clone());
        self.client.send(Command::LoadDiff(request));
        self.rebuild_code(cx);
    }

    /// Whether the user has read a file. What they just said counts before the host knows.
    fn has_viewed(&self, path: &Arc<str>) -> bool {
        let said = self.pending.iter().rev().find_map(|pending| match &pending.change.kind {
            Kind::Viewed { path: of, is_viewed } if of == path => Some(*is_viewed),
            _ => None,
        });
        said.unwrap_or_else(|| self.code.viewed.get(path) == Some(&Viewed::Yes))
    }

    fn is_file_open(&self, path: &Arc<str>) -> bool {
        // What the user has read is out of the way.
        self.code.folded.get(path).map_or_else(|| !self.has_viewed(path), |is_folded| !is_folded)
    }

    pub(super) fn code_rows(&self) -> Vec<CodeRow> {
        let code = &self.code;
        let mut threads: FxHashMap<&Arc<str>, Vec<&Arc<Conversation>>> = FxHashMap::default();
        // Their lines are those of all changes together.
        if code.commit.is_none() {
            for item in &self.items {
                if let super::Item::Thread(conversation) = item
                    && let Some(path) = &conversation.thread.path
                {
                    threads.entry(path).or_default().push(conversation);
                }
            }
        }
        let mut rows = Vec::new();
        for (index, Changed { file, .. }) in code.files.iter().enumerate() {
            let is_open = self.is_file_open(&file.path);
            let is_viewed = self.has_viewed(&file.path);
            rows.push(CodeRow::Header { file: index, path: file.path.clone(), is_open, is_viewed });
            if !is_open {
                continue;
            }
            let mut between: FxHashMap<usize, Vec<CodeRow>> = FxHashMap::default();
            for &conversation in threads.get(&file.path).into_iter().flatten() {
                let thread = &conversation.thread;
                let is_open = self.is_toggled(Tab::Code, &thread.id) == thread.is_resolved;
                let talk = CodeRow::Talk { conversation: conversation.clone(), is_open };
                match conversation.place().filter(|_| !thread.is_outdated).and_then(|place| file.row_at(place)) {
                    Some(row) => between.entry(row).or_default().push(talk),
                    // The line is not there any more, but what was said still is.
                    None => rows.push(talk),
                }
            }
            let row_of = |line: Line| file.rows.iter().position(|row| row.line == line && row.line != Line::default());
            for (index, comment) in self.review.comments.iter().enumerate() {
                if comment.path == file.path
                    && let Some(row) = row_of(comment.line)
                {
                    between.entry(row).or_default().push(CodeRow::Waiting { index, comment: comment.clone() });
                }
            }
            if let Some(draft) = code.draft.as_ref().filter(|draft| draft.path == file.path)
                && let Some(row) = row_of(draft.line)
            {
                between.entry(row).or_default().push(CodeRow::Draft);
            }
            match code.why_empty(file) {
                Some(why) => rows.push(CodeRow::Nothing { file: index, why }),
                None => rows.extend(groups(file, index, between)),
            }
        }
        match code.state {
            State::Loading if !code.is_stale => rows.push(CodeRow::More),
            State::Failed(_) => rows.push(CodeRow::Failed),
            State::Done if code.is_truncated => rows.push(CodeRow::Truncated),
            _ => {}
        }
        rows
    }

    pub(super) fn code_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let host = self.detail.as_ref().map_or("the host", |detail| detail.host_name());
        if self.code.files.is_empty() {
            let content = match &self.code.state {
                State::Failed(reason) => {
                    let is_limit = reason.to_lowercase().contains("rate limit");
                    let title = if is_limit {
                        format!("{host} rate limit reached")
                    } else {
                        "Couldn't load the changes".into()
                    };
                    let (reason, retry) = (reason.clone(), self.retry_diff(cx));
                    let open = self.url.clone().map(|url| {
                        let button =
                            parts::button("diff-on-host", Some(Icon::ExternalLink), "Open in browser", Tone::Quiet);
                        parts::live(button, true, move |_, _, cx| cx.open_url(&url)).into_any_element()
                    });
                    header::notice(title.into(), reason, [Some(retry), open].into_iter().flatten().collect())
                }
                State::Done => header::notice("No changes".into(), "There is nothing to compare.".into(), Vec::new()),
                State::Unasked | State::Loading => parts::skeleton(self.width),
            };
            return div()
                .flex()
                .flex_col()
                .size_full()
                .child(self.toolbar(cx))
                .child(div().flex_1().min_h_0().child(content))
                .into_any_element();
        }
        let list = list(self.code.rows.list.clone(), cx.processor(Self::code_row)).size_full();
        let sticky = self.sticky(window, cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.toolbar(cx))
            .child(div().relative().flex_1().min_h_0().overflow_hidden().child(list).children(sticky))
            .into_any_element()
    }

    fn retry_diff(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = parts::button("retry-diff", None, "Try again", Tone::Outline);
        parts::live(button, true, cx.listener(|this, _, _, cx| this.load_diff(cx))).into_any_element()
    }

    /// Above the files: which commits they are from, how many were read, and how they look.
    fn toolbar(&self, cx: &mut Context<Self>) -> Div {
        let fonts = Fonts::get(cx).clone();
        let word = match &self.code.commit {
            Some(commit) => SharedString::new(short(commit)),
            None => "All commits".into(),
        };
        let commits = parts::button("choose-commits", Some(Icon::GitCommit), word, Tone::Outline)
            .when(self.code.commit.is_some(), |button| button.font_family(fonts.code.clone()))
            .child(icon(Icon::ChevronDown, 12., theme().muted));
        let commits =
            parts::live(commits, true, cx.listener(|this, _, window, cx| this.show_popup(Popup::Commits, window, cx)));
        let files = &self.code.files;
        let viewed = files.iter().filter(|changed| self.has_viewed(&changed.file.path)).count();
        let count = (!files.is_empty()).then(|| parts::muted(format!("{viewed} / {} viewed", files.len())));
        let wraps = self.preferences.wraps_lines;
        let wrap = parts::live(
            parts::button("wrap-lines", None, if wraps { "Don't wrap" } else { "Wrap lines" }, Tone::Quiet),
            true,
            cx.listener(move |this, _, _, cx| this.prefer(|preferences| preferences.wraps_lines = !wraps, cx)),
        );
        let is_any_open = files.iter().any(|changed| self.is_file_open(&changed.file.path));
        let fold = if is_any_open { Icon::ChevronsDownUp } else { Icon::ChevronsUpDown };
        let fold = ui::icon_button("fold-files", fold, 24., 14., theme().muted).cursor_pointer().on_click(cx.listener(
            move |this, _, _, cx| {
                let paths = this.code.files.iter().map(|changed| (changed.file.path.clone(), is_any_open));
                this.code.folded = paths.collect();
                this.rebuild_code(cx);
            },
        ));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(8.))
            .h(px(40.))
            .px(px(INSET))
            .border_b_1()
            .border_color(fade(theme().border, 0.6))
            .child(commits)
            .child(div().flex_1())
            .children(count)
            .child(wrap)
            .child(fold)
    }

    /// Keeps the name of a file in sight while its lines move by.
    fn sticky(&mut self, _: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let list = &self.code.rows.list;
        let top = list.logical_scroll_top();
        let rows = self.code.rows.rows.clone();
        let is_header = |row: &CodeRow| matches!(row, CodeRow::Header { .. });
        let header = (0..=top.item_ix.min(rows.len().checked_sub(1)?)).rev().find(|&index| is_header(&rows[index]))?;
        if header == top.item_ix && top.offset_in_item <= px(0.) {
            return None;
        }
        // The next one pushes it away.
        let next = (top.item_ix + 1..rows.len().min(top.item_ix + 4)).find(|&index| is_header(&rows[index]));
        let next = next.and_then(|index| list.bounds_for_item(index));
        let room = next.map_or(HEADER, |next| f32::from(next.top() - list.viewport_bounds().top()));
        let CodeRow::Header { file, is_open, is_viewed, .. } = rows[header] else { return None };
        let header = self.file_header("sticky", file, is_open, is_viewed, cx)?;
        Some(div().absolute().left_0().right_0().top(px((room - HEADER).min(0.))).child(header.shadow_sm()))
    }

    fn code_row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.code.rows.rows.clone();
        let Some(row) = rows.get(index) else { return div().into_any_element() };
        let width = self.width - 2. * (MARGIN + PADDING + 1.);
        let content = match row {
            CodeRow::Header { file, is_open, is_viewed, .. } => {
                let header = self.file_header("file", *file, *is_open, *is_viewed, cx);
                div().when(index > 0, |row| row.pt(px(8.))).children(header)
            }
            CodeRow::Lines { file, rows } => div().children(self.lines(*file, rows, window, cx)),
            CodeRow::Gap { count, .. } => gap(*count),
            CodeRow::Nothing { file, why } => self.nothing(*file, *why, cx),
            CodeRow::Talk { conversation, is_open } => self.line_talk(conversation, *is_open, width, window, cx),
            CodeRow::Waiting { index, comment } => self.waiting(*index, comment, width, window, cx),
            CodeRow::Draft => {
                let field = Field::Line;
                let field = self.field_with_buttons(&field, "Leave a comment", "Add to review", width, window, cx);
                talk_card().children(field)
            }
            CodeRow::More => parts::muted("Loading more files...").p(px(INSET)),
            CodeRow::Failed => {
                let text = "The rest of this diff could not be loaded.".into();
                let retry = vec![self.retry_diff(cx)];
                div().p(px(INSET)).child(parts::alert(true, None, text, retry))
            }
            CodeRow::Truncated => {
                let text = "There are more changes than can be shown here. The rest is on the host.".into();
                div().p(px(INSET)).child(parts::alert(false, None, text, Vec::new()))
            }
        };
        let is_last = index + 1 == rows.len();
        // The list does not count the margins of a row itself.
        div().when(is_last, |row| row.pb(px(56.))).child(content).into_any_element()
    }

    /// The name of a file, which opens and closes it, and whether the user has read it.
    fn file_header(
        &self,
        name: &'static str,
        index: usize,
        is_open: bool,
        is_viewed: bool,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let file = &self.code.files.get(index)?.file;
        let fonts = Fonts::get(cx).clone();
        let (symbol, color) = match file.status {
            Status::Added => (Icon::CirclePlus, theme().success),
            Status::Deleted => (Icon::CircleMinus, theme().error),
            Status::Renamed => (Icon::ArrowRight, theme().link),
            Status::Changed => (Icon::CircleDot, theme().muted),
        };
        let (folder, last) = file.path.rsplit_once('/').map_or(("", &*file.path), |(folder, last)| (folder, last));
        let old = file.old_path.as_ref().map(|old| parts::muted(format!("{old} →")).truncate());
        let path = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(4.))
            .children(old)
            .child(ui::cut_off(last.to_owned()).flex_none().max_w_full().font_weight(FontWeight::MEDIUM))
            .child(ui::cut_off(folder.to_owned()).text_color(theme().muted));
        let can_mark =
            self.code.commit.is_none() && self.detail.as_ref().is_some_and(|detail| &*detail.provider == "github");
        let path_to_mark = file.path.clone();
        let viewed = can_mark.then(|| {
            div()
                .id(SharedString::from(format!("{name}-viewed-{index}")))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(5.))
                .h(px(24.))
                .text_color(theme().muted)
                .cursor_pointer()
                .hover(|style| style.text_color(theme().foreground))
                .child(parts::checkbox(is_viewed))
                .child("Viewed")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    let path = path_to_mark.clone();
                    this.code.folded.remove(&path);
                    this.change(Kind::Viewed { path, is_viewed: !is_viewed }, cx);
                }))
        });
        let has_lines = file.additions + file.deletions > 0;
        let path_to_fold = file.path.clone();
        let chevron = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let header = div()
            .id(SharedString::from(format!("{name}-{index}")))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(HEADER))
            .pl(px(8.))
            .pr(px(12.))
            .bg(theme().code_header)
            .cursor_pointer()
            .child(icon(chevron, 14., theme().muted).flex_none())
            .child(icon(symbol, 14., color).flex_none())
            .child(path)
            .children(has_lines.then(|| parts::lines(file.additions, file.deletions, 11., &fonts)))
            .children(viewed)
            .on_click(cx.listener(move |this, _, _, cx| {
                this.code.folded.insert(path_to_fold.clone(), is_open);
                this.rebuild_code(cx);
            }));
        Some(header)
    }

    fn lines(
        &mut self,
        file: usize,
        rows: &Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let fonts = Fonts::get(cx).clone();
        let wrap = self.preferences.wraps_lines.then_some(self.width);
        let sheet = self.code.sheet(file, rows, wrap, window, &fonts)?;
        let can_comment =
            self.code.commit.is_none() && self.detail.as_ref().is_some_and(|detail| detail.can_comment_on_lines());
        let moved = self.code.moved.get(&file).map_or(0., |(moved, _)| *moved);
        let place = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let row_at = {
            let (place, sheet) = (place.clone(), sheet.clone());
            move |at: Point<Pixels>| {
                let inside = at - place.get().origin;
                sheet.row_at((f32::from(inside.x), f32::from(inside.y)))
            }
        };
        let hover = row_at.clone();
        let height = sheet.height();
        let painted = canvas(
            move |bounds, window, _| {
                place.set(bounds);
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                // The lines may have moved below the pointer, so this asks where it is now.
                let inside = window.mouse_position() - bounds.origin;
                let marked = sheet.row_at((f32::from(inside.x), f32::from(inside.y))).map(|(row, _)| row);
                let marked = marked.filter(|_| can_comment && hitbox.is_hovered(window));
                sheet.paint(bounds, moved, marked, window, cx);
            },
        );
        let lines = div()
            .id(SharedString::from(format!("lines-{file}-{}", rows.start)))
            .h(px(height))
            .child(painted.size_full())
            .on_scroll(cx.listener(move |this, event: &ScrollEvent, _, cx| {
                this.scroll_aside(file, event, cx);
            }))
            .when(can_comment, |lines| {
                lines
                    .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                        this.hover_line(hover(event.position).map(|(row, _)| (file, row)), cx);
                    }))
                    .on_hover(cx.listener(|this, is_inside: &bool, _, cx| {
                        if !is_inside {
                            this.hover_line(None, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if let Some((row, true)) = row_at(event.position()) {
                            this.comment_on(file, row, window, cx);
                        }
                    }))
            });
        Some(lines)
    }

    fn hover_line(&mut self, line: Option<(usize, usize)>, cx: &mut Context<Self>) {
        if self.code.hovered != line {
            self.code.hovered = line;
            cx.notify();
        }
    }

    /// Moves the code of a file to the side. The list takes what goes up or down.
    fn scroll_aside(&mut self, file: usize, event: &ScrollEvent, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(px(super::sheet::LINE));
        let aside = if event.modifiers.shift && delta.x == px(0.) { delta.y } else { delta.x };
        if aside == px(0.) || (aside.abs() < delta.y.abs() && !event.modifiers.shift) || self.preferences.wraps_lines {
            return;
        }
        if let Some((moved, widest)) = self.code.moved.get_mut(&file) {
            *moved = (*moved - f32::from(aside)).clamp(0., (*widest - self.width).max(0.));
            cx.notify();
        }
        cx.stop_propagation();
    }

    /// Begins a comment about a line. What is written already moves there.
    fn comment_on(&mut self, file: usize, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Changed { file, .. }) = self.code.files.get(file) else { return };
        let Some(line) = file.rows.get(row).map(|row| row.line) else { return };
        self.code.draft = Some(Draft { path: file.path.clone(), old_path: file.old_path.clone(), line });
        self.open_field(Field::Line, "", window, cx);
    }

    fn nothing(&self, file: usize, why: Nothing, cx: &mut Context<Self>) -> Div {
        let text = match why {
            Nothing::Binary => "This is not a text file.",
            Nothing::Withheld { .. } => "The changes are too large to show with the others.",
            Nothing::OnlyMoved => "It only has another name.",
            Nothing::Empty => "There are no lines in it.",
        };
        let load = match why {
            Nothing::Withheld { is_loading } => self.code.files.get(file).map(|changed| {
                let path = changed.file.path.clone();
                let word = if is_loading { "Loading..." } else { "Load changes" };
                let button = parts::button(SharedString::from(format!("load-{path}")), None, word, Tone::Outline);
                parts::live(button, !is_loading, cx.listener(move |this, _, _, cx| this.load_file(&path, cx)))
            }),
            _ => None,
        };
        let text = parts::muted(text);
        div().flex().items_center().gap(px(12.)).px(px(INSET)).py(px(12.)).bg(theme().code).child(text).children(load)
    }

    /// A conversation below the line that it is about.
    fn line_talk(
        &mut self,
        conversation: &Arc<Conversation>,
        is_open: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (thread, root) = (&conversation.thread, &conversation.root);
        let (symbol, color) =
            if thread.is_resolved { (Icon::CircleCheck, theme().success) } else { (Icon::Circle, theme().muted) };
        let id = thread.id.clone();
        let chevron = if is_open { Icon::ChevronDown } else { Icon::ChevronRight };
        let fold = ui::icon_button(SharedString::from(format!("fold-{id}")), chevron, 24., 14., theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Code, &id, cx)));
        let note = thread.is_outdated.then(|| parts::badge("Outdated", theme().muted));
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .child(icon(symbol, 14., color).flex_none())
            .child(self.byline(root))
            .children(note)
            .when(is_open, |head| {
                head.child(self.comment_tools(root, Some(conversation), cx))
                    .children(self.resolve_button(conversation, cx))
            })
            .child(fold);
        if !is_open {
            return talk_card().child(head);
        }
        let text = self.comment_text(root, width, window, cx);
        let replies = self.replies(conversation, width, window, cx);
        let reply = self.reply_tools(conversation, width, window, cx);
        let card = div().flex().flex_col().gap(px(12.)).child(head).children(text).children(replies).children(reply);
        talk_card().child(card)
    }

    fn waiting(
        &mut self,
        index: usize,
        comment: &LineComment,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = self.text(&comment.body, width, window, cx).map(crate::canvas::CanvasElement::new);
        let discard = ui::icon_button(("discard", index), Icon::Trash, 24., 14., theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if index < this.review.comments.len() {
                    this.review.comments.remove(index);
                    this.rebuild(cx);
                }
            }));
        let note = parts::muted("Pending. Sent when you submit the review").flex_1();
        talk_card().border_dashed().child(div().flex().items_center().child(note).child(discard)).children(text)
    }
}

/// What lies between the lines of a file.
fn talk_card() -> Div {
    div()
        .mx(px(MARGIN))
        .my(px(8.))
        .p(px(PADDING))
        .rounded(px(theme().round(12.)))
        .border_1()
        .border_color(fade(theme().border, 0.7))
        .bg(theme().background)
}

/// Stands for lines that did not change.
fn gap(count: u32) -> Div {
    let text = match count {
        0 => "Unmodified lines".into(),
        count => parts::counted(count as usize, "unmodified line"),
    };
    div()
        .flex()
        .items_center()
        .h(px(GAP))
        .px(px(INSET))
        .bg(theme().well)
        .text_size(px(11.))
        .text_color(theme().muted)
        .child(text)
}

#[cfg(test)]
mod tests {
    use r3code_core::pull_request::diff::files;

    use super::*;

    fn file(count: usize) -> File {
        let lines = "+a\n".repeat(count);
        let patch = format!("diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -5,0 +5,{count} @@\n{lines}");
        files(&patch).remove(0)
    }

    fn ranges(rows: &[CodeRow]) -> Vec<Range<usize>> {
        let lines = rows.iter().filter_map(|row| match row {
            CodeRow::Lines { rows, .. } => Some(rows.clone()),
            _ => None,
        });
        lines.collect()
    }

    #[test]
    fn many_lines_are_set_in_groups() {
        let file = file(150);
        let first = file.rows.iter().position(|row| row.kind == RowKind::Added).unwrap();
        let rows = groups(&file, 0, FxHashMap::default());
        assert_eq!(ranges(&rows), [first..first + 60, first + 60..first + 120, first + 120..first + 150]);
    }

    #[test]
    fn conversations_stand_below_their_line() {
        let file = file(3);
        let first = file.rows.iter().position(|row| row.kind == RowKind::Added).unwrap();
        let rows = groups(&file, 0, FxHashMap::from_iter([(first + 1, vec![CodeRow::Draft])]));
        let after = rows.iter().position(|row| *row == CodeRow::Draft).unwrap();
        assert_eq!(rows[after - 1], CodeRow::Lines { file: 0, rows: first..first + 2 });
        assert_eq!(rows[after + 1], CodeRow::Lines { file: 0, rows: first + 2..first + 3 });
    }

    #[test]
    fn the_last_line_can_have_a_conversation() {
        let file = file(1);
        let last = file.rows.len() - 1;
        let rows = groups(&file, 0, FxHashMap::from_iter([(last, vec![CodeRow::Draft])]));
        assert_eq!(rows.last(), Some(&CodeRow::Draft));
    }
}
