//! The list of threads.

use std::{sync::Arc, time::Duration};

use gpui::{
    AnyElement, App, AppContext, BoxShadow, ClickEvent, Context, Div, ElementId, Entity, EventEmitter, FontWeight,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, Modifiers, MouseButton, MouseDownEvent, ParentElement, Pixels,
    Point, Render, ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled, Subscription, Task,
    Window, div, img, point, prelude::FluentBuilder, px, transparent_black,
};
use r3code_core::{
    groups::{Group, Listed},
    history::Direction,
    model::{Id, Project, ThreadShell},
    search::MessageQuery,
    sidebar::{
        SETTLED_FIRST_PAGE, SETTLED_PAGE, Sidebar, Status, Visits, shown_pull_request, shown_time, until_wake,
        working_duration,
    },
    theme::css::Part,
    time::{Ts, compact_relative},
};

use rustc_hash::FxHashSet;

mod search;

use search::Search;

use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    header,
    images::{Images, Picture},
    text::BODY_LINE,
    theme::{WHITE, fade, styled, theme},
    ui,
};

/// The forge's size behind the name.
pub const FORGE: (f32, f32) = (255., 80.);
/// The logo's size in front of "Code".
pub const LOGO: (f32, f32) = (17., 11.);
const ROW_GROUP: &str = "row";
/// The side of a tile with grain.
pub const GRAIN: f32 = 256.;

/// The button that hides the sidebar is in the window's corner, also while there is no sidebar.
const TOGGLE: f32 = 28.;
const TOGGLE_LEFT: f32 = 10.;
/// Where a title begins next to that button.
pub const AFTER_TOGGLE: f32 = TOGGLE_LEFT + TOGGLE + 12.;

/// In a window that is narrower than this, the sidebar lies over the page. In T3 Code, it does so
/// below 768 pixels of its page, which are larger on a desktop with larger text.
const DOCKED_FROM: f32 = 768.;
/// What the sidebar leaves free of the page that it lies over.
const BESIDE_SHEET: f32 = 12.;
/// How wide a docked sidebar is, unless the user dragged its edge.
const USUAL_WIDTH: f32 = 256.;
pub const LEAST_WIDTH: f32 = 208.;
/// What a docked sidebar leaves for the page, unless it is already as narrow as it gets.
const BESIDE_DOCKED: f32 = 640.;

/// How wide a docked sidebar can be.
pub fn most_width(window_width: f32) -> f32 {
    (window_width.floor() - BESIDE_DOCKED).max(LEAST_WIDTH)
}

/// Where the sidebar is in the window, and how wide it is there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Place {
    /// Next to the page.
    Docked(f32),
    /// Over the page, only for as long as the user needs it.
    Sheet(f32),
}

impl Place {
    /// A docked sidebar leaves some of its room to the thread before it becomes a sheet. `chosen` is
    /// how wide the user made it.
    pub fn new(window_width: f32, text_scale: f32, chosen: Option<f32>) -> Self {
        if window_width < DOCKED_FROM * text_scale {
            Self::Sheet((window_width - BESIDE_SHEET).max(0.))
        } else {
            Self::Docked(chosen.unwrap_or(USUAL_WIDTH).clamp(LEAST_WIDTH, most_width(window_width)))
        }
    }

    pub fn is_sheet(self) -> bool {
        matches!(self, Self::Sheet(_))
    }

    pub fn width(self) -> f32 {
        let (Self::Docked(width) | Self::Sheet(width)) = self;
        width
    }

    fn row_width(self) -> Pixels {
        px(self.width() - 17.)
    }
}

/// How far the search field is from the header.
const SEARCH_GAP: f32 = 8.;
const SEARCH: f32 = 32.;
/// The side of the buttons next to it.
const BUTTON: f32 = 28.;

/// Where the button for the filter begins, and where it ends at the bottom.
pub fn filter_place(place: Place) -> (f32, f32) {
    let left = 8. + f32::from(place.row_width()) - 2. * BUTTON;
    (left, header::HEIGHT + SEARCH_GAP + (SEARCH + BUTTON) / 2.)
}

pub enum SidebarEvent {
    Open(Id),
    /// Opens a thread together with its pull request.
    OpenPullRequest(Id),
    /// Goes back to the thread that was not started yet.
    OpenDraft,
    NewThread {
        /// Whether it is for the project that the user is in, whatever is listed.
        is_here: bool,
    },
    /// Opens the popup that says what is listed.
    Filter,
    ShowAll(Limit),
    Go(Direction),
    /// The user wants a thread's menu at this place in the window.
    Menu {
        thread: Id,
        at: Point<Pixels>,
    },
    /// Opens the page of what the agents cost.
    Usage,
    /// The user is done with the field for a thread's title.
    Renamed {
        thread: Id,
        /// `None` if it stays as it is.
        title: Option<Arc<str>>,
        /// Whether the keys still go to the field, which is gone now.
        has_keys: bool,
    },
    /// The user is in the search field.
    Searching,
    /// Asks for threads with these messages, and for no others any more.
    Search(Option<Arc<MessageQuery>>),
    /// The user is done with this search.
    Searched(Arc<str>),
    ForgetSearches,
    /// The user does not want to search any more.
    LeaveSearch,
}

/// The field that stands in for a thread's title.
struct Renaming {
    thread: Id,
    title: Arc<str>,
    editor: Entity<Editor>,
    _blur: Subscription,
}

/// What the list can be limited to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Limit {
    Projects,
    Environments,
}

/// A thread that was not started yet, but already has some text.
pub struct DraftCard {
    pub project: Option<Arc<Project>>,
    pub text: SharedString,
}

/// Artwork drawn for the window's scale.
#[derive(Default)]
pub struct Art {
    pub forge: Option<Picture>,
    /// The forge from right to left. Side by side with the other, it goes on without an edge.
    pub mirrored_forge: Option<Picture>,
    pub logo: Option<Picture>,
    pub grain: Option<Picture>,
}

pub struct SidebarView {
    listed: Arc<Listed>,
    images: Entity<Images>,
    place: Place,
    art: Art,
    sections: Sidebar,
    draft: Option<DraftCard>,
    /// Threads with something that was written, but not sent.
    unsent: FxHashSet<Id>,
    open: Option<Id>,
    renaming: Option<Renaming>,
    search: Search,
    can_go_back: bool,
    can_go_forward: bool,
    visits: Visits,
    working_expanded: bool,
    snoozed_expanded: bool,
    settled_expanded: bool,
    settled_shown: usize,
    /// How far the list is scrolled. Kept while the sidebar is hidden.
    scroll: ScrollHandle,
    /// Keeps the times current.
    _clock: Task<()>,
}

impl EventEmitter<SidebarEvent> for SidebarView {}

impl SidebarView {
    /// `searches` are those from before, the last one first.
    pub fn new(
        images: Entity<Images>,
        place: Place,
        searches: &[Arc<str>],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        cx.observe(&images, |_, _, cx| cx.notify()).detach();
        Self {
            listed: Arc::default(),
            images,
            place,
            art: Art::default(),
            sections: Sidebar::default(),
            draft: None,
            unsent: FxHashSet::default(),
            open: None,
            renaming: None,
            search: Search::new(searches, window, cx),
            can_go_back: false,
            can_go_forward: false,
            visits: Visits::default(),
            working_expanded: false,
            snoozed_expanded: false,
            settled_expanded: false,
            settled_shown: SETTLED_FIRST_PAGE,
            scroll: ScrollHandle::new(),
            _clock: Self::clock(cx),
        }
    }

    /// Starts over whenever other times show.
    fn clock(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Ok(wait) = this.read_with(cx, |this, _| this.until_change()) {
                cx.background_executor().timer(wait).await;
                _ = this.update(cx, |this, cx| {
                    this.sections = Sidebar::new(&this.listed.shown, Ts::now());
                    cx.notify();
                });
            }
        })
    }

    pub fn set_listed(&mut self, listed: Arc<Listed>, window: &Window, cx: &mut Context<Self>) {
        self.sections = Sidebar::new(&listed.shown, Ts::now());
        if self.listed.filter.projects != listed.filter.projects {
            self.settled_shown = SETTLED_FIRST_PAGE;
        }
        self.listed = listed;
        // A thread that the filter hides has no field either.
        self.renaming.take_if(|renaming| self.listed.shown.thread(&renaming.thread).is_none());
        self.search_again(cx);
        self.visit(window, cx);
    }

    pub fn scroll_to_start(&self) {
        self.scroll.set_offset(point(px(0.), px(0.)));
    }

    pub fn set_open(&mut self, open: Option<Id>, window: &Window, cx: &mut Context<Self>) {
        self.open = open;
        self.visit(window, cx);
    }

    /// Lets the user write another title in the thread's row.
    pub fn rename(&mut self, thread: &ThreadShell, window: &mut Window, cx: &mut Context<Self>) {
        let editor = cx.new(|cx| Editor::line_with(&thread.title, window, cx));
        editor.update(cx, |editor, cx| editor.focus(window, cx));
        let focus = editor.read(cx).focus_handle().clone();
        let _blur = cx.on_blur(&focus, window, |this, window, cx| this.end_renaming(true, window, cx));
        self.renaming = Some(Renaming { thread: thread.id.clone(), title: thread.title.clone(), editor, _blur });
        cx.notify();
    }

    fn end_renaming(&mut self, is_kept: bool, window: &Window, cx: &mut Context<Self>) {
        let Some(Renaming { thread, title, editor, .. }) = self.renaming.take() else { return };
        let editor = editor.read(cx);
        let new = new_title(&title, editor.draft().text()).filter(|_| is_kept);
        cx.emit(SidebarEvent::Renamed { thread, title: new, has_keys: editor.is_focused(window) });
        cx.notify();
    }

    /// The field for a thread's title, if the user is writing another one.
    fn title_field(&self, thread: &ThreadShell, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let renaming = self.renaming.as_ref().filter(|renaming| renaming.thread == thread.id)?;
        // The row's line is lower than the field, which has some space around its text, too.
        const HEIGHT: f32 = 20.;
        const BORDER: f32 = 1.;
        let line = div()
            .absolute()
            .top(px((HEIGHT - BODY_LINE) / 2. - editor::EDGE - BORDER))
            .left(px(-BORDER))
            .right(px(-BORDER))
            .h(px(BODY_LINE + 2. * editor::EDGE))
            .child(renaming.editor.clone());
        let field = div()
            .id("title")
            .relative()
            .min_w_0()
            .h(px(HEIGHT))
            .overflow_hidden()
            .rounded(px(theme().round(6.)))
            .border(px(BORDER))
            .border_color(theme().foreground)
            .bg(theme().card)
            // The row would open the thread or its menu.
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .on_mouse_down_out(cx.listener(|this, _, window, cx| this.end_renaming(true, window, cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                let key = &*event.keystroke.key;
                if matches!(key, "enter" | "escape") {
                    this.end_renaming(key == "enter", window, cx);
                    cx.stop_propagation();
                }
            }))
            .child(line);
        Some(field)
    }

    pub fn set_place(&mut self, place: Place, cx: &mut Context<Self>) {
        if self.place != place {
            self.place = place;
            cx.notify();
        }
    }

    pub fn set_steps(&mut self, back: bool, forward: bool, cx: &mut Context<Self>) {
        (self.can_go_back, self.can_go_forward) = (back, forward);
        cx.notify();
    }

    /// What the user began to write. It takes effect with the next change of the open thread.
    pub fn set_drafts(&mut self, draft: Option<DraftCard>, unsent: FxHashSet<Id>, cx: &mut Context<Self>) {
        (self.draft, self.unsent) = (draft, unsent);
        cx.notify();
    }

    /// The open thread has no news for the user, as long as the window is in front.
    pub fn visit(&mut self, window: &Window, cx: &mut Context<Self>) {
        let open = self.open.as_ref().and_then(|id| self.listed.all.thread(id));
        if let Some(thread) = open.filter(|_| window.is_window_active()) {
            self.visits.record(thread, Ts::now());
        }
        self._clock = Self::clock(cx);
        cx.notify();
    }

    pub fn visits(&self) -> &Visits {
        &self.visits
    }

    /// Returns the art that is no longer needed.
    pub fn set_art(&mut self, art: Art, cx: &mut Context<Self>) -> Art {
        cx.notify();
        std::mem::replace(&mut self.art, art)
    }

    /// Times change by the minute, except the seconds of work that just began.
    fn until_change(&self) -> Duration {
        let now = Ts::now();
        let counts_seconds = |thread: &Arc<ThreadShell>| match Status::of(thread, &self.visits, now) {
            Some(Status::Working(Some(since)) | Status::Waiting(Some(since))) => now.since(since) < 60_000,
            _ => false,
        };
        let is_counting = self.sections.cards.iter().chain(self.shown_working()).any(counts_seconds);
        Duration::from_secs(if is_counting { 1 } else { 15 })
    }

    /// A closed shelf still shows the thread that is open.
    fn shown_working(&self) -> impl Iterator<Item = &Arc<ThreadShell>> {
        self.sections.working.iter().filter(|thread| self.working_expanded || self.is_open(thread))
    }

    fn project_of(&self, thread: &ThreadShell) -> Option<&Arc<Project>> {
        self.listed.all.project(thread.project_id.as_deref()?)
    }

    fn project_icon(&self, project: &Project, is_gray: bool, window: &Window, cx: &mut App) -> Div {
        match self.listed.group_of(project) {
            Some(group) => ui::group_icon(project, group, 16., is_gray, &self.images, window, cx),
            None => ui::project_icon(project, 16., is_gray, &self.images, window, cx),
        }
    }

    /// The project's icon, and what it is called here. Folders of a repository have one name.
    fn project(&self, project: &Project, window: &Window, cx: &mut Context<Self>) -> [Div; 2] {
        let group = self.listed.group_of(project);
        let name = group.map_or_else(|| project.title.clone(), |group| group.name_of(project));
        [self.project_icon(project, false, window, cx), ui::cut_off(ui::shared(&name))]
    }

    /// The thread that was not started yet, if its project is listed.
    fn shown_draft(&self) -> Option<&DraftCard> {
        let is_listed = |project: &Arc<Project>| self.listed.shows(project);
        self.draft.as_ref().filter(|draft| draft.project.as_ref().is_none_or(is_listed))
    }

    /// Why nothing is listed, and what would change that. Only the filter needs a reason.
    fn emptiness(&self) -> Option<(SharedString, Limit)> {
        let Sidebar { cards, working, snoozed, settled } = &self.sections;
        let is_empty = cards.is_empty() && working.is_empty() && snoozed.is_empty() && self.shown_draft().is_none();
        // Before anything is known, nothing is missing.
        if !is_empty || self.listed.all.projects.is_empty() {
            return None;
        }
        let because = match (&*self.listed.chosen(), settled.is_empty()) {
            ([], true) if self.listed.is_excluding() => {
                return Some(("No threads in the selected environments".into(), Limit::Environments));
            }
            ([], _) => return None,
            ([only], true) => format!("No threads in {} yet", only.label).into(),
            ([only], false) => format!("No active threads in {}", only.label).into(),
            (_, true) => "No threads in these projects yet".into(),
            (_, false) => "No active threads in these projects".into(),
        };
        Some((because, Limit::Projects))
    }

    fn is_open(&self, thread: &ThreadShell) -> bool {
        self.open.as_ref() == Some(&thread.id)
    }

    fn draft_card(&self, draft: &DraftCard, window: &Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let project = draft.project.as_ref().map(|project| self.project(project, window, cx));
        card_surface("draft", 78., self.open.is_none(), true)
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::OpenDraft)))
            .px(px(10.))
            .pt(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .h(px(16.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .text_color(theme().sidebar_label)
                    .child(pen())
                    .children(project.into_iter().flatten()),
            )
            .child(
                div()
                    .mt(px(4.))
                    .h(px(20.))
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .text_color(fade(theme().foreground, 0.9))
                    .truncate()
                    .child(draft.text.clone()),
            )
    }

    fn title_bar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (bright, hover) = title_button_colors();
        let button = |id, symbol, direction, is_enabled| {
            let (color, hover) = if is_enabled { (bright, hover) } else { (fade(bright, 0.64), transparent_black()) };
            ui::icon_button_on(id, symbol, 28., 14., color, hover)
                // The bar would move the window.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .when(is_enabled, |button| {
                    button
                        .cursor_pointer()
                        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Go(direction))))
                })
        };
        let bar = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(header::HEIGHT))
            .pl(px(AFTER_TOGGLE))
            .on_mouse_down(MouseButton::Left, |_, window, _| window.start_window_move());
        // As in T3 Code, a sidebar that is only there for a moment has no name and no arrows.
        if self.place.is_sheet() {
            return bar;
        }
        bar.child(
            div()
                .relative()
                .top(px(1.))
                .flex_none()
                .w(px(LOGO.0))
                .h(px(LOGO.1))
                .children(self.art.logo.as_ref().map(|logo| img(logo.image.clone()).size_full())),
        )
        .child(
            div()
                .ml(px(4.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(theme().sidebar_title_muted)
                .child("Code"),
        )
        .child(button("back", Icon::ArrowLeft, Direction::Back, self.can_go_back).ml(px(4.)))
        .child(button("forward", Icon::ArrowRight, Direction::Forward, self.can_go_forward))
    }

    fn is_unsent(&self, thread: &ThreadShell) -> bool {
        !self.is_open(thread) && self.unsent.contains(&thread.id)
    }

    /// A row with the thread's project, title, computer, pull request and provider.
    fn card(&self, thread: &Arc<ThreadShell>, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let now = Ts::now();
        let status = Status::of(thread, &self.visits, now);
        let is_open = self.is_open(thread);
        let recedes = status.is_none_or(Status::recedes) && !is_open;
        let is_busy = matches!(status, Some(Status::Working(_) | Status::SettingUp));
        let project = self.project_of(thread).cloned();
        let trailing = match status {
            Some(status) => status_label(status, now).into_any_element(),
            None => time_label(thread, now).into_any_element(),
        };
        let title_color = if recedes { fade(theme().sidebar_text, 0.75) } else { theme().sidebar_text };
        let first_line = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .h(px(16.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().sidebar_label)
            .when(self.is_unsent(thread), |line| line.child(pen()))
            .when_some(project, |line, project| line.children(self.project(&project, window, cx)))
            .when(thread.pinned_at.is_some(), |line| line.child(pin()))
            .child(div().flex_1())
            .child(trailing);
        let environment = self.listed.source(&thread.environment).map(|source| &source.environment);
        let machine = environment.and_then(|environment| environment.platform.machine.as_deref());
        let label = environment.map(|environment| ui::shared(&environment.label)).unwrap_or_default();
        let pull_request = shown_pull_request(thread).map(|pull_request| {
            let (symbol, color) = ui::pull_request_look(pull_request);
            let (id, url) = (thread.id.clone(), pull_request.url.clone());
            div()
                .id("pull-request")
                .cursor_pointer()
                .hover(|style| style.underline())
                // The row would open only the thread, or be dragged.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_mouse_down(MouseButton::Middle, {
                    let url = url.clone();
                    move |_, _, cx| {
                        cx.stop_propagation();
                        url.iter().for_each(|url| cx.open_url(url));
                    }
                })
                .on_click(cx.listener(move |_, event: &ClickEvent, window, cx| {
                    cx.stop_propagation();
                    // Without the keyboard, the window does not hear that a key was let go.
                    let held = if window.is_window_active() { event.modifiers() } else { Modifiers::default() };
                    match &url {
                        Some(url) if held.secondary(cx) || held.shift || held.alt => cx.open_url(url),
                        _ => cx.emit(SidebarEvent::OpenPullRequest(id.clone())),
                    }
                }))
                .flex()
                .flex_none()
                .items_center()
                .gap(px(2.))
                .text_color(color)
                .child(icon(symbol, 12., color))
                .child(SharedString::from(pull_request.number.to_string()))
        });
        let last_line = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .mt(px(2.))
            .h(px(16.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().sidebar_label)
            .child(icon(ui::machine_icon(machine), 14., theme().sidebar_muted))
            .child(ui::cut_off(label).flex_1())
            .when_some(pull_request, ParentElement::child)
            .child(
                div().flex_none().opacity(0.6).child(ui::provider_icon(thread.provider_instance_id.as_deref(), 14.)),
            );
        let title = match self.title_field(thread, cx) {
            Some(field) => field.into_any_element(),
            None => div()
                .h(px(20.))
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(title_color)
                .truncate()
                .child(ui::shared(&thread.title))
                .into_any_element(),
        };
        self.row(thread, 78., is_open, cx)
            .when(recedes && is_busy, |row| row.opacity(0.7).hover(|style| style.opacity(1.)))
            .px(px(10.))
            .pt(px(10.))
            .child(first_line)
            .child(div().mt(px(6.)).child(title))
            .child(last_line)
            .into_any_element()
    }

    /// A project's icon, which may have no color before the pointer is on its row.
    fn quiet_icon(&self, project: Option<&Project>, is_quiet: bool, window: &Window, cx: &mut App) -> Div {
        let tile = div().relative().flex_none().size(px(16.));
        let Some(project) = project else { return tile };
        let icon = self.project_icon(project, false, window, cx);
        if !is_quiet {
            return tile.child(icon);
        }
        let quiet = self.project_icon(project, true, window, cx);
        tile.child(quiet.absolute().inset_0().opacity(0.4).group_hover(ROW_GROUP, |style| style.invisible()))
            .child(icon.absolute().inset_0().invisible().group_hover(ROW_GROUP, |style| style.visible()))
    }

    /// One line for a thread that is settled or snoozed.
    fn line(
        &self,
        thread: &Arc<ThreadShell>,
        time: Div,
        is_settled: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_open = self.is_open(thread);
        let project = self.project_of(thread).cloned();
        let title_color = if is_open { theme().sidebar_text } else { theme().sidebar_label };
        let title = match self.title_field(thread, cx) {
            Some(field) => field.flex_1().mx(px(-4.)).into_any_element(),
            None => ui::cut_off(ui::shared(&thread.title))
                .flex_1()
                .text_size(px(14.))
                .line_height(px(20.))
                .text_color(title_color)
                .when(is_open, |title| title.font_weight(FontWeight::MEDIUM))
                .into_any_element(),
        };
        self.row(thread, 36., is_open, cx)
            .flex_row()
            .items_center()
            .px(px(10.))
            .gap(px(10.))
            .child(self.quiet_icon(project.as_deref(), is_settled || !is_open, window, cx))
            .when(self.is_unsent(thread), |line| line.child(pen()))
            .child(title)
            .when(thread.pinned_at.is_some(), |line| line.child(pin()))
            .child(time)
            .into_any_element()
    }

    fn row(&self, thread: &Arc<ThreadShell>, height: f32, is_open: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = thread.id.clone();
        self.row_surface(thread, height, is_open, cx)
            .on_mouse_down(MouseButton::Left, cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::Open(id.clone()))))
    }

    /// A row that only has the thread's menu so far.
    fn row_surface(
        &self,
        thread: &Arc<ThreadShell>,
        height: f32,
        is_open: bool,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = thread.id.clone();
        let menu = move |_: &mut Self, event: &MouseDownEvent, _: &mut Window, cx: &mut Context<Self>| {
            cx.emit(SidebarEvent::Menu { thread: id.clone(), at: event.position });
        };
        card_surface(SharedString::from(thread.id.clone()), height, is_open, self.is_unsent(thread))
            .group(ROW_GROUP)
            .on_mouse_down(MouseButton::Right, cx.listener(menu))
    }

    fn shelf_header(&self, label: &'static str, count: usize, expanded: bool) -> Stateful<Div> {
        let chevron = if expanded { Icon::ChevronDown } else { Icon::ChevronRight };
        div()
            .id(label)
            .flex()
            .flex_none()
            .items_center()
            .ml(px(2.))
            .w(self.place.row_width() - px(4.))
            .h(px(32.))
            .pl(px(8.))
            .pr(px(8.))
            .gap(px(8.))
            .rounded(px(theme().round(6.)))
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(FontWeight::MEDIUM)
            .text_color(theme().sidebar_muted)
            .hover(|style| style.text_color(theme().sidebar_text))
            .child(div().flex_1().child(label))
            .child(SharedString::from(count.to_string()))
            .child(icon(chevron, 12., theme().sidebar_muted))
    }

    fn list(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = Ts::now();
        let Sidebar { cards, working, snoozed, settled } = &self.sections;
        let mut rows = Vec::with_capacity(cards.len() + self.settled_shown + 8);
        let draft = self.shown_draft().map(|draft| {
            let line = div().absolute().top(px(87.)).left(px(10.)).right(px(10.)).h(px(1.)).bg(theme().sidebar_divider);
            div().relative().flex_none().h(px(96.)).child(self.draft_card(draft, window, cx)).child(line)
        });
        for thread in cards {
            rows.push(self.card(thread, window, cx));
        }
        rows.push(div().flex_1().into_any_element());
        if !working.is_empty() {
            let header = self.shelf_header("Working", working.len(), self.working_expanded).on_click(cx.listener(
                |this, _, _, cx| {
                    this.working_expanded = !this.working_expanded;
                    this._clock = Self::clock(cx);
                    cx.notify();
                },
            ));
            rows.push(header.into_any_element());
            for thread in self.shown_working() {
                rows.push(self.card(thread, window, cx));
            }
        }
        if !snoozed.is_empty() {
            let header = self.shelf_header("Snoozed", snoozed.len(), self.snoozed_expanded).on_click(cx.listener(
                |this, _, _, cx| {
                    this.snoozed_expanded = !this.snoozed_expanded;
                    cx.notify();
                },
            ));
            rows.push(header.into_any_element());
            for thread in snoozed.iter().filter(|thread| self.snoozed_expanded || self.is_open(thread)) {
                rows.push(self.line(thread, wake_label(thread, now), false, window, cx));
            }
        }
        if !settled.is_empty() {
            let header = self.shelf_header("Settled", settled.len(), self.settled_expanded).on_click(cx.listener(
                |this, _, _, cx| {
                    this.settled_expanded = !this.settled_expanded;
                    this.settled_shown = SETTLED_FIRST_PAGE;
                    cx.notify();
                },
            ));
            rows.push(header.into_any_element());
            let shown = if self.settled_expanded { self.settled_shown } else { 0 };
            for (index, thread) in settled.iter().enumerate() {
                if index < shown || self.is_open(thread) {
                    rows.push(self.line(thread, time_label(thread, now), true, window, cx));
                }
            }
            let hidden = settled.len().saturating_sub(shown);
            if self.settled_expanded && hidden > 0 {
                rows.push(self.show_more(hidden.min(SETTLED_PAGE), cx).into_any_element());
            }
        }
        div().id("threads").flex_1().min_h_0().mt(px(4.)).overflow_y_scroll().track_scroll(&self.scroll).child(
            div()
                .flex()
                .flex_col()
                .min_h_full()
                .ml(px(8.))
                .w(self.place.row_width())
                .pt(px(6.))
                .pb(px(4.))
                .gap(px(1.))
                .children(draft)
                .children(self.emptiness().map(|(note, limit)| empty_note(note, limit, cx)))
                .children(spaced(rows, cards.len())),
        )
    }

    /// The search field and the buttons next to it, and below that what the list is limited to.
    fn search_row(&self, window: &Window, cx: &mut Context<Self>) -> Div {
        let chosen = self.listed.chosen();
        let row = div()
            .flex()
            .items_center()
            .h(px(SEARCH))
            .child(self.search_field(window, cx))
            .child(self.filter_button(&chosen, window, cx).ml(px(4.)))
            .child(
                ui::icon_button("new-thread", Icon::SquarePen, BUTTON, 16., theme().sidebar_muted)
                    .cursor_pointer()
                    .on_click(cx.listener(|_, event: &ClickEvent, _, cx| {
                        cx.emit(SidebarEvent::NewThread { is_here: event.modifiers().shift });
                    })),
            );
        let chip = (!chosen.is_empty() && self.emptiness().is_none()).then(|| {
            let names: Vec<_> = chosen.iter().map(|group| &*group.label).collect();
            let chip = ui::outline_button("show-all-projects", icon(Icon::ListFilter, 14., theme().muted))
                .flex_shrink(1.)
                .min_w_0()
                .gap(px(6.))
                .cursor_pointer()
                .child(ui::cut_off(names.join(", ")))
                .child(icon(Icon::X, 14., theme().muted))
                .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ShowAll(Limit::Projects))));
            div().flex().mt(px(4.)).px(px(8.)).child(chip)
        });
        div().flex_none().mt(px(SEARCH_GAP)).ml(px(8.)).w(self.place.row_width()).child(row).children(chip)
    }

    /// Shows the icons of the projects that the list is limited to.
    fn filter_button(&self, chosen: &[&Group], window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let mut picture =
            |group: &Group, side| ui::group_icon(&group.project, group, side, false, &self.images, window, cx);
        let content = match chosen {
            [] => icon(Icon::ListFilter, 16., theme().sidebar_muted).into_any_element(),
            [only] => picture(only, 16.).into_any_element(),
            [first, second, ..] => {
                let second = div()
                    .flex_none()
                    .m(px(-2.))
                    .ml(px(-6.))
                    .p(px(2.))
                    .rounded(px(theme().fixed(5.5)))
                    .bg(theme().sidebar)
                    .child(picture(second, 14.));
                div().flex().flex_none().items_center().child(picture(first, 14.)).child(second).into_any_element()
            }
        };
        let dot = self.listed.is_excluding().then(|| {
            let dot = div().size(px(6.)).rounded(px(theme().circle(6.))).bg(theme().warning);
            let ring = div().absolute().top(px(2.)).right(px(2.)).p(px(2.)).rounded(px(theme().circle(10.)));
            ring.bg(theme().sidebar).child(dot)
        });
        div()
            .id("filter")
            .relative()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(BUTTON))
            .rounded(px(theme().corner(Part::Button, 8.)))
            .cursor_pointer()
            .hover(|style| style.bg(theme().accent))
            .child(content)
            .children(dot)
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Filter)))
    }

    fn show_more(&self, count: usize, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id("show-more")
            .flex()
            .flex_none()
            .items_center()
            .h(px(36.))
            .pl(px(12.))
            .gap(px(12.))
            .rounded(px(theme().round(6.)))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().sidebar_label)
            .hover(|style| style.bg(theme().row_hover))
            .child(icon(Icon::ChevronDown, 12., theme().sidebar_label))
            .child(SharedString::from(format!("Show {count} more")))
            .on_click(cx.listener(|this, _, _, cx| {
                this.settled_shown += SETTLED_PAGE;
                cx.notify();
            }))
    }
}

/// What to call a thread from now on, unless that is nothing new.
fn new_title(old: &str, written: &str) -> Option<Arc<str>> {
    let title = written.trim();
    (!title.is_empty() && title != old).then(|| title.into())
}

/// What a row is on. `is_unsent` is for what the user wrote and did not send.
fn card_surface(id: impl Into<ElementId>, height: f32, is_open: bool, is_unsent: bool) -> Stateful<Div> {
    let hover = if is_unsent { fade(theme().unsent, 0.08) } else { theme().row_hover };
    styled(div(), Part::ThreadRow)
        .id(id)
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .h(px(height))
        .rounded(px(theme().corner(Part::ThreadRow, 6.)))
        .when(is_unsent, |row| row.bg(fade(theme().unsent, 0.04)))
        .when(is_open, |row| {
            row.bg(theme().row_open).when(theme().row_edge.a > 0., |row| {
                row.shadow(vec![BoxShadow {
                    color: theme().row_edge,
                    offset: point(px(0.), px(0.)),
                    blur_radius: px(0.),
                    spread_radius: px(1.),
                    inset: true,
                }])
            })
        })
        .when(!is_open, |row| row.hover(move |style| style.bg(hover)))
}

fn pen() -> impl IntoElement {
    icon(Icon::SquarePen, 12., theme().warning)
}

fn pin() -> impl IntoElement {
    icon(Icon::Pin, 12., fade(theme().sidebar_muted, 0.65))
}

/// Cards stand further apart than the lines of the shelves.
fn spaced(rows: Vec<AnyElement>, cards: usize) -> impl Iterator<Item = AnyElement> {
    rows.into_iter().enumerate().map(move |(index, row)| {
        if index < cards { div().flex_none().pb(px(4.)).child(row).into_any_element() } else { row }
    })
}

fn time_label(thread: &ThreadShell, now: Ts) -> Div {
    div()
        .flex_none()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme().sidebar_label)
        .child(SharedString::from(compact_relative(shown_time(thread), now)))
}

/// How long a thread stays snoozed.
fn wake_label(thread: &ThreadShell, now: Ts) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(theme().link)
        .child(icon(Icon::AlarmClock, 12., theme().link))
        .children(thread.snoozed_until.map(|until| SharedString::from(until_wake(until, now))))
}

fn status_label(status: Status, now: Ts) -> Div {
    let (color, symbol) = ui::status_look(status);
    let since = match status {
        Status::Working(since) | Status::Waiting(since) => since,
        _ => None,
    };
    let label = match since {
        Some(since) => format!("{} {}", status.label(), working_duration(now.since(since))),
        None => status.label().to_owned(),
    };
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .child(symbol)
        .child(SharedString::from(label))
}

impl Render for SidebarView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = self.place.width();
        // Whole pixels of the screen, or there would be a line between two parts.
        let forge_width = (FORGE.0 * window.scale_factor()).round() / window.scale_factor();
        // Next to the page, one part and the border fill the sidebar.
        let parts = ((width - 1.) / forge_width).ceil() as usize;
        let forges = [&self.art.forge, &self.art.mirrored_forge].into_iter().cycle().take(parts).enumerate();
        let forge = forges.filter_map(|(part, forge)| {
            let left = px(part as f32 * forge_width);
            Some(img(forge.as_ref()?.image.clone()).absolute().top_0().left(left).w(px(forge_width)).h(px(FORGE.1)))
        });
        let tiles = |length: f32| 0..(length / GRAIN).ceil() as usize;
        let places = tiles(window.viewport_size().height.into())
            .flat_map(|row| tiles(width).map(move |column| [row, column].map(|tile| px(tile as f32 * GRAIN))));
        let grain = self.art.grain.iter().flat_map(|grain| {
            let image = &grain.image;
            places.clone().map(|[top, left]| img(image.clone()).absolute().top(top).left(left).size(px(GRAIN)))
        });
        let results = self.results(window, cx);
        let base = div().border_r_1().border_color(theme().sidebar_edge).bg(theme().sidebar);
        styled(base.text_color(theme().sidebar_text), Part::Sidebar)
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .overflow_hidden()
            .children(grain)
            .children(forge)
            .child(self.title_bar(cx))
            .child(self.search_row(window, cx))
            .child(results.unwrap_or_else(|| self.list(window, cx).into_any_element()))
            .child(footer(cx))
            // Whatever is clicked there, the keys no longer belong here.
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                if this.is_search_focused(window, cx) {
                    cx.emit(SidebarEvent::LeaveSearch);
                }
            }))
    }
}

/// Hides the sidebar, or shows it again. It lies on top of the sidebar's title bar or the page's.
pub fn toggle(is_open: bool) -> Stateful<Div> {
    let symbol = if is_open { Icon::PanelLeftClose } else { Icon::PanelLeft };
    let (color, hover) = if is_open { title_button_colors() } else { (theme().muted, theme().accent) };
    ui::icon_button_on("toggle-sidebar", symbol, TOGGLE, 16., color, hover)
        .absolute()
        .top(px((header::HEIGHT - TOGGLE) / 2.))
        .left(px(TOGGLE_LEFT))
        .cursor_pointer()
        // The bar below would move the window.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// What a button in the title bar is drawn in, and what is behind it under the pointer.
fn title_button_colors() -> (Hsla, Hsla) {
    (theme().sidebar_title, if theme().has_artwork { fade(WHITE, 0.1) } else { theme().accent })
}

/// Says why the list is empty, with a button that changes that.
fn empty_note(note: SharedString, limit: Limit, cx: &Context<SidebarView>) -> impl IntoElement + use<> {
    let label = match limit {
        Limit::Projects => "Show all projects",
        Limit::Environments => "Show all environments",
    };
    let button = div()
        .id("show-all")
        .px(px(10.))
        .py(px(4.))
        .rounded(px(theme().round(6.)))
        .border_1()
        .border_color(theme().sidebar_divider)
        .cursor_pointer()
        .text_size(px(11.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().sidebar_muted)
        .hover(|style| style.bg(theme().row_hover).text_color(theme().sidebar_text))
        .child(label)
        .on_click(cx.listener(move |_, _, _, cx| cx.emit(SidebarEvent::ShowAll(limit))));
    div()
        .flex()
        .flex_col()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .px(px(8.))
        .py(px(24.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_center()
        .text_color(fade(theme().muted, 0.6))
        .child(note)
        .child(button)
}

fn footer(cx: &mut Context<SidebarView>) -> impl IntoElement {
    let button = |id, symbol| ui::icon_button(id, symbol, 32., 16., theme().sidebar_icon).flex_shrink(1.).min_w_0();
    div()
        .flex()
        .flex_none()
        .items_center()
        .h(px(48.))
        .px(px(8.))
        .gap(px(4.))
        .child(button("settings", Icon::Settings))
        .child(button("pull-requests", Icon::PullRequest))
        .child(button("issues", Icon::CircleDot))
        .child(button("usage", Icon::ChartColumn).on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::Usage))))
        .child(button("whats-new", Icon::Gift))
        .child(div().flex_1())
        .child(
            ui::icon_button("update", Icon::Download, 32., 16., theme().sidebar_text)
                .relative()
                .rounded(px(theme().circle(32.)))
                .bg(theme().sidebar_button)
                .child(
                    div()
                        .absolute()
                        .top(px(6.))
                        .right(px(6.))
                        .size(px(6.))
                        .rounded(px(theme().circle(6.)))
                        .bg(theme().sidebar_text),
                ),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_narrow_window_has_the_sidebar_over_its_page() {
        assert_eq!(Place::new(767., 1., None), Place::Sheet(755.));
        assert_eq!(Place::new(768., 1., None), Place::Docked(208.));
        assert_eq!(Place::new(880., 1., None), Place::Docked(240.));
        assert_eq!(Place::new(1512., 1., None), Place::Docked(256.));
        // With larger text, a window needs more room.
        assert_eq!(Place::new(794., 1.1875, None), Place::Sheet(782.));
        assert_eq!(Place::new(911., 1.1875, None), Place::Sheet(899.));
        assert_eq!(Place::new(912., 1.1875, None), Place::Docked(256.));
    }

    #[test]
    fn a_title_is_only_kept_if_it_is_a_new_one() {
        assert_eq!(new_title("Old", "  New title ").as_deref(), Some("New title"));
        assert_eq!(new_title("Old", "Old "), None);
        assert_eq!(new_title("Old", "  "), None);
    }

    #[test]
    fn a_chosen_width_gives_way_to_the_page() {
        assert_eq!(Place::new(1512., 1., Some(400.)), Place::Docked(400.));
        assert_eq!(Place::new(1000., 1., Some(400.)), Place::Docked(360.));
        assert_eq!(Place::new(768., 1., Some(400.)), Place::Docked(208.));
        assert_eq!(Place::new(1512., 1., Some(20.)), Place::Docked(208.));
        assert_eq!(Place::new(767., 1., Some(400.)), Place::Sheet(755.));
    }
}
