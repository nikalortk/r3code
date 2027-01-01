//! Searching the list. What fits takes the place of the list while there is something in the field.

use std::{sync::Arc, time::Duration};

use gpui::{
    AnyElement, AppContext, BoxShadow, Context, Div, Entity, FontWeight, HighlightStyle, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, ScrollHandle, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledText, Subscription, Task, Window, div, point, prelude::FluentBuilder, px,
};
use r3code_core::{
    model::Author,
    search::{Excerpt, Found, Index, MessageMatch, MessageQuery, Messages},
    sidebar::latest_activity,
    time::{Ts, compact_relative},
};

use super::{ROW_GROUP, SEARCH, SidebarEvent, SidebarView, card_surface};
use crate::{
    assets::{Icon, icon},
    editor::{self, Editor, EditorEvent},
    text::BODY_LINE,
    theme::{Fonts, fade, theme},
    ui,
};

/// How long the user has to stop typing before the server reads through all messages.
const PAUSE: Duration = Duration::from_millis(120);

pub(super) struct Search {
    pub(super) editor: Entity<Editor>,
    /// What was in the field when the results were made.
    typed: SharedString,
    /// What the user searched for before, the last one first.
    recent: Arc<[Arc<str>]>,
    index: Index,
    messages: Option<Messages>,
    /// What the server was asked last, or is about to be.
    asked: Option<Arc<MessageQuery>>,
    progress: Progress,
    found: Vec<Found>,
    /// The thread or the older search that Enter takes, if the user chose one.
    chosen: Option<Arc<str>>,
    /// The pointer shows by itself where it is.
    is_chosen_by_key: bool,
    scroll: ScrollHandle,
    _wait: Task<()>,
    _subscriptions: [Subscription; 3],
}

#[derive(Clone, Copy, PartialEq)]
enum Progress {
    Done,
    Waiting,
    Failed,
}

impl Search {
    pub(super) fn new(recent: &[Arc<str>], window: &mut Window, cx: &mut Context<SidebarView>) -> Self {
        let editor = cx.new(|cx| Editor::line(window, cx));
        let focus = editor.read(cx).focus_handle().clone();
        let _subscriptions = [
            cx.subscribe_in(&editor, window, |this, _, event, _, cx| {
                if matches!(event, EditorEvent::Used) {
                    cx.emit(SidebarEvent::Searching);
                    this.follow_field(cx);
                }
            }),
            cx.on_focus(&focus, window, |_, _, cx| {
                cx.emit(SidebarEvent::Searching);
                cx.notify();
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.search.is_chosen_by_key = false;
                cx.notify();
            }),
        ];
        Self {
            editor,
            typed: SharedString::default(),
            recent: recent.into(),
            index: Index::default(),
            messages: None,
            asked: None,
            progress: Progress::Done,
            found: Vec::new(),
            chosen: None,
            is_chosen_by_key: false,
            scroll: ScrollHandle::new(),
            _wait: Task::ready(()),
            _subscriptions,
        }
    }

    pub(super) fn is_used(&self) -> bool {
        !self.typed.trim().is_empty()
    }

    /// Older searches show until the user types.
    fn shows_recent(&self, window: &Window, cx: &Context<SidebarView>) -> bool {
        self.typed.is_empty() && !self.recent.is_empty() && self.editor.read(cx).is_focused(window)
    }

    /// Where the chosen row is. Without one, it is the first thread, but no older search.
    fn place(&self, shows_recent: bool) -> Option<usize> {
        let chosen = self.chosen.as_ref();
        if shows_recent {
            self.recent.iter().position(|query| Some(query) == chosen)
        } else {
            let place = self.found.iter().position(|found| Some(&found.thread.id) == chosen);
            place.or((!self.found.is_empty()).then_some(0))
        }
    }
}

impl SidebarView {
    /// Whether the keys go to the search field.
    pub fn is_search_focused(&self, window: &Window, cx: &Context<Self>) -> bool {
        self.search.editor.read(cx).is_focused(window)
    }

    pub fn lay_out_again(&mut self, window: &Window, cx: &mut Context<Self>) {
        self.search.editor.update(cx, |editor, cx| editor.lay_out_again(window, cx));
    }

    /// What the user searched for before, the last one first.
    pub fn set_recent(&mut self, recent: &[Arc<str>], cx: &mut Context<Self>) {
        self.search.recent = recent.into();
        cx.notify();
    }

    /// Starts over if something else is in the field now.
    fn follow_field(&mut self, cx: &mut Context<Self>) {
        let editor = self.search.editor.read(cx);
        if editor.draft().text() == &*self.search.typed {
            return;
        }
        let was_used = self.search.is_used();
        self.search.typed = editor.draft().text().to_owned().into();
        self.search.chosen = None;
        self.search.scroll.set_offset(point(px(0.), px(0.)));
        let typed = &self.search.typed;
        self.search.messages.take_if(|messages| !messages.resemble(typed));
        if !was_used {
            self.read_threads();
        }
        self.ask(cx);
        self.find();
        cx.notify();
    }

    /// Follows the threads that are listed, while the user searches them.
    pub(super) fn search_again(&mut self, cx: &mut Context<Self>) {
        if self.search.is_used() {
            self.read_threads();
            self.ask(cx);
            self.find();
        }
    }

    fn read_threads(&mut self) {
        self.search.index = Index::new(&self.listed, &self.sections, std::mem::take(&mut self.search.index));
    }

    fn find(&mut self) {
        let Search { index, typed, messages, .. } = &self.search;
        self.search.found = index.search(typed, messages.as_ref(), Ts::now());
        if !self.search.is_used() {
            self.search.index = Index::default();
        }
    }

    /// Asks the server for messages that fit, once the user stops typing.
    fn ask(&mut self, cx: &mut Context<Self>) {
        let query = MessageQuery::new(&self.search.typed, self.listed.chosen_projects()).map(Arc::new);
        if self.search.asked == query {
            return;
        }
        self.search.asked = query.clone();
        if query.is_none() {
            self.search.messages = None;
            self.search.progress = Progress::Done;
            self.search._wait = Task::ready(());
            cx.emit(SidebarEvent::Search(None));
            return;
        }
        self.search.progress = Progress::Waiting;
        self.search._wait = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PAUSE).await;
            _ = this.update(cx, |_, cx| cx.emit(SidebarEvent::Search(query)));
        });
    }

    /// What the server found in messages. Nobody waits for answers to older searches.
    pub fn set_found(
        &mut self,
        query: &Arc<MessageQuery>,
        matches: Result<Vec<MessageMatch>, String>,
        cx: &mut Context<Self>,
    ) {
        if self.search.asked.as_ref() != Some(query) {
            return;
        }
        self.search.progress = if matches.is_ok() { Progress::Done } else { Progress::Failed };
        let Search { index, chosen, .. } = &self.search;
        self.search.messages = matches.ok().map(|matches| {
            Messages::new(query.text.clone(), matches, index, self.open.as_ref(), chosen.is_some(), Ts::now())
        });
        self.find();
        cx.notify();
    }

    fn write_search(&mut self, query: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.search.editor.update(cx, |editor, cx| {
            editor.set_text(query, window, cx);
            editor.focus(window, cx);
        });
        self.follow_field(cx);
    }

    fn remember_search(&self, cx: &mut Context<Self>) {
        if self.search.is_used() {
            cx.emit(SidebarEvent::Searched(self.search.typed.trim().into()));
        }
    }

    /// Empties the field, and lists everything again.
    fn clear_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.remember_search(cx);
        self.write_search("", window, cx);
    }

    /// Opens a thread. The results stay, in case it was the wrong one.
    fn open_found(&mut self, place: usize, cx: &mut Context<Self>) {
        let Some(found) = self.search.found.get(place) else { return };
        let thread = found.thread.id.clone();
        self.search.is_chosen_by_key = false;
        self.search.chosen = Some(thread.clone());
        self.remember_search(cx);
        cx.emit(SidebarEvent::Open(thread));
        cx.notify();
    }

    fn search_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let shows_recent = self.search.shows_recent(window, cx);
        let count = if shows_recent { self.search.recent.len() } else { self.search.found.len() };
        let place = self.search.place(shows_recent);
        match &*event.keystroke.key {
            "escape" if !self.search.typed.is_empty() => self.clear_search(window, cx),
            // The sidebar itself goes.
            "escape" if self.place.is_sheet() && !shows_recent => return,
            "escape" => cx.emit(SidebarEvent::LeaveSearch),
            "enter" => match place {
                Some(place) if shows_recent => self.write_search(&self.search.recent[place].clone(), window, cx),
                Some(place) => self.open_found(place, cx),
                None => self.remember_search(cx),
            },
            key @ ("up" | "down") if count > 0 => {
                let next = match (place, key) {
                    (None, "up") => count - 1,
                    (None, _) => 0,
                    (Some(place), "up") => (place + count - 1) % count,
                    (Some(place), _) => (place + 1) % count,
                };
                self.choose(next, shows_recent, true, cx);
                self.search.scroll.scroll_to_item(next);
            }
            _ => return,
        }
        cx.stop_propagation();
    }

    fn choose(&mut self, place: usize, is_recent: bool, is_by_key: bool, cx: &mut Context<Self>) {
        let Search { recent, found, .. } = &self.search;
        let chosen = if is_recent { recent.get(place) } else { found.get(place).map(|found| &found.thread.id) };
        let chosen = chosen.cloned();
        // The pointer moves much more often than it comes to another row.
        if self.search.chosen != chosen || self.search.is_chosen_by_key != is_by_key {
            self.search.chosen = chosen;
            self.search.is_chosen_by_key = is_by_key;
            cx.notify();
        }
    }

    pub(super) fn search_field(&self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let is_focused = self.is_search_focused(window, cx);
        let has_text = !self.search.editor.read(cx).draft().text().is_empty();
        let hint = div().absolute().left(px(editor::EDGE)).top(px((SEARCH - 20.) / 2.)).child("Search");
        let line = div()
            .absolute()
            .top(px((SEARCH - BODY_LINE) / 2. - editor::EDGE))
            .left_0()
            .right_0()
            .h(px(BODY_LINE + 2. * editor::EDGE))
            .child(self.search.editor.clone());
        let clear = ui::icon_button("clear-search", Icon::X, 20., 12., theme().sidebar_muted)
            .mr(px(6.))
            .cursor_pointer()
            // The field keeps the caret.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(cx.listener(|this, _, window, cx| this.clear_search(window, cx)));
        div()
            .id("search")
            .flex()
            .items_center()
            .flex_1()
            .min_w_0()
            .h(px(SEARCH))
            .pl(px(8.))
            .gap(px(8. - editor::EDGE))
            .rounded(px(theme().round(8.)))
            .overflow_hidden()
            .text_size(px(14.))
            .line_height(px(20.))
            .text_color(theme().sidebar_muted)
            .cursor_text()
            .map(|field| match is_focused {
                true => field.bg(theme().row_hover).shadow(ring(1., fade(theme().focus, 0.7))),
                false => field.hover(|style| style.bg(theme().row_hover)),
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.search.editor.update(cx, |editor, cx| editor.focus(window, cx));
                }),
            )
            .on_key_down(cx.listener(Self::search_key))
            .child(icon(Icon::Search, 16., theme().sidebar_muted))
            .child(div().relative().flex_1().min_w_0().h_full().when(!has_text, |field| field.child(hint)).child(line))
            .when(has_text, |field| field.child(clear))
    }

    /// What shows instead of the list, if the user is searching.
    pub(super) fn results(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let shows_recent = self.search.shows_recent(window, cx);
        if !shows_recent && !self.search.is_used() {
            return None;
        }
        let place = self.search.place(shows_recent);
        let mut rows: Vec<AnyElement> = Vec::new();
        if shows_recent {
            for (index, query) in self.search.recent.iter().enumerate() {
                rows.push(self.recent_row(index, query, place == Some(index), cx).into_any_element());
            }
            rows.push(forget_button(cx).into_any_element());
        } else {
            let now = Ts::now();
            for (index, found) in self.search.found.iter().enumerate() {
                rows.push(self.found_row(index, found, place == Some(index), now, window, cx));
            }
            if rows.is_empty() {
                let note = match self.search.progress {
                    Progress::Waiting => "Searching thread messages…",
                    Progress::Failed => "Couldn't search thread messages",
                    Progress::Done => "No threads found",
                };
                rows.push(status(note).into_any_element());
            }
        }
        let list = div()
            .id("results")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .mt(px(4.))
            .pl(px(8.))
            .pt(px(6.))
            .pb(px(4.))
            .gap(px(1.))
            .overflow_y_scroll()
            .track_scroll(&self.search.scroll)
            .children(rows);
        Some(list.into_any_element())
    }

    fn recent_row(&self, index: usize, query: &Arc<str>, is_chosen: bool, cx: &mut Context<Self>) -> Stateful<Div> {
        let arrow = icon(Icon::ArrowUpLeft, 14., theme().sidebar_text);
        let arrow = div()
            .flex_none()
            .child(arrow)
            .when(!is_chosen, |arrow| arrow.opacity(0.6).group_hover(ROW_GROUP, |style| style.opacity(1.)));
        let taken = query.clone();
        card_surface(("recent", index), 32., is_chosen, false)
            .group(ROW_GROUP)
            .flex_row()
            .items_center()
            .w(self.place.row_width())
            .px(px(8.))
            .gap(px(8.))
            .text_size(px(14.))
            .line_height(px(20.))
            .cursor_pointer()
            .when(is_chosen && self.search.is_chosen_by_key, |row| row.shadow(ring(2., theme().focus)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.choose(index, true, false, cx)))
            .on_click(cx.listener(move |this, _, window, cx| this.write_search(&taken, window, cx)))
            .child(ui::cut_off(ui::shared(query)).flex_1())
            .child(arrow)
    }

    fn found_row(
        &self,
        index: usize,
        found: &Found,
        is_chosen: bool,
        now: Ts,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let thread = &found.thread;
        let is_settled = thread.is_settled();
        let is_bright = is_chosen || self.is_open(thread);
        let title_color =
            if is_settled && !is_bright { fade(theme().sidebar_label, 0.7) } else { theme().sidebar_text };
        let title = match self.title_field(thread, cx) {
            Some(field) => field.flex_1().mx(px(-4.)).into_any_element(),
            None => ui::cut_off(ui::shared(&thread.title))
                .flex_1()
                .text_color(title_color)
                .when(!is_settled, |title| title.font_weight(FontWeight::MEDIUM))
                .when(is_settled && !is_bright, |title| {
                    title.group_hover(ROW_GROUP, |style| style.text_color(theme().sidebar_text))
                })
                .into_any_element(),
        };
        let pull_request = found.pull_request.as_ref().map(|pull_request| {
            div()
                .flex_none()
                .font_family(Fonts::get(cx).code.clone())
                .text_size(px(12.))
                .text_color(ui::pull_request_look(pull_request).1)
                .child(SharedString::from(format!("#{}", pull_request.number)))
        });
        let time = div()
            .flex()
            .flex_none()
            .justify_end()
            .min_w(px(32.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(fade(theme().muted, 0.55))
            .child(SharedString::from(compact_relative(latest_activity(thread), now)));
        let project = self.project_of(thread).cloned();
        let first_line = div().flex().items_center().gap(px(10.)).child(title).children(pull_request).child(time);
        let text = div().flex().flex_col().flex_1().min_w_0().child(first_line);
        let height = if found.excerpt.is_some() { 44. } else { 36. };
        let id = thread.id.clone();
        self.row_surface(thread, height, is_bright, cx)
            .flex_row()
            .items_center()
            .w(self.place.row_width())
            .px(px(10.))
            .gap(px(10.))
            .text_size(px(14.))
            .line_height(px(20.))
            .cursor_pointer()
            .when(is_chosen && self.search.is_chosen_by_key, |row| row.shadow(ring(2., theme().focus)))
            .on_mouse_move(cx.listener(move |this, _, _, cx| this.choose(index, false, false, cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| {
                    // Others may have come before it since the last frame.
                    if let Some(place) = this.search.found.iter().position(|found| found.thread.id == id) {
                        this.open_found(place, cx);
                    }
                }),
            )
            .child(self.quiet_icon(project.as_deref(), is_settled && !is_bright, window, cx))
            .child(text.children(found.excerpt.as_ref().map(excerpt_line)))
            .into_any_element()
    }
}

/// The part of a message that has the words.
fn excerpt_line(excerpt: &Excerpt) -> Div {
    let (author, color) = match excerpt.author {
        Author::User => ("You:", theme().link),
        _ => ("Agent:", theme().success),
    };
    let look = HighlightStyle {
        color: Some(theme().foreground),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..HighlightStyle::default()
    };
    // Lines would break there.
    let text = excerpt.text.replace(['\n', '\r', '\t'], " ");
    let marks = excerpt.marks.iter().cloned().map(|mark| (mark, look));
    div()
        .flex()
        .gap(px(4.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(fade(theme().muted, 0.85))
        .child(div().flex_none().text_color(color).child(author))
        .child(div().flex_1().min_w_0().truncate().child(StyledText::new(text).with_highlights(marks)))
}

fn forget_button(cx: &mut Context<SidebarView>) -> Div {
    let button = div()
        .id("forget-searches")
        .flex_none()
        .px(px(8.))
        .py(px(4.))
        .rounded(px(theme().round(6.)))
        .cursor_pointer()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(fade(theme().sidebar_muted, 0.75))
        .hover(|style| style.bg(theme().accent).text_color(theme().sidebar_text))
        .child("Clear search history")
        .on_click(cx.listener(|_, _, _, cx| cx.emit(SidebarEvent::ForgetSearches)));
    div().flex().flex_none().mt(px(8.)).pl(px(2.)).child(button)
}

fn status(note: &'static str) -> Div {
    div()
        .flex_none()
        .px(px(8.))
        .py(px(24.))
        .text_size(px(12.))
        .line_height(px(16.))
        .text_center()
        .text_color(theme().sidebar_muted)
        .child(note)
}

/// A line along the inner edge.
fn ring(width: f32, color: Hsla) -> Vec<BoxShadow> {
    let offset = point(px(0.), px(0.));
    vec![BoxShadow { color, offset, blur_radius: px(0.), spread_radius: px(width), inset: true }]
}
