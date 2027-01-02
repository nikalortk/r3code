//! The third tab: what changed in each file, with the conversations about its lines.

use std::{cell::Cell, ops::Range, rc::Rc, sync::Arc};

use gpui::{
    AnyElement, Bounds, ClickEvent, Context, Div, HitboxBehavior, InteractiveElement, IntoElement, ListOffset,
    MouseMoveEvent, ParentElement, Pixels, Point, ScrollEvent, SharedString, Stateful, StatefulInteractiveElement,
    Styled, Window, canvas, div, list, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Command, DiffEvent, DiffRequest},
    pull_request::{
        change::{Kind, LineComment},
        conversation::Conversation,
        diff::{Colors, File, Line, Place, RowKind, Shown, Status},
        kind::is_test,
        model::{Side, Viewed, ViewedFile},
        status::readable_failure,
        tree,
    },
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::{
    PullRequestView, Row, Rows, Tab,
    fields::Field,
    header,
    parts::{self, AVATAR, INSET, Tone},
    people, scrollbar,
    sheet::{Setting, Sheet, Spot},
};
use crate::{
    assets::{Icon, icon},
    theme::{Fonts, cover, fade, theme},
    ui,
};

/// Lines are painted in groups of at most this many, so that only those on the screen are set.
const GROUP: usize = 60;
/// Far more than fit on a screen.
const MOST_SHEETS: usize = 128;
const HEADER: f32 = 32.;
const GAP: f32 = 24.;
/// Around and inside of a conversation, with the lines around it.
pub(super) const TALK_EDGES: f32 = 2. * (MARGIN + PADDING + 1.);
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
    /// Conversations about the line above that are over. They wait behind their authors' pictures.
    Resolved {
        conversations: Vec<Arc<Conversation>>,
        is_open: bool,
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

/// How the changes are shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Look {
    /// Whether both versions of a file stand next to each other.
    is_split: bool,
    /// Whether changes that only move spaces are left out.
    hides_spaces: bool,
}

pub(super) struct Changed {
    /// As the host sent it.
    raw: Arc<File>,
    /// What shows of it.
    pub(super) file: Arc<File>,
    /// For each row the one that it is in `raw`, if they differ.
    from: Option<Vec<usize>>,
    /// The colors of `raw`, which come later than the file.
    raw_colors: Option<Arc<Colors>>,
    colors: Option<Arc<Colors>>,
    lines: Rc<[Shown]>,
    pub(super) is_test: bool,
}

impl Changed {
    fn new(raw: Arc<File>, look: Look) -> Self {
        let is_test = is_test(&raw.path);
        let file = raw.clone();
        let mut changed = Self { raw, file, from: None, raw_colors: None, colors: None, lines: Rc::new([]), is_test };
        changed.arrange(look);
        changed
    }

    fn arrange(&mut self, look: Look) {
        (self.file, self.from) = if look.hides_spaces {
            let (file, from) = self.raw.without_spaces();
            (file.into(), Some(from))
        } else {
            (self.raw.clone(), None)
        };
        self.lines = self.file.shown(look.is_split).into();
        self.color();
    }

    fn color(&mut self) {
        self.colors = match (&self.raw_colors, &self.from) {
            (Some(colors), Some(from)) => {
                let moved = from.iter().map(|&row| colors.get(row).cloned().unwrap_or_default());
                Some(Arc::new(moved.collect()))
            }
            (colors, _) => colors.clone(),
        };
    }

    /// The row about the same line, even if what changed in it is left out now.
    fn row_of(&self, line: Line) -> Option<usize> {
        let place = match line {
            Line { new: Some(line), .. } => Place { side: Side::Right, line },
            Line { old: Some(line), .. } => Place { side: Side::Left, line },
            _ => return None,
        };
        self.file.row_at(place)
    }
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
    pub(super) files: Vec<Changed>,
    look: Look,
    viewed: FxHashMap<Arc<str>, Viewed>,
    /// Files that the user opened or closed.
    folded: FxHashMap<Arc<str>, bool>,
    /// Conversations whose other replies are on their way.
    pub awaited_replies: FxHashSet<Arc<str>>,
    pub draft: Option<Draft>,
    /// The conversation to go to as soon as its file is there.
    goal: Option<Arc<str>>,
    /// A file that shows even if it is a test and those are hidden.
    revealed: Option<Arc<str>>,
    /// Conversations that were open once, or that the user asked for. They stay when they are resolved.
    shown_talks: FxHashSet<Arc<str>>,
    /// Whether the user wants to see the conversations that have no place in the changes.
    pub(super) shows_orphans: bool,
    /// The conversations that have no place in the changes.
    pub(super) orphans: Rc<[Arc<Conversation>]>,
    pub(super) tree: Rc<[tree::Row]>,
    /// How many commits there are to choose from, before the user asks for more.
    pub(super) listed_commits: usize,
    /// Folders of the tree that the user has closed.
    pub(super) closed_folders: FxHashSet<Arc<str>>,
    /// Where the pointer took hold of the tree's edge, and how wide the tree was then.
    pub(super) held_edge: Option<(f32, f32)>,
    /// The file that the user marked last.
    last_marked: Option<Arc<str>>,
    sheets: FxHashMap<(usize, usize), Rc<Sheet>>,
    /// How far the code of a file is scrolled to the side, and how wide it is.
    moved: FxHashMap<usize, (f32, f32)>,
    /// The line that the pointer moved to last.
    hovered: Option<(usize, Spot)>,
}

/// Divides the lines of a file where something stands between them.
fn groups(changed: &Changed, index: usize, mut between: FxHashMap<usize, Vec<CodeRow>>) -> Vec<CodeRow> {
    let mut rows = Vec::new();
    let mut start = 0;
    let close = |rows: &mut Vec<CodeRow>, range: Range<usize>| {
        if !range.is_empty() {
            rows.push(CodeRow::Lines { file: index, rows: range });
        }
    };
    for (at, &line) in changed.lines.iter().enumerate() {
        if let Shown::Whole(row) = line
            && let RowKind::Gap(count) = changed.file.rows[row].kind
        {
            close(&mut rows, start..at);
            rows.push(CodeRow::Gap { file: index, row, count });
            start = at + 1;
            continue;
        }
        let below: Vec<_> = line.rows().filter_map(|row| between.remove(&row)).flatten().collect();
        if !below.is_empty() || at + 1 - start == GROUP {
            close(&mut rows, start..at + 1);
            start = at + 1;
            rows.extend(below);
        }
    }
    close(&mut rows, start..changed.lines.len());
    rows
}

impl Code {
    pub fn new(is_split: bool) -> Self {
        Self {
            look: Look { is_split, hides_spaces: false },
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
            goal: None,
            revealed: None,
            shown_talks: FxHashSet::default(),
            shows_orphans: false,
            orphans: Rc::new([]),
            tree: Rc::new([]),
            listed_commits: header::COMMIT_PAGE,
            closed_folders: FxHashSet::default(),
            held_edge: None,
            last_marked: None,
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

    /// Forgets that a test was wanted although tests are hidden.
    pub fn show_tests_again(&mut self) {
        self.revealed = None;
    }

    pub fn hides_spaces(&self) -> bool {
        self.look.hides_spaces
    }

    pub fn is_done(&self) -> bool {
        self.state == State::Done
    }

    fn arrange(&mut self, look: Look) {
        if self.look != look {
            self.look = look;
            self.files.iter_mut().for_each(|changed| changed.arrange(look));
            self.forget_lines();
        }
    }

    /// Lets both versions of a file stand next to each other, or no longer.
    pub fn split(&mut self, is_split: bool) {
        self.arrange(Look { is_split, ..self.look });
    }

    /// Goes to a conversation as soon as its file is there.
    pub fn seek(&mut self, goal: Arc<str>, items: &[super::Item]) {
        self.revealed = items.iter().find_map(|item| match item {
            super::Item::Thread(talk) if talk.thread.id == goal => talk.thread.path.clone(),
            _ => None,
        });
        if let Some(path) = &self.revealed {
            self.folded.insert(path.clone(), false);
        }
        self.shown_talks.insert(goal.clone());
        self.goal = Some(goal);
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
                let look = self.look;
                self.files.extend(page.files.into_iter().map(|file| Changed::new(file, look)));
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
                        self.files[place] = Changed::new(file, self.look);
                        self.sheets.retain(|(of, _), _| *of != place);
                    }
                }
                true
            }
            DiffEvent::Colors { file, colors } => {
                if let Some(place) = self.files.iter().position(|known| Arc::ptr_eq(&known.raw, &file)) {
                    self.files[place].raw_colors = Some(colors);
                    self.files[place].color();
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
        setting: Setting,
        window: &Window,
        fonts: &Fonts,
    ) -> Option<Rc<Sheet>> {
        let key = (file, rows.start);
        if let Some(known) = self.sheets.get(&key).filter(|known| known.shown == *rows) {
            return Some(known.clone());
        }
        if self.sheets.len() >= MOST_SHEETS {
            self.sheets.clear();
        }
        let changed = self.files.get(file)?;
        let sheet = Sheet::new(
            &changed.file,
            changed.colors.as_deref(),
            (&changed.lines, rows.clone()),
            setting,
            window,
            fonts,
        );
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
    pub(super) fn has_viewed(&self, path: &Arc<str>) -> bool {
        let said = self.pending.iter().rev().find_map(|pending| match &pending.change.kind {
            Kind::Viewed { path: of, is_viewed } if of == path => Some(*is_viewed),
            _ => None,
        });
        said.unwrap_or_else(|| self.code.viewed.get(path) == Some(&Viewed::Yes))
    }

    /// Whether a file changed after the user has read it.
    fn is_outdated(&self, path: &Arc<str>) -> bool {
        let is_known = self.code.viewed.get(path) == Some(&Viewed::Outdated);
        let is_said =
            |pending: &super::Pending| matches!(&pending.change.kind, Kind::Viewed { path: of, .. } if of == path);
        is_known && !self.pending.iter().any(is_said)
    }

    /// Whether a file shows. Tests can be hidden.
    pub(super) fn is_listed(&self, changed: &Changed) -> bool {
        !(self.preferences.hides_tests && changed.is_test) || self.code.revealed.as_ref() == Some(&changed.file.path)
    }

    /// The conversation's line in the changes of its file, if it is among them.
    fn place_in(changed: &Changed, conversation: &Conversation) -> Option<usize> {
        let place = conversation.place().filter(|_| !conversation.thread.is_outdated)?;
        changed.file.row_at(place)
    }

    /// Conversations that have no place in what shows.
    pub(super) fn orphans(&self) -> Vec<Arc<Conversation>> {
        let files: FxHashMap<&Arc<str>, &Changed> =
            self.code.files.iter().filter(|changed| self.is_listed(changed)).map(|one| (&one.file.path, one)).collect();
        let is_placed = |talk: &Conversation| {
            let changed = talk.thread.path.as_ref().and_then(|path| files.get(path));
            // The lines of a conversation are those of all changes together.
            self.code.commit.is_none() && changed.is_some_and(|changed| Self::place_in(changed, talk).is_some())
        };
        let talks = self.items.iter().filter_map(|item| match item {
            super::Item::Thread(talk) => Some(talk),
            super::Item::Comment(_) => None,
        });
        talks.filter(|talk| !is_placed(talk)).cloned().collect()
    }

    /// Remembers which conversations were open, so that they don't vanish when they are resolved.
    pub(super) fn keep_talks_shown(&mut self) {
        for item in &self.items {
            if let super::Item::Thread(talk) = item
                && !talk.thread.is_resolved
                && !self.code.shown_talks.contains(&talk.thread.id)
            {
                self.code.shown_talks.insert(talk.thread.id.clone());
            }
        }
    }

    pub(super) fn hide_spaces(&mut self, hides_spaces: bool, cx: &mut Context<Self>) {
        let file = self.file_at_top();
        self.code.arrange(Look { hides_spaces, ..self.code.look });
        self.code.draft = None;
        self.rebuild_code(cx);
        self.scroll_to_file(file.as_ref());
    }

    /// The file whose lines are at the top of the page.
    pub(super) fn file_at_top(&self) -> Option<Arc<str>> {
        let rows = &self.code.rows;
        let top = rows.list.logical_scroll_top();
        if top.item_ix == 0 && top.offset_in_item <= px(0.) {
            return None;
        }
        rows.rows.iter().take(top.item_ix + 1).rev().find_map(|row| match row {
            CodeRow::Header { path, .. } => Some(path.clone()),
            _ => None,
        })
    }

    pub(super) fn scroll_to_file(&self, path: Option<&Arc<str>>) {
        let Some(path) = path else { return };
        let is_it = |row: &CodeRow| matches!(row, CodeRow::Header { path: of, .. } if of == path);
        if let Some(index) = self.code.rows.rows.iter().position(is_it) {
            self.code.rows.list.scroll_to(ListOffset { item_ix: index, offset_in_item: px(0.) });
        }
    }

    pub(super) fn is_file_open(&self, path: &Arc<str>) -> bool {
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
        for (index, changed) in code.files.iter().enumerate() {
            if !self.is_listed(changed) {
                continue;
            }
            let file = &changed.file;
            let is_open = self.is_file_open(&file.path);
            let is_viewed = self.has_viewed(&file.path);
            rows.push(CodeRow::Header { file: index, path: file.path.clone(), is_open, is_viewed });
            if !is_open {
                continue;
            }
            let mut between: FxHashMap<usize, Vec<CodeRow>> = FxHashMap::default();
            let mut talks: FxHashMap<usize, Vec<&Arc<Conversation>>> = FxHashMap::default();
            for &conversation in threads.get(&file.path).into_iter().flatten() {
                if let Some(row) = Self::place_in(changed, conversation) {
                    talks.entry(row).or_default().push(conversation);
                }
            }
            for (row, talks) in talks {
                between.entry(row).or_default().extend(self.talks_on_line(&talks));
            }
            for (index, comment) in self.review.comments.iter().enumerate() {
                if comment.path == file.path
                    && let Some(row) = changed.row_of(comment.line)
                {
                    between.entry(row).or_default().push(CodeRow::Waiting { index, comment: comment.clone() });
                }
            }
            if let Some(draft) = code.draft.as_ref().filter(|draft| draft.path == file.path)
                && let Some(row) = changed.row_of(draft.line)
            {
                between.entry(row).or_default().push(CodeRow::Draft);
            }
            match code.why_empty(file) {
                Some(why) => rows.push(CodeRow::Nothing { file: index, why }),
                None => rows.extend(groups(changed, index, between)),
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

    /// The conversations about one line. Those that are over only show when the user wants to see them.
    fn talks_on_line(&self, talks: &[&Arc<Conversation>]) -> Vec<CodeRow> {
        let is_shown = |talk: &Arc<Conversation>| self.code.shown_talks.contains(&talk.thread.id);
        let over: Vec<_> = talks.iter().filter(|talk| talk.thread.is_resolved).map(|&talk| talk.clone()).collect();
        let is_open = over.iter().all(is_shown);
        let over = (!over.is_empty()).then_some(CodeRow::Resolved { conversations: over, is_open });
        let shown = talks.iter().filter(|talk| !talk.thread.is_resolved || is_shown(talk));
        let shown = shown.map(|&talk| CodeRow::Talk {
            conversation: talk.clone(),
            is_open: !self.is_toggled(Tab::Code, &talk.thread.id),
        });
        over.into_iter().chain(shown).collect()
    }

    /// Scrolls to the conversation that the user wants to see, once it is there.
    pub(super) fn go_to_goal(&mut self) {
        let Some(goal) = self.code.goal.clone() else { return };
        let is_goal =
            |row: &CodeRow| matches!(row, CodeRow::Talk { conversation, .. } if conversation.thread.id == goal);
        if let Some(index) = self.code.rows.rows.iter().position(is_goal) {
            self.code.goal = None;
            // The name of the file stays above it.
            self.code.rows.list.scroll_to(ListOffset { item_ix: index, offset_in_item: px(-HEADER) });
        } else if self.code.is_done() {
            self.code.goal = None;
            self.code.shows_orphans = true;
        }
    }

    /// How much room the changes have next to the tree.
    pub(super) fn code_width(&self) -> f32 {
        self.width - self.tree_width()
    }

    pub(super) fn code_page(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let host = self.detail.as_ref().map_or("the host", |detail| detail.host_name());
        let is_hidden = !self.code.files.iter().any(|changed| self.is_listed(changed));
        if is_hidden {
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
                State::Done if !self.code.files.is_empty() => self.only_tests(cx),
                State::Done => {
                    let what = if self.code.commit.is_some() { "commit" } else { "pull request" };
                    parts::muted(format!("This {what} has no file changes."))
                        .px(px(INSET))
                        .py(px(20.))
                        .text_size(px(14.))
                }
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
        let sticky = self.sticky(cx);
        let scrollbar = scrollbar::scrollbar(self.code.rows.list.clone(), self.code_heights());
        let changes = div().relative().flex_1().min_w_0().h_full().overflow_hidden();
        let changes = changes.child(list).children(sticky).child(scrollbar);
        let orphans = self.orphans_section(window, cx);
        let tree = self.file_tree(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.toolbar(cx))
            .children(orphans)
            .child(div().flex().flex_1().min_h_0().child(changes).children(tree))
            .into_any_element()
    }

    /// About how tall each row is, for the scrollbar.
    fn code_heights(&self) -> scrollbar::Heights {
        let rows = &self.code.rows.rows;
        scrollbar::heights(&self.code.rows.list, |index| match &rows[index] {
            CodeRow::Header { .. } => HEADER,
            CodeRow::Lines { rows, .. } => rows.len() as f32 * super::sheet::LINE,
            CodeRow::Resolved { .. } => 0.,
            CodeRow::Gap { .. } => GAP,
            _ => 120.,
        })
    }

    /// Scrolls to a file, and opens it.
    pub(super) fn go_to_file(&mut self, path: &Arc<str>, cx: &mut Context<Self>) {
        self.code.folded.insert(path.clone(), false);
        self.rebuild_code(cx);
        self.scroll_to_file(Some(path));
        cx.notify();
    }

    pub(super) fn fold_files(&mut self, is_folded: bool, cx: &mut Context<Self>) {
        self.code.folded = self.code.files.iter().map(|changed| (changed.file.path.clone(), is_folded)).collect();
        self.rebuild_code(cx);
    }

    fn retry_diff(&self, cx: &mut Context<Self>) -> AnyElement {
        let button = parts::button("retry-diff", None, "Try again", Tone::Outline);
        parts::live(button, true, cx.listener(|this, _, _, cx| this.load_diff(cx))).into_any_element()
    }

    /// Keeps the name of a file in sight while its lines move by.
    fn sticky(&mut self, cx: &mut Context<Self>) -> Option<Div> {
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
        let width = self.code_width() - TALK_EDGES;
        let content = match row {
            CodeRow::Header { file, is_open, is_viewed, .. } => {
                let header = self.file_header("file", *file, *is_open, *is_viewed, cx);
                // Each file leaves some space below it.
                let is_after_lines =
                    index.checked_sub(1).is_some_and(|above| !matches!(rows[above], CodeRow::Header { .. }));
                div().when(is_after_lines, |row| row.pt(px(8.))).children(header)
            }
            CodeRow::Lines { file, rows } => div().children(self.lines(*file, rows, window, cx)),
            CodeRow::Resolved { conversations, is_open } => self.resolved(conversations, *is_open, cx),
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
        name_id: &'static str,
        index: usize,
        is_open: bool,
        is_viewed: bool,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let file = &self.code.files.get(index)?.file;
        let fonts = Fonts::get(cx).clone();
        let (symbol, color) = match file.status {
            Status::Added => (Icon::ChangeAdded, theme().success),
            Status::Deleted => (Icon::ChangeDeleted, theme().error),
            Status::Renamed => (Icon::ChangeMoved, theme().link),
            Status::Changed => (Icon::ChangeModified, theme().link),
        };
        // The end of a path says more than its start.
        let name = |path: &Arc<str>| div().min_w_0().text_ellipsis_start().child(ui::shared(path));
        let old = file.old_path.as_ref().map(|old| {
            let arrow = icon(Icon::ArrowRight, 14., theme().foreground).flex_none();
            [name(old).opacity(0.7).into_any_element(), arrow.into_any_element()]
        });
        let old = old.into_iter().flatten();
        let path = div().flex().flex_1().min_w_0().items_center().gap(px(8.)).children(old).child(name(&file.path));
        let can_mark =
            self.code.commit.is_none() && self.detail.as_ref().is_some_and(|detail| &*detail.provider == "github");
        let viewed =
            can_mark.then(|| self.viewed_switch(format!("{name_id}-viewed-{index}").into(), &file.path, is_viewed, cx));
        let path_to_fold = file.path.clone();
        let chevron = div().flex().flex_none().items_center().justify_center().size(px(20.)).mr(px(4.));
        let chevron =
            chevron.child(icon(if is_open { Icon::ChevronDown } else { Icon::ChevronRight }, 16., theme().muted));
        let edge = div().absolute().left_0().top_0().bottom_0().w(px(3.));
        let group = SharedString::from(format!("{name_id}-file-{index}"));
        let header = div()
            .id(SharedString::from(format!("{name_id}-{index}")))
            .group(group.clone())
            .relative()
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(HEADER))
            .pl(px(8.))
            .pr(px(12.))
            .bg(cover(theme().background, theme().code))
            .cursor_pointer()
            .child(edge.group_hover(group, |edge| edge.bg(fade(theme().foreground, 0.24))))
            .child(chevron)
            .child(icon(symbol, 16., color).flex_none().ml(px(-8.)))
            .child(path)
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(12.))
                    .child(parts::lines(file.additions, file.deletions, 11., &fonts))
                    .children(viewed),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.code.folded.insert(path_to_fold.clone(), is_open);
                this.rebuild_code(cx);
            }));
        Some(header)
    }

    /// Says whether the user has read a file, and lets them say so.
    fn viewed_switch(
        &self,
        id: SharedString,
        path: &Arc<str>,
        is_viewed: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let is_outdated = self.is_outdated(path);
        let marked = path.clone();
        let word = div().when(is_outdated, |word| word.text_color(theme().warning_icon));
        let switch = div()
            .id(id)
            .flex()
            .flex_none()
            .items_center()
            .gap(px(6.))
            .w(px(72.))
            .h_full()
            .text_size(px(11.))
            .text_color(theme().muted)
            .cursor_pointer()
            .child(parts::checkbox(is_viewed))
            .child(word.child(if is_outdated { "Changed" } else { "Viewed" }))
            .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                cx.stop_propagation();
                this.mark_viewed(&marked, !is_viewed, event.modifiers().shift, cx);
            }));
        if is_outdated {
            ui::tipped(switch, "This file has been pushed to since you marked it viewed.")
        } else {
            switch
        }
    }

    /// Marks a file as read. With `is_range`, all files between it and the last one that was marked, too.
    fn mark_viewed(&mut self, path: &Arc<str>, is_viewed: bool, is_range: bool, cx: &mut Context<Self>) {
        let paths: Vec<Arc<str>> =
            self.code.files.iter().filter(|one| self.is_listed(one)).map(|one| one.file.path.clone()).collect();
        let place = |of: &Arc<str>| paths.iter().position(|path| path == of);
        let Some(at) = place(path) else { return };
        let other = self.code.last_marked.as_ref().filter(|_| is_range).and_then(place).unwrap_or(at);
        for path in &paths[at.min(other)..=at.max(other)] {
            self.code.folded.remove(path);
            if self.has_viewed(path) != is_viewed {
                self.change(Kind::Viewed { path: path.clone(), is_viewed }, cx);
            }
        }
        self.code.last_marked = Some(path.clone());
    }

    fn lines(
        &mut self,
        file: usize,
        rows: &Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let fonts = Fonts::get(cx).clone();
        let setting = Setting { width: self.code_width(), wraps: self.preferences.wraps_lines };
        let sheet = self.code.sheet(file, rows, setting, window, &fonts)?;
        let can_comment =
            self.code.commit.is_none() && self.detail.as_ref().is_some_and(|detail| detail.can_comment_on_lines());
        let moved = self.code.moved.get(&file).map_or(0., |(moved, _)| *moved);
        let place = Rc::new(Cell::new(Bounds::<Pixels>::default()));
        let spot_at = {
            let (place, sheet) = (place.clone(), sheet.clone());
            move |at: Point<Pixels>| {
                let inside = at - place.get().origin;
                sheet.spot((f32::from(inside.x), f32::from(inside.y)))
            }
        };
        let hover = spot_at.clone();
        let height = sheet.height();
        let painted = canvas(
            move |bounds, window, _| {
                place.set(bounds);
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |bounds, hitbox, window, cx| {
                // The lines may have moved below the pointer, so this asks where it is now.
                let inside = window.mouse_position() - bounds.origin;
                let marked = sheet.spot((f32::from(inside.x), f32::from(inside.y)));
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
                        this.hover_line(hover(event.position).map(|spot| (file, spot)), cx);
                    }))
                    .on_hover(cx.listener(|this, is_inside: &bool, _, cx| {
                        if !is_inside {
                            this.hover_line(None, cx);
                        }
                    }))
                    .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                        if let Some(spot) = spot_at(event.position()).filter(|spot| spot.is_on_number) {
                            this.comment_on(file, spot.row, window, cx);
                        }
                    }))
            });
        Some(lines)
    }

    fn hover_line(&mut self, line: Option<(usize, Spot)>, cx: &mut Context<Self>) {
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
        let is_split = self
            .code
            .files
            .get(file)
            .is_some_and(|changed| changed.lines.iter().any(|line| matches!(line, Shown::Halves(..))));
        let room = if is_split { self.code_width() / 2. } else { self.code_width() };
        if let Some((moved, widest)) = self.code.moved.get_mut(&file) {
            *moved = (*moved - f32::from(aside)).clamp(0., (*widest - room).max(0.));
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
            Nothing::Withheld { .. } => "Diff too large to display.",
            Nothing::OnlyMoved => "File renamed without changes.",
            Nothing::Binary | Nothing::Empty => "No text diff for this file.",
        };
        let load = match why {
            Nothing::Withheld { is_loading } => self.code.files.get(file).map(|changed| {
                let path = changed.file.path.clone();
                let word = if is_loading { "Loading..." } else { "Load diff" };
                let button = parts::button(SharedString::from(format!("load-{path}")), None, word, Tone::Warning);
                parts::live(button, !is_loading, cx.listener(move |this, _, _, cx| this.load_file(&path, cx)))
            }),
            _ => None,
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .bg(cover(theme().code, fade(theme().warning, 0.08)))
            .text_color(theme().warning_icon)
            .child(icon(Icon::TriangleAlert, 14., theme().warning).flex_none())
            .child(text)
            .children(load)
    }

    /// The pictures of those who talked about the line above, at its right end.
    fn resolved(&self, conversations: &[Arc<Conversation>], is_open: bool, cx: &mut Context<Self>) -> Div {
        let word = match conversations.len() {
            1 => "Resolved conversation".into(),
            count => SharedString::from(format!("{count} resolved conversations")),
        };
        let said = conversations.iter().flat_map(|talk| std::iter::once(&talk.root).chain(&talk.replies));
        let authors = people::different(said.map(|comment| comment.author.as_ref()));
        let ring = |picture: Div, index: usize| {
            let ring = div().flex_none().p(px(1.)).rounded(px(theme().circle(AVATAR + 2.))).bg(theme().background);
            ring.when(index > 0, |ring| ring.ml(px(-6.))).child(picture)
        };
        let pictures: Vec<Div> = match &authors[..] {
            [] => vec![ring(self.avatar(None, AVATAR, false, cx), 0)],
            authors => {
                let some = authors.iter().take(3).enumerate();
                some.map(|(index, author)| ring(self.avatar(Some(author), AVATAR, false, cx), index)).collect()
            }
        };
        let ids: Vec<Arc<str>> = conversations.iter().map(|talk| talk.thread.id.clone()).collect();
        let Some(first) = ids.first() else { return div() };
        let button = div()
            .id(SharedString::from(format!("resolved-{first}")))
            .absolute()
            .right(px(12.))
            .top(px(-super::sheet::LINE))
            .flex()
            .items_center()
            .h(px(super::sheet::LINE))
            .occlude()
            .cursor_pointer()
            .children(pictures)
            .on_click(cx.listener(move |this, _, _, cx| {
                for id in &ids {
                    if is_open {
                        this.code.shown_talks.remove(id);
                    } else {
                        this.code.shown_talks.insert(id.clone());
                    }
                }
                this.rebuild_code(cx);
            }));
        div().relative().h(px(0.)).child(ui::tipped(button, word))
    }

    /// A conversation below the line that it is about.
    pub(super) fn line_talk(
        &mut self,
        conversation: &Arc<Conversation>,
        is_open: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let (thread, root) = (&conversation.thread, &conversation.root);
        let (symbol, color, state) = if thread.is_resolved {
            (Icon::CircleCheck, theme().success, "Resolved")
        } else {
            (Icon::Circle, theme().muted, "Open")
        };
        let count = 1 + conversation.replies.len() + conversation.missing;
        let id = thread.id.clone();
        let fold = div()
            .id(SharedString::from(format!("fold-{id}")))
            .flex_none()
            .cursor_pointer()
            .hover(|style| style.text_color(theme().foreground))
            .child(SharedString::from(format!("{state} · {}", parts::counted(count, "comment"))))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(Tab::Code, &id, cx)));
        let head = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .text_color(theme().muted)
            .child(icon(symbol, 14., color).flex_none())
            .child(fold)
            .children(thread.is_outdated.then(|| div().flex_none().child("Outdated")))
            .child(div().flex_1())
            .children(self.fix_button(root, Some(conversation), cx))
            .children(self.chat_button(root, Some(conversation), false, cx))
            .children(self.resolve_button(conversation, cx));
        if !is_open {
            return talk_card().py(px(4.)).child(head);
        }
        let mut said = Vec::new();
        for comment in std::iter::once(root).chain(&conversation.replies) {
            let by = div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(self.person(format!("author-{}", comment.id), comment.author.as_ref(), cx))
                .child(self.time(comment, 12., cx))
                .child(div().flex_1())
                .children(self.reaction_bar(Some(&comment.id), cx));
            let text = self.comment_text(comment, false, width, window, cx);
            said.push(div().child(by).children(text.map(|text| div().mt(px(4.)).child(text))));
        }
        let more = self.load_more_replies(conversation, cx);
        let reply = self.reply(conversation, width, window, cx);
        talk_card()
            .child(head)
            .child(div().flex().flex_col().gap(px(12.)).mt(px(8.)).children(said))
            .children(more.map(|more| more.mt(px(8.))))
            .children(reply.map(|reply| div().mt(px(8.)).child(reply)))
    }

    fn waiting(
        &mut self,
        index: usize,
        comment: &LineComment,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let text = self.text(&comment.body, width, window, cx);
        let text = text.map(|canvas| div().mt(px(8.)).child(self.readable(&comment.body, canvas, cx)));
        let discard = ui::icon_button(("discard", index), Icon::Trash, 24., 14., theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if index < this.review.comments.len() {
                    this.review.comments.remove(index);
                    this.rebuild(cx);
                }
            }));
        let note = parts::muted("Pending. Sent when you submit the review").flex_1();
        talk_card()
            .border_dashed()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(icon(Icon::MessageSquare, 14., theme().muted))
                    .child(note)
                    .child(discard),
            )
            .children(text)
    }
}

/// What lies between the lines of a file.
fn talk_card() -> Div {
    div()
        .mx(px(MARGIN))
        .my(px(8.))
        .p(px(PADDING))
        .rounded(px(theme().round(12.)))
        .shadow_sm()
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

    fn changed(file: &File) -> Changed {
        Changed::new(file.clone().into(), Look { is_split: false, hides_spaces: false })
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
        let rows = groups(&changed(&file), 0, FxHashMap::default());
        assert_eq!(ranges(&rows), [first..first + 60, first + 60..first + 120, first + 120..first + 150]);
    }

    #[test]
    fn conversations_stand_below_their_line() {
        let file = file(3);
        let first = file.rows.iter().position(|row| row.kind == RowKind::Added).unwrap();
        let rows = groups(&changed(&file), 0, FxHashMap::from_iter([(first + 1, vec![CodeRow::Draft])]));
        let after = rows.iter().position(|row| *row == CodeRow::Draft).unwrap();
        assert_eq!(rows[after - 1], CodeRow::Lines { file: 0, rows: first..first + 2 });
        assert_eq!(rows[after + 1], CodeRow::Lines { file: 0, rows: first + 2..first + 3 });
    }

    #[test]
    fn conversations_stand_below_both_halves() {
        let patch = "diff --git a/x.rs b/x.rs\n--- a/x.rs\n+++ b/x.rs\n@@ -1,2 +1,2 @@\n-a\n-b\n+c\n+d\n";
        let file = files(patch).remove(0);
        let changed = Changed::new(file.into(), Look { is_split: true, hides_spaces: false });
        // The first line that is gone stands next to the first new one.
        let rows = groups(&changed, 0, FxHashMap::from_iter([(2, vec![CodeRow::Draft])]));
        let lines = |rows| CodeRow::Lines { file: 0, rows };
        assert_eq!(rows, [lines(0..1), CodeRow::Draft, lines(1..2)]);
    }

    #[test]
    fn the_last_line_can_have_a_conversation() {
        let file = file(1);
        let last = file.rows.len() - 1;
        let rows = groups(&changed(&file), 0, FxHashMap::from_iter([(last, vec![CodeRow::Draft])]));
        assert_eq!(rows.last(), Some(&CodeRow::Draft));
    }
}
