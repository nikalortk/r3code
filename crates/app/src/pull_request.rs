//! The page of a pull request in the panel next to a thread: what it is about, what people said
//! about it, and what it changes.

mod actions;
mod artifacts;
mod code;
mod code_tools;
mod composer;
mod fields;
mod header;
mod parts;
mod people;
mod picker;
mod scrollbar;
mod sheet;
mod summary;
mod talk;
mod timeline;
mod tips;

use std::{
    cell::Cell,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, Context, Entity, EventEmitter, FocusHandle, Hsla, InteractiveElement, IntoElement, KeyDownEvent,
    ListAlignment, ListState, MouseButton, ParentElement, Pixels, Point, Render, SharedString, Styled, Task, Window,
    canvas, div, list, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Client, Command, DiffEvent, DiffRequest},
    markdown::Document,
    model::PullRequest,
    preferences::PullRequestPreferences,
    pull_request::{
        Content, Part, Reference, Target,
        change::{Change, Kind},
        conversation::{self, Item, Outcome},
        model::{Action, Activity, Breakdown, CheckStatus, Detail, Verdict},
        review::Review,
        status::readable_failure,
    },
    shell::Shell,
    sidebar::shown_pull_request,
    time::Clock,
};
use rustc_hash::{FxHashMap, FxHashSet};

use self::{
    artifacts::Artifacts,
    code::Code,
    fields::Field,
    picker::{Choosing, Picker},
    summary::SummaryRow,
    timeline::TimelineRow,
};
use crate::{
    assets::Icon,
    editor::Editor,
    images::Images,
    menu,
    theme::{Fonts, theme},
    thread::Layouts,
    viewer::Gallery,
};

/// How often to look whether something has to be read again.
const PULSE: Duration = Duration::from_secs(15);
/// Everything else changes less often than the checks.
const DETAIL_AGE: Duration = Duration::from_secs(5 * 60);
const ACTIVITY_AGE: Duration = Duration::from_secs(60);
const CHECKS_AGE: Duration = Duration::from_secs(45);
/// How long a button waits for the second click that confirms the first.
const SURE: Duration = Duration::from_secs(3);
/// How long it says that something was copied.
const COPIED: Duration = Duration::from_millis(1600);
/// Keeping more texts than a long conversation has would only take memory.
const MOST_DOCUMENTS: usize = 1024;

/// What the page can't do by itself.
pub enum Wish {
    Menu {
        at: menu::Anchor,
        groups: Vec<Vec<menu::Item>>,
    },
    /// Hands something over to the thread's agent.
    Prompt(String),
    /// Shows pictures over everything.
    Gallery(Gallery),
    Prefer(PullRequestPreferences),
    /// Asks before something happens that is hard to undo.
    Confirm {
        question: SharedString,
        note: SharedString,
        then: Kind,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Tab {
    Summary,
    Timeline,
    Code,
    Artifacts,
}

/// What lies over the page.
#[derive(Clone, Debug, PartialEq)]
enum Popup {
    Checks,
    Composer,
    Commits,
    /// The people or the labels to choose from.
    Picker(Choosing),
    /// The reactions to choose from, for a comment or the pull request itself.
    Reactions {
        subject: Option<Arc<str>>,
        at: Point<Pixels>,
    },
}

/// What a second click would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Armed {
    Merge,
    AutoMerge,
    Approve,
    Workflows,
    /// Closes it, with a comment.
    Close,
}

/// A row of a list. Lists keep the height of rows that stay the same.
trait Row: PartialEq {
    /// Whether it is about the same thing, even if that looks different now.
    fn is_same(&self, other: &Self) -> bool;
}

/// The rows of a tab. Only those on the screen are built.
struct Rows<R> {
    list: ListState,
    rows: Rc<Vec<R>>,
}

impl<R: Row> Rows<R> {
    fn new() -> Self {
        Self { list: ListState::new(0, ListAlignment::Top, px(600.)), rows: Rc::default() }
    }

    /// Tells the list which rows are new, gone or different. The others stay where they are.
    fn set(&mut self, rows: Vec<R>) {
        let old = &self.rows;
        let shortest = old.len().min(rows.len());
        let start = old.iter().zip(&rows).take_while(|(old, new)| old.is_same(new)).count();
        let pairs = old.iter().rev().zip(rows.iter().rev()).take(shortest - start);
        let end = pairs.take_while(|(old, new)| old.is_same(new)).count();
        if start + end < old.len().max(rows.len()) {
            self.list.splice(start..old.len() - end, rows.len() - end - start);
        }
        let first = (0..start).map(|index| (index, index));
        let last = (0..end).map(|index| (old.len() - end + index, rows.len() - end + index));
        for (before, after) in first.chain(last) {
            if old[before] != rows[after] {
                self.list.remeasure_items(after..after + 1);
            }
        }
        self.rows = Rc::new(rows);
    }
}

/// A change on its way to the host.
struct Pending {
    change: Arc<Change>,
    /// Whether the host took it. It stays until what is shown was read again.
    is_done: bool,
}

/// Something that did not work.
struct Problem {
    title: SharedString,
    reason: SharedString,
}

pub struct PullRequestView {
    client: Client,
    images: Entity<Images>,
    reference: Arc<Reference>,
    url: Option<Arc<str>>,
    /// The project's folder, which pictures are loaded for.
    folder: Option<Arc<str>>,
    focus: FocusHandle,
    width: f32,
    /// How many of the screen's pixels are one of the page's.
    scale: f32,
    clock: Clock,
    /// Where the header ends. Popups hang from there.
    header_height: Rc<Cell<f32>>,
    /// How tall the part of the header is that only shows at the top of the page.
    fold: Rc<Cell<f32>>,
    /// The tabs that are scrolled far enough to do without it.
    condensed: FxHashSet<Tab>,
    tab: Tab,
    preferences: PullRequestPreferences,

    detail: Option<Arc<Detail>>,
    detail_error: Option<SharedString>,
    activity: Option<Arc<Activity>>,
    activity_error: Option<SharedString>,
    /// When each was read or asked for last.
    detail_at: Option<Instant>,
    activity_at: Option<Instant>,
    checks_at: Option<Instant>,
    /// What the list of threads said of it last. When that changes, there is news.
    snapshot: Option<PullRequest>,
    items: Vec<Item>,
    outcomes: Vec<Outcome>,
    /// The commit that the user has seen. Merges and reviews are about it, not about newer ones.
    seen_head: Option<Arc<str>>,

    pending: Vec<Pending>,
    armed: Option<(Armed, Task<()>)>,
    copied: Option<(SharedString, Task<()>)>,
    problem: Option<Problem>,
    popup: Option<Popup>,
    shows_all_checks: bool,
    picker: Option<Picker>,
    /// Changes that wait until the host took the one before them.
    queue: Vec<Kind>,
    breakdown: Option<Breakdown>,
    /// The commit that the breakdown is about.
    breakdown_of: Option<Option<Arc<str>>>,
    artifacts: Artifacts,
    fields: FxHashMap<Field, Entity<Editor>>,
    /// Fields whose text shows as it will look.
    previewed: FxHashSet<Field>,
    /// What the user writes for the host to see only once they submit it.
    review: Review,
    verdict: Verdict,
    /// Whether the composer is for a review instead of a comment.
    is_reviewing: bool,

    /// Conversations and sections that are not open or closed as usual.
    toggled: FxHashSet<(Tab, Arc<str>)>,
    /// Long comments that show all of their text.
    unfolded: FxHashSet<Arc<str>>,
    /// How many conversations show beyond the newest ones.
    more_items: usize,
    summary: Rows<SummaryRow>,
    timeline: Rows<TimelineRow>,
    code: Code,

    documents: FxHashMap<Arc<str>, Rc<Document>>,
    layouts: Layouts,
    /// Whether a text has to be laid out again once a picture is there.
    awaits_images: bool,
    /// Keeps what is shown current. Only there while the page shows.
    pulse: Option<Task<()>>,
}

impl EventEmitter<Wish> for PullRequestView {}

impl PullRequestView {
    pub fn new(
        client: Client,
        images: Entity<Images>,
        target: Target,
        folder: Option<Arc<str>>,
        preferences: PullRequestPreferences,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&images, |this, _, cx| {
            if std::mem::take(&mut this.awaits_images) {
                this.remeasure();
            }
            cx.notify();
        })
        .detach();
        Self {
            client,
            images,
            reference: target.reference,
            url: target.url,
            folder,
            focus: cx.focus_handle(),
            width: 0.,
            scale: 1.,
            clock: Clock::system(),
            header_height: Rc::default(),
            fold: Rc::default(),
            condensed: FxHashSet::default(),
            tab: Tab::Summary,
            preferences,
            detail: None,
            detail_error: None,
            activity: None,
            activity_error: None,
            detail_at: None,
            activity_at: None,
            checks_at: None,
            snapshot: None,
            items: Vec::new(),
            outcomes: Vec::new(),
            seen_head: None,
            pending: Vec::new(),
            armed: None,
            copied: None,
            problem: None,
            popup: None,
            shows_all_checks: false,
            picker: None,
            queue: Vec::new(),
            breakdown: None,
            breakdown_of: None,
            artifacts: Artifacts::default(),
            fields: FxHashMap::default(),
            previewed: FxHashSet::default(),
            review: Review::default(),
            verdict: Verdict::Comment,
            is_reviewing: false,
            toggled: FxHashSet::default(),
            unfolded: FxHashSet::default(),
            more_items: 0,
            summary: Rows::new(),
            timeline: Rows::new(),
            code: Code::new(preferences.splits_changes),
            documents: FxHashMap::default(),
            layouts: Layouts::default(),
            awaits_images: false,
            pulse: None,
        }
    }

    /// The icon and the color of its state, once that is known.
    pub fn look(&self) -> Option<(Icon, Hsla)> {
        self.detail.as_ref().map(|detail| parts::state_look(detail))
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
    }

    /// While the page shows, it stays current.
    pub fn set_shown(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        if !is_shown {
            self.pulse = None;
            return;
        }
        if self.pulse.is_some() {
            return;
        }
        self.keep_current();
        self.pulse = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(PULSE).await;
                let beat = |this: &mut Self, cx: &mut Context<Self>| {
                    this.keep_current();
                    // The times that show are older now.
                    cx.notify();
                };
                if this.update(cx, beat).is_err() {
                    return;
                }
            }
        }));
    }

    /// Reads again what may be different by now.
    fn keep_current(&mut self) {
        let is_old = |at: Option<Instant>, age| at.is_none_or(|at| at.elapsed() >= age);
        let has_pending = self
            .detail
            .as_ref()
            .is_some_and(|detail| detail.checks.iter().any(|check| check.status == CheckStatus::Pending));
        if is_old(self.detail_at, DETAIL_AGE) {
            self.load_detail();
        } else if has_pending && is_old(self.checks_at.max(self.detail_at), CHECKS_AGE) {
            self.checks_at = Some(Instant::now());
            self.load(Part::Checks);
        }
        // There is no conversation to read before it is known that there is such a pull request.
        if self.detail.is_some() && self.tab != Tab::Code && is_old(self.activity_at, ACTIVITY_AGE) {
            self.load_activity();
        }
    }

    fn load(&self, part: Part) {
        self.client.send(Command::LoadPullRequest { reference: self.reference.clone(), part });
    }

    fn load_detail(&mut self) {
        self.detail_at = Some(Instant::now());
        self.load(Part::Detail);
    }

    fn load_activity(&mut self) {
        self.activity_at = Some(Instant::now());
        self.load(Part::Activity);
    }

    /// Reads everything again, and not what the server remembers.
    fn refresh(&mut self) {
        let now = Some(Instant::now());
        (self.detail_at, self.activity_at, self.checks_at) = (now, now, now);
        self.client.send(Command::RefreshPullRequest(self.reference.clone()));
    }

    /// Tries again what failed while the server was away.
    pub fn reconnected(&mut self, cx: &mut Context<Self>) {
        if self.detail_error.is_some() || self.activity_error.is_some() {
            self.load_detail();
            self.load_activity();
        }
        if self.code.has_failed() {
            self.load_diff(cx);
        }
    }

    /// Notices when the list of threads has news about it.
    pub fn follow(&mut self, shell: &Shell, _: &mut Context<Self>) {
        let is_it = |link: &&PullRequest| {
            link.number == self.reference.number && link.repository.as_ref() == Some(&self.reference.repository)
        };
        let Some(link) = shell.threads.iter().filter_map(|thread| shown_pull_request(thread)).find(is_it) else {
            return;
        };
        if self.snapshot.as_ref().is_some_and(|known| known.snapshot != link.snapshot) && self.pulse.is_some() {
            self.load_detail();
        }
        self.snapshot = Some(link.clone());
    }

    pub fn set_width(&mut self, width: f32, _: &mut Window, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            self.code.forget_lines();
            self.remeasure();
            cx.notify();
        }
    }

    pub fn set_preferences(&mut self, preferences: PullRequestPreferences, cx: &mut Context<Self>) {
        if self.preferences != preferences {
            let is_arranged = self.preferences.splits_changes == preferences.splits_changes;
            let file = self.file_at_top().filter(|_| !is_arranged);
            self.preferences = preferences;
            self.code.split(preferences.splits_changes);
            self.code.forget_lines();
            self.code.rows.list.remeasure();
            self.rebuild(cx);
            self.scroll_to_file(file.as_ref());
        }
    }

    fn prefer(&mut self, change: impl FnOnce(&mut PullRequestPreferences), cx: &mut Context<Self>) {
        let mut preferences = self.preferences;
        change(&mut preferences);
        self.set_preferences(preferences, cx);
        cx.emit(Wish::Prefer(preferences));
    }

    /// Forgets everything that has the colors or the fonts of another theme in it.
    pub fn lay_out_again(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.layouts = Layouts::default();
        self.code.forget_lines();
        for field in self.fields.values() {
            field.update(cx, |field, cx| field.lay_out_again(window, cx));
        }
        self.remeasure();
        cx.notify();
    }

    fn remeasure(&self) {
        self.summary.list.remeasure();
        self.timeline.list.remeasure();
        self.code.rows.list.remeasure();
    }

    /// Takes in what the server answered.
    pub fn set_part(&mut self, part: &Part, content: Result<Content, String>, cx: &mut Context<Self>) {
        match content {
            Ok(content) => self.set_content(content, cx),
            Err(reason) => self.failed_to_read(part, &reason),
        }
        self.rebuild(cx);
    }

    fn set_content(&mut self, content: Content, cx: &mut Context<Self>) {
        match content {
            Content::Detail(detail) => {
                let is_first = self.detail.is_none();
                if self.seen_head.is_none() {
                    self.seen_head.clone_from(&detail.head_sha);
                }
                self.url = Some(detail.url.clone());
                (self.detail, self.detail_error) = (Some(detail), None);
                self.settle(|kind| !kind.is_talk() && !matches!(kind, Kind::Viewed { .. } | Kind::Review { .. }));
                if is_first {
                    self.load_activity();
                    self.load(Part::Viewed);
                    if self.tab == Tab::Code {
                        self.load_diff(cx);
                    }
                }
            }
            Content::Checks(checks) => {
                self.detail = self.detail.as_ref().map(|detail| detail.with_checks(&checks).into());
            }
            Content::Activity(activity) => {
                self.activity_error = None;
                self.settle(|kind| kind.is_talk() || matches!(kind, Kind::Review { .. }));
                self.set_activity(activity);
            }
            Content::Replies { thread, page } => {
                self.code.awaited_replies.remove(&thread);
                if let Some(activity) = &self.activity {
                    let activity = activity.with_replies(&thread, &page);
                    self.set_activity(activity.into());
                }
            }
            Content::Reviewers { query, list } => self.set_reviewers(query.as_ref(), &list),
            Content::Labels(list) => self.set_labels(&list),
            Content::Artifacts { page, html, list } => self.set_artifacts(page, html, list),
            Content::Breakdown(breakdown) => self.breakdown = breakdown,
            Content::Viewed(files) => {
                self.settle(|kind| matches!(kind, Kind::Viewed { .. }));
                self.code.set_viewed(&files);
            }
        }
    }

    fn set_activity(&mut self, activity: Arc<Activity>) {
        self.items = conversation::items(&activity);
        self.outcomes = conversation::outcomes(&activity);
        self.activity = Some(activity);
        if self.documents.len() > MOST_DOCUMENTS {
            self.documents.clear();
        }
    }

    fn failed_to_read(&mut self, part: &Part, reason: &str) {
        const HINT: &str = "Check your connection and your access to the repository, then try again.";
        let reason = readable_failure(reason, HINT).into();
        match part {
            // What was read before is still better than nothing.
            Part::Detail if self.detail.is_none() => self.detail_error = Some(reason),
            Part::Activity if self.activity.is_none() => self.activity_error = Some(reason),
            Part::Replies { thread, .. } => {
                self.code.awaited_replies.remove(thread);
                self.problem = Some(Problem { title: "Could not load more replies".into(), reason });
            }
            Part::Reviewers { query } => self.could_not_list(query.as_ref(), reason),
            Part::Labels => self.could_not_list(None, reason),
            Part::Artifacts { html: None, .. } => self.could_not_read_artifacts(reason),
            // Not every host knows who has read what, or which lines are tests.
            Part::Detail | Part::Activity | Part::Checks | Part::Viewed | Part::Breakdown | Part::Artifacts { .. } => {}
        }
    }

    /// Asks which of the changed lines are code, tests and so on, unless that is known.
    fn ask_for_breakdown(&mut self) {
        let Some(detail) = &self.detail else { return };
        if self.breakdown_of.as_ref() != Some(&detail.head_sha) {
            self.breakdown_of = Some(detail.head_sha.clone());
            self.breakdown = None;
            self.load(Part::Breakdown);
        }
    }

    /// Drops changes that what was just read contains.
    fn settle(&mut self, is_read: impl Fn(&Kind) -> bool) {
        self.pending.retain(|pending| !pending.is_done || !is_read(&pending.change.kind));
    }

    /// Asks the host to change something.
    pub fn change(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let change = Arc::new(Change { reference: self.reference.clone(), kind });
        self.pending.push(Pending { change: change.clone(), is_done: false });
        self.client.send(Command::ChangePullRequest(change));
        (self.problem, self.armed) = (None, None);
        self.rebuild(cx);
    }

    /// Whether a change of some kind has not arrived yet.
    fn is_changing(&self, is_meant: impl Fn(&Kind) -> bool) -> bool {
        self.pending.iter().any(|pending| is_meant(&pending.change.kind))
    }

    /// The action that the host is asked to do. There is only one at a time.
    fn running(&self) -> Option<Action> {
        self.pending.iter().find_map(|pending| match pending.change.kind {
            Kind::Run { action, .. } => Some(action),
            _ => None,
        })
    }

    /// The host took a change, or did not.
    pub fn changed(
        &mut self,
        change: &Arc<Change>,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(()) => {
                let sent = self.pending.iter_mut().find(|pending| Arc::ptr_eq(&pending.change, change));
                if let Some(pending) = sent {
                    pending.is_done = true;
                }
                self.leave_field_of(&change.kind, window, cx);
                if matches!(change.kind, Kind::Viewed { .. }) {
                    self.load(Part::Viewed);
                } else {
                    self.refresh();
                }
            }
            Err(reason) => {
                self.pending.retain(|pending| !Arc::ptr_eq(&pending.change, change));
                let (title, hint) = change.kind.failure();
                self.problem =
                    Some(Problem { title: title.into_owned().into(), reason: readable_failure(&reason, hint).into() });
                // Most often, there is something new that the user has to see first.
                if matches!(change.kind, Kind::Run { .. } | Kind::Review { .. }) {
                    self.load_detail();
                }
            }
        }
        if change.kind.is_choice() {
            self.send_next(cx);
        }
        self.rebuild(cx);
    }

    pub fn set_diff(&mut self, request: &Arc<DiffRequest>, event: DiffEvent, cx: &mut Context<Self>) {
        if self.code.set_diff(request, event) {
            self.rebuild_code(cx);
        }
        cx.notify();
    }

    /// Works out the rows of all tabs again.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let rows = self.summary_rows();
        self.summary.set(rows);
        let rows = self.timeline_rows();
        self.timeline.set(rows);
        self.rebuild_code(cx);
    }

    fn rebuild_code(&mut self, cx: &mut Context<Self>) {
        self.keep_talks_shown();
        self.keep_code_surroundings();
        let rows = self.code_rows();
        self.code.rows.set(rows);
        self.go_to_goal();
        cx.notify();
    }

    fn show_tab(&mut self, tab: Tab, cx: &mut Context<Self>) {
        self.tab = tab;
        self.popup = None;
        if tab == Tab::Artifacts {
            self.show_artifacts();
        }
        if tab == Tab::Code && self.code.is_unasked() {
            self.load_diff(cx);
        }
        self.keep_current();
        cx.notify();
    }

    /// Opens or closes something that is usually the other way.
    fn toggle(&mut self, tab: Tab, id: &Arc<str>, cx: &mut Context<Self>) {
        let key = (tab, id.clone());
        if !self.toggled.remove(&key) {
            self.toggled.insert(key);
        }
        self.rebuild(cx);
    }

    fn is_toggled(&self, tab: Tab, id: &Arc<str>) -> bool {
        self.toggled.contains(&(tab, id.clone()))
    }

    fn close_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.popup.take().is_some() {
            window.focus(&self.focus, cx);
            self.finish_picking(cx);
            cx.notify();
        }
    }

    fn on_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        // Fields of one line leave this key to whoever shows them.
        if key == "enter" && self.is_writing(&Field::Title, window, cx) {
            cx.stop_propagation();
            return self.submit(&Field::Title, window, cx);
        }
        if matches!(self.popup, Some(Popup::Picker(_))) && self.picker_key(event, cx) {
            return cx.stop_propagation();
        }
        if key != "escape" {
            return;
        }
        if self.armed.take().is_some() {
            cx.notify();
        } else if self.popup.is_some() {
            self.close_popup(window, cx);
        } else if !self.leave_field(window, cx) {
            return;
        }
        cx.stop_propagation();
    }

    /// Remembers how tall the header is.
    fn measured(&self, header: gpui::Div) -> gpui::Div {
        let height = self.header_height.clone();
        let measure = canvas(move |bounds, _, _| height.set(f32::from(bounds.size.height)), |_, (), _, _| {});
        header.relative().child(measure.absolute().inset_0())
    }

    fn page(&mut self, detail: &Arc<Detail>, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match self.tab {
            Tab::Summary => {
                list(self.summary.list.clone(), cx.processor(Self::summary_row)).size_full().into_any_element()
            }
            Tab::Timeline => {
                list(self.timeline.list.clone(), cx.processor(Self::timeline_row)).size_full().into_any_element()
            }
            Tab::Code => self.code_page(window, cx),
            Tab::Artifacts => self.artifacts_page(detail, window, cx),
        }
    }

    /// Shows how far the page has scrolled. The changes have their own, below their toolbar.
    fn scrollbar(&self) -> Option<AnyElement> {
        let usual = |_| 120.;
        let list = match self.tab {
            Tab::Summary => &self.summary.list,
            Tab::Timeline => &self.timeline.list,
            Tab::Code | Tab::Artifacts => return None,
        };
        Some(scrollbar::scrollbar(list.clone(), scrollbar::heights(list, usual)).into_any_element())
    }
}

impl Render for PullRequestView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let frame = div()
            .id("pull-request-page")
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            // A click anywhere else is not the second one.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.armed.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .text_color(theme().foreground)
            .text_size(px(12.))
            .line_height(px(16.))
            .font_family(Fonts::get(cx).text.clone());
        self.scale = window.scale_factor();
        let Some(detail) = self.detail.clone() else {
            return frame.child(match self.detail_error.clone() {
                Some(reason) => self.unavailable(&reason, cx).into_any_element(),
                None => parts::skeleton(self.width).into_any_element(),
            });
        };
        self.fold_header();
        let header = self.header(&detail, window, cx);
        let problem = self.problem(cx);
        let page = self.page(&detail, window, cx);
        let scrollbar = self.scrollbar();
        let composer = self.composer_button(&detail, cx);
        let popup = self.popup(&detail, window, cx);
        frame
            .child(self.measured(header))
            .children(problem)
            .child(div().relative().flex_1().min_h_0().child(page).children(scrollbar).children(composer))
            .when_some(popup, |frame, popup| frame.child(popup))
    }
}
