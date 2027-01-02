//! A thread: its prompts, the agent's replies, and the steps in between.
//!
//! Only the rows on the screen are built, from data that was prepared in the background and
//! documents that were laid out once. That keeps scrolling fast however long the thread is.

mod cards;
mod detail;
mod layouts;
mod minimap;
mod motion;
mod pictures;
mod prompt;
mod reply;
mod scroll;
mod selection;
mod steps;

pub use self::{
    layouts::Layouts,
    prompt::size,
    scroll::Scroll,
    selection::{MenuRequest, Selecting},
};

use std::{rc::Rc, sync::Arc, time::Duration};

use gpui::{
    AnyElement, App, Bounds, Context, Div, ElementId, Entity, FollowMode, FontWeight, Hsla, InteractiveElement,
    IntoElement, ListAlignment, ListState, ParentElement, Pixels, Render, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Task, Window, canvas, div, fill, linear_color_stop, linear_gradient, list,
    point, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Asset, Client, Command, ImageRequest, ThreadUpdate},
    markdown::{Block, Document},
    model::Id,
    raster::{Fit, Space},
    sidebar::Rest,
    theme::css::Part,
    time::{Clock, Ts},
    timeline::{Kind, Open, Row, RowId, Timeline, Toggle},
};
use rustc_hash::{FxHashMap, FxHashSet};

use self::{
    detail::{Content, Panel},
    motion::Motion,
    prompt::{Copied, Joins},
    selection::Selection,
};
use crate::{
    assets::{Icon, icon},
    canvas::Canvas,
    composer::{self, Action},
    document::{Layouter, Setting},
    images::{Images, Loaded},
    selectable::Regions,
    theme::{Fonts, fade, theme},
    ui,
};

/// The space between a row's edge and its text.
const INSET: f32 = 4.;
/// Rows fade out over this distance below the header.
const FADE: f32 = 24.;
/// The space between the composer and the window's bottom edge.
pub const COMPOSER_MARGIN: f32 = 20.;
/// What stays free below the last row, next to the composer.
const BELOW: f32 = COMPOSER_MARGIN + 24.;
/// So close to the end there is no button to get there.
const NEAR_END: f32 = 40.;
/// Earlier rows are fetched once fewer than this many are left above.
const HISTORY_ROWS: usize = 30;

pub struct ThreadView {
    client: Client,
    images: Entity<Images>,
    clock: Clock,
    thread: Option<Id>,
    /// The folder that relative paths in replies start from.
    folder: Option<Arc<str>>,
    timeline: Option<Arc<Timeline>>,
    rows: Rc<Vec<Row>>,
    /// Which rows are prompts.
    prompts: Rc<[usize]>,
    /// The prompt whose mark the pointer is on.
    pointed: Option<usize>,
    /// The title of the thread that this one is a side chat of.
    origin: Option<SharedString>,
    /// What the line below the last row says.
    rest: Option<Rest>,
    open: Open,
    list: ListState,
    layouts: Layouts,
    /// Rows whose height will change once their images are there.
    waiting: FxHashSet<RowId>,
    contents: FxHashMap<Id, Content>,
    /// Details of steps that are laid out, and the text of thoughts, by their steps.
    panels: FxHashMap<Id, Rc<Panel>>,
    thoughts: FxHashMap<Id, Rc<Document>>,
    /// How far the parts of a row are scrolled that do so by themselves.
    scrolls: FxHashMap<(RowId, usize), Rc<Scroll>>,
    has_history: bool,
    is_loading_history: bool,
    /// The reply that the pointer is on.
    hovered: Option<Id>,
    /// The prompt whose button has just copied something, and what resets the button.
    copied: Option<(RowId, Copied, Task<()>)>,
    /// The row of the step that the pointer is on.
    pointed_step: Option<usize>,
    /// Whether there is much more below what shows.
    is_away: bool,
    /// How far below the window's upper edge the view begins.
    top: f32,
    /// The column's distance from the left edge.
    left: f32,
    /// The column's width.
    width: f32,
    /// The composer's height, with everything on top of it.
    composer: f32,
    /// Keeps the times that show up to date, this often.
    tick: Option<(Duration, Task<()>)>,
    motion: Motion,
    selection: Option<Selection>,
    /// The texts that show.
    regions: Regions,
}

impl ThreadView {
    pub fn new(client: Client, images: Entity<Images>, top: f32, cx: &mut Context<Self>) -> Self {
        cx.observe(&images, |this, _, cx| this.images_changed(cx)).detach();
        // Rows a little outside of the view are measured before they scroll into it.
        let list = ListState::new(0, ListAlignment::Top, px(1000.));
        Self {
            client,
            images,
            clock: Clock::system(),
            thread: None,
            folder: None,
            timeline: None,
            rows: Rc::default(),
            prompts: Rc::default(),
            pointed: None,
            origin: None,
            rest: None,
            open: Open::default(),
            list,
            layouts: Layouts::default(),
            waiting: FxHashSet::default(),
            contents: FxHashMap::default(),
            panels: FxHashMap::default(),
            thoughts: FxHashMap::default(),
            scrolls: FxHashMap::default(),
            has_history: false,
            is_loading_history: false,
            hovered: None,
            copied: None,
            pointed_step: None,
            is_away: false,
            top,
            left: 0.,
            width: composer::WIDTH,
            composer: composer::HEIGHT,
            tick: None,
            motion: Motion::default(),
            selection: None,
            regions: Regions::default(),
        }
    }

    /// Shows another thread, starting at its end.
    pub fn show(&mut self, thread: Option<Id>, cx: &mut Context<Self>) {
        self.thread = thread;
        self.folder = None;
        self.timeline = None;
        self.rows = Rc::default();
        self.prompts = Rc::default();
        self.pointed = None;
        self.origin = None;
        self.rest = None;
        self.open.clear();
        self.waiting.clear();
        self.contents.clear();
        self.panels.clear();
        self.thoughts.clear();
        self.scrolls.clear();
        self.has_history = false;
        self.is_loading_history = false;
        self.hovered = None;
        self.copied = None;
        self.pointed_step = None;
        self.is_away = false;
        self.selection = None;
        self.tick = None;
        self.list.reset(0);
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    pub fn set_folder(&mut self, folder: Option<Arc<str>>, cx: &mut Context<Self>) {
        if self.folder != folder {
            self.folder = folder;
            cx.notify();
        }
    }

    pub fn set_column(&mut self, left: f32, width: f32, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            self.panels.clear();
            self.list.remeasure();
        }
        self.left = left;
        cx.notify();
    }

    /// Forgets everything that has the colors or the fonts of another theme in it.
    pub fn lay_out_again(&mut self, cx: &mut Context<Self>) {
        self.layouts = Layouts::default();
        self.panels.clear();
        self.list.remeasure();
        cx.notify();
    }

    /// Leaves room for a composer of this height.
    pub fn set_composer(&mut self, height: f32, cx: &mut Context<Self>) {
        if self.composer != height {
            self.composer = height;
            cx.notify();
        }
    }

    pub fn set_origin(&mut self, origin: Option<SharedString>, cx: &mut Context<Self>) {
        if self.origin != origin {
            self.origin = origin;
            self.list.remeasure_items(0..self.rows.len().min(1));
            cx.notify();
        }
    }

    pub fn set_rest(&mut self, rest: Option<Rest>, cx: &mut Context<Self>) {
        if self.rest != rest {
            self.rest = rest;
            self.remeasure_last();
            self.keep_time(cx);
            cx.notify();
        }
    }

    pub fn update(&mut self, update: ThreadUpdate, cx: &mut Context<Self>) {
        if self.thread.as_ref() != Some(&update.id) {
            return;
        }
        self.has_history = update.has_history;
        self.is_loading_history = false;
        self.timeline = Some(update.timeline);
        self.rebuild(cx);
    }

    /// Follows what happens from now on, as after sending a prompt.
    pub fn show_end(&mut self, cx: &mut Context<Self>) {
        self.list.set_follow_mode(FollowMode::Tail);
        cx.notify();
    }

    /// What the composer offers to do.
    pub fn action(&self) -> Action {
        match &self.timeline {
            Some(timeline) if timeline.is_working() => Action::Stop,
            Some(timeline) if timeline.can_resume() => Action::Resume,
            _ => Action::Idle,
        }
    }

    fn toggle(&mut self, toggle: &Toggle, cx: &mut Context<Self>) {
        if !self.open.remove(toggle) {
            self.open.insert(toggle.clone());
        }
        // What was clicked stays where it is.
        self.list.pause_following_tail();
        self.rebuild(cx);
    }

    /// Opens or closes something inside of a row.
    fn toggle_part(&mut self, index: usize, toggle: &Toggle, cx: &mut Context<Self>) {
        if !self.open.remove(toggle) {
            self.open.insert(toggle.clone());
        }
        self.list.pause_following_tail();
        self.list.remeasure_items(index..index + 1);
        cx.notify();
    }

    /// Works out the rows again and tells the list what changed.
    fn rebuild(&mut self, cx: &mut Context<Self>) {
        let Some(timeline) = &self.timeline else { return };
        let rows = timeline.rows(&self.open);
        update_list(&self.list, &self.rows, &rows);
        self.prompts = rows
            .iter()
            .enumerate()
            .filter(|(_, row)| matches!(row.kind, Kind::Prompt { .. }))
            .map(|(index, _)| index)
            .collect();
        self.rows = Rc::new(rows);
        self.follow_rows();
        self.keep_time(cx);
        cx.notify();
    }

    /// Draws again when a time that shows has changed.
    fn keep_time(&mut self, cx: &mut Context<Self>) {
        let counts_seconds = self.rows.iter().any(|row| matches!(&row.kind, Kind::Working { since: Some(_), .. }));
        let pause = match self.rest {
            _ if counts_seconds => Duration::from_secs(1),
            Some(_) => Duration::from_secs(20),
            None => {
                self.tick = None;
                return;
            }
        };
        if self.tick.as_ref().is_some_and(|(current, _)| *current == pause) {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(pause).await;
                if this.update(cx, |_, cx| cx.notify()).is_err() {
                    return;
                }
            }
        });
        self.tick = Some((pause, task));
    }

    fn remeasure_last(&self) {
        let count = self.rows.len();
        self.list.remeasure_items(count.saturating_sub(1)..count);
    }

    fn images_changed(&mut self, cx: &mut Context<Self>) {
        for (index, row) in self.rows.iter().enumerate() {
            if self.waiting.remove(&row.id) {
                self.list.remeasure_items(index..index + 1);
            }
        }
        self.waiting.clear();
        cx.notify();
    }

    /// Asks for what came before while there is still something to scroll through.
    fn load_history(&mut self) {
        let is_near = self.list.logical_scroll_top().item_ix < HISTORY_ROWS;
        if let Some(thread) = &self.thread
            && self.has_history
            && !self.is_loading_history
            && is_near
        {
            self.is_loading_history = true;
            self.client.send(Command::LoadHistory(thread.clone()));
        }
    }

    fn row(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows = self.rows.clone();
        let Some(row) = rows.get(index) else { return div().into_any_element() };
        div()
            .pl(px(self.left))
            .when(index == 0, |line| {
                line.pt(px(FADE)).children(self.origin.clone().map(|origin| origin_line(origin, self.width)))
            })
            .child(
                div().flex().flex_col().w(px(self.width)).pb(px(row.below)).child(self.content(index, row, window, cx)),
            )
            .when_some(self.rest.filter(|_| index + 1 == rows.len()), |line, rest| line.child(rest_line(rest)))
            .into_any_element()
    }

    fn content(&mut self, index: usize, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        match &row.kind {
            Kind::Prompt { prompt, item, open, joins_previous, joins_next, continues_steer } => {
                let joins = Joins { previous: *joins_previous, next: *joins_next, continues_steer: *continues_steer };
                self.prompt(index, row, prompt, item, *open, joins, window, cx)
            }
            Kind::Block { block, reply, is_first } => self.block(index, row, block, reply, *is_first, window, cx),
            Kind::Meta { reply, item, id, after_tools } => self.meta(index, reply, item, id, *after_tools, cx),
            Kind::Interrupted => reply::interrupted(Fonts::get(cx)),
            Kind::Fold { label, toggle, open, created_at, agents } => {
                self.fold(index, label, toggle, *open, *created_at, *agents, cx)
            }
            Kind::Attempt { label, toggle, open } => self.attempt(index, label, toggle, *open, cx),
            Kind::Working { since, compacting } => {
                let steps = compacting.then(|| self.steps(cx));
                reply::working(*since, steps, window, cx)
            }
            Kind::Work { work, created_at, toggle, open, is_running, nested } => {
                self.work(index, &row.id, work, *created_at, toggle, *open, *is_running, *nested, window, cx)
            }
            Kind::Group(group) => self.group(index, group, window, cx),
            Kind::Thinking { toggle, waiting_on, is_live, .. } => {
                self.thinking(index, toggle.as_ref(), *waiting_on, *is_live, window, cx)
            }
            Kind::Details { work, is_running, place } => {
                self.details(index, row, work, *is_running, *place, window, cx)
            }
            Kind::Images(images) => self.viewed_images(index, row, images, window, cx),
            Kind::Compaction(compaction) => {
                let steps = compaction.is_active.then(|| self.steps(cx));
                cards::compaction(compaction, steps, self.selectable(&row.id, 0), window, cx)
            }
            Kind::Subagent(agent) => {
                let steps = if cards::is_busy(agent) { self.steps(cx) } else { 0 };
                cards::subagent(index, agent, steps)
            }
            Kind::MoreSubagents { toggle, count, open } => self.more_subagents(index, toggle, *count, *open, cx),
            Kind::Event { item, inherited } => {
                cards::event(index, item, *inherited, |part| self.selectable(&row.id, part))
            }
            Kind::Page(page) => cards::page(page),
            Kind::Plan { document, toggle, open } => self.plan(index, row, document, toggle, *open, window, cx),
            Kind::Approval(work) => cards::approval(work, self.selectable(&row.id, 0), Fonts::get(cx)),
        }
    }

    /// Lays out a row's document, or finds the layout from before.
    fn canvas(
        &mut self,
        row: &RowId,
        blocks: &[Arc<Block>],
        setting: Setting,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Rc<Canvas> {
        let arrived = self.images.read(cx).arrived();
        if let Some(canvas) = self.layouts.get(blocks, setting.width, arrived) {
            return canvas;
        }
        let fonts = Fonts::get(cx).clone();
        let (thread, folder) = (self.thread.clone(), self.folder.clone());
        let mut images = |source: &str, room| match media(source, thread.as_ref(), folder.as_deref()) {
            Some(asset) => {
                let space = space(room, Fit::Contain, window);
                self.images.update(cx, |images, _| images.get(ImageRequest { asset, space }))
            }
            None => Loaded::Missing,
        };
        let mut layouter = Layouter { window, fonts: &fonts, images: &mut images, setting, leaf: 0 };
        let canvas = Rc::new(layouter.lay_out(blocks));
        if canvas.is_waiting {
            self.waiting.insert(row.clone());
        }
        self.layouts.insert(blocks, setting.width, arrived, canvas.clone());
        canvas
    }

    /// Finds an image for a row, whose height may change once the image is there.
    fn picture(&mut self, row: &RowId, request: ImageRequest, cx: &mut Context<Self>) -> Loaded {
        let loaded = self.images.update(cx, |images, _| images.get(request));
        if matches!(loaded, Loaded::Pending) {
            self.waiting.insert(row.clone());
        }
        loaded
    }

    fn scroll(&mut self, row: &RowId, place: usize) -> Rc<Scroll> {
        self.scrolls.entry((row.clone(), place)).or_default().clone()
    }

    fn time(&self, at: Ts) -> String {
        self.clock.day_aware(at, Ts::now())
    }

    /// Lets rows fade out below the header, and finds out where the list has scrolled to by now.
    fn after_layout(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (view, list, was_away, below) =
            (cx.weak_entity(), self.list.clone(), self.is_away, px(BELOW + self.composer));
        let check = move |_, window: &mut Window, cx: &mut App| {
            let last = list.item_count().checked_sub(1);
            let is_away = last.is_some_and(|last| {
                // A row that is still far away has not been measured.
                let left = list.bounds_for_item(last).map(|row| row.bottom() + below - list.viewport_bounds().bottom());
                !list.is_following_tail() && left.is_none_or(|left| left > px(NEAR_END))
            });
            if is_away != was_away {
                window.defer(cx, move |_, cx| {
                    _ = view.update(cx, |this, cx| {
                        this.is_away = is_away;
                        cx.notify();
                    });
                });
            }
        };
        canvas(check, |bounds, (), window, _| paint_fade(bounds, window))
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(px(FADE))
    }

    fn scroll_to_end(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .absolute()
            .bottom(px(COMPOSER_MARGIN + self.composer + 18.))
            .left(px(self.left))
            .w(px(self.width))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("scroll-to-end")
                    .flex()
                    .items_center()
                    .h(px(24.))
                    .pl(px(8.))
                    .pr(px(8.))
                    .gap(px(5.))
                    .rounded(px(theme().circle(24.)))
                    .border_1()
                    .border_color(fade(theme().border, 0.6))
                    .bg(fade(theme().background, 0.95))
                    .hover(|style| style.bg(theme().accent_on_background))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .occlude()
                    .child(icon(Icon::ChevronDown, 12., theme().muted))
                    .child("Scroll to end")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.list.set_follow_mode(FollowMode::Tail);
                        cx.notify();
                    })),
            )
    }
}

impl Render for ThreadView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.load_history();
        div()
            .relative()
            .size_full()
            .text_size(px(14.))
            .line_height(px(22.75))
            .font_weight(FontWeight::NORMAL)
            .child(self.selection_area(cx))
            .child(list(self.list.clone(), cx.processor(Self::row)).size_full().pb(px(BELOW + self.composer)))
            .child(self.after_layout(cx))
            .children(self.after_rows(cx))
            .children(self.origin.clone().filter(|_| self.rows.is_empty() && self.timeline.is_some()).map(|origin| {
                div().absolute().top(px(FADE)).left(px(self.left)).child(origin_line(origin, self.width))
            }))
            .children(self.minimap(window, cx))
            .when(self.is_away, |view| view.child(self.scroll_to_end(cx)))
    }
}

/// Rows disappear below the header along a curve, not a straight line.
fn paint_fade(bounds: Bounds<Pixels>, window: &mut Window) {
    /// How much of a row shows at which part of the way.
    const CURVE: [(f32, f32); 7] =
        [(0., 0.), (0.1, 0.1), (0.24, 0.3), (0.42, 0.58), (0.62, 0.82), (0.82, 0.96), (1., 1.)];
    let scale = window.scale_factor();
    // Whole pixels, so that no line shows between the parts.
    let y_at = |position: f32| bounds.top() + px((position * f32::from(bounds.size.height) * scale).round() / scale);
    let cover = |shown: f32| fade(theme().background, 1. - shown);
    for part in CURVE.windows(2) {
        let [(start, above), (end, below)] = [part[0], part[1]];
        let area = Bounds::from_corners(point(bounds.left(), y_at(start)), point(bounds.right(), y_at(end)));
        window.paint_quad(fill(
            area,
            linear_gradient(180., linear_color_stop(cover(above), 0.), linear_color_stop(cover(below), 1.)),
        ));
    }
}

/// Says what a side chat knows from the start.
fn origin_line(origin: SharedString, width: f32) -> Div {
    let line = steps::line("origin").child(steps::cell(icon(Icon::MessagesSquare, 16., theme().muted)));
    div().w(px(width)).py(px(4.)).child(
        line.child(div().flex_none().text_color(theme().muted).child("Context from"))
            .child(ui::cut_off(origin).text_color(fade(theme().muted, 0.7))),
    )
}

/// Says that the thread is settled or snoozed. The button does nothing yet.
fn rest_line(rest: Rest) -> Div {
    let symbol = if matches!(rest, Rest::Settled(_)) { Icon::CircleCheck } else { Icon::AlarmClock };
    div()
        .flex()
        .items_center()
        .h(px(24.))
        .px(px(INSET))
        .pb(px(8.))
        .gap(px(6.))
        .child(icon(symbol, 14., theme().muted))
        .child(small(rest.label(Ts::now()), theme().muted))
        .child(small("·", theme().muted))
        .child(small(rest.action(), theme().foreground))
}

/// Small text next to something else.
fn small(text: impl Into<SharedString>, color: Hsla) -> Div {
    div().flex_none().text_size(px(12.)).line_height(px(16.)).text_color(color).child(text.into())
}

fn small_button(id: impl Into<ElementId>, symbol: Icon, color: Hsla) -> Stateful<Div> {
    ui::icon_button(id, symbol, 24., 12., color).rounded(px(theme().corner(Part::Button, 6.)))
}

/// The screen's pixels in an area. Images are made for the most room they ever get, or else every
/// other width of the window would need new ones.
pub fn space((width, height): (f32, f32), fit: Fit, window: &Window) -> Space {
    let scale = window.scale_factor();
    Space { width: (width * scale).round() as u32, height: (height * scale).round() as u32, fit }
}

/// Where an image in a reply comes from.
fn media(source: &str, thread: Option<&Id>, folder: Option<&str>) -> Option<Asset> {
    if source.contains("://") {
        return Some(Asset::Web(source.into()));
    }
    if source.is_empty() || source.starts_with("data:") {
        return None;
    }
    let path = if source.starts_with('/') {
        source.to_owned()
    } else {
        format!("{}/{}", folder?, source.trim_start_matches("./"))
    };
    Some(Asset::MediaFile { thread_id: thread?.clone(), path: path.into() })
}

/// Tells the list which rows are new or gone, and which may have another height. The others keep
/// theirs, and the view stays where it is.
fn update_list(list: &ListState, old: &[Row], new: &[Row]) {
    let shortest = old.len().min(new.len());
    let start = old.iter().zip(new).take_while(|(old, new)| old.id == new.id).count();
    let end =
        old.iter().rev().zip(new.iter().rev()).take(shortest - start).take_while(|(old, new)| old.id == new.id).count();
    if start + end < old.len().max(new.len()) {
        list.splice(start..old.len() - end, new.len() - end - start);
    }
    let kept = (0..start)
        .map(|index| (index, index))
        .chain((0..end).map(|index| (old.len() - end + index, new.len() - end + index)));
    for (before, after) in kept {
        // The first row has more space above, and the last one can have a line below.
        let moved_to_edge = (before == 0) != (after == 0) || (before + 1 == old.len()) != (after + 1 == new.len());
        if old[before] != new[after] || moved_to_edge {
            list.remeasure_items(after..after + 1);
        }
    }
}
