//! Selecting text with the pointer, across everything in the thread, and copying it.

use std::{cmp::Ordering, ops::Range, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    App, ClipboardItem, Context, DispatchPhase, EventEmitter, HitboxBehavior, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Point, SharedString, Styled, Task, Window, canvas, px,
};
use r3code_core::{
    draft::{line_at, word_at},
    excerpt::{self, Spot, excerpt},
    markdown::{Block, Document},
    model::ItemBody,
    timeline::{Kind, Row, RowId, event::Event},
};

use super::{BELOW, Scroll, ThreadView, cards};
use crate::selectable::Selectable;

/// The thread scrolls this often while the pointer is above or below it.
const FRAME: Duration = Duration::from_millis(16);

/// The user begins to select text in the thread, so nothing else is selected any more.
pub struct Selecting;

impl EventEmitter<Selecting> for ThreadView {}

/// The user has pressed the right mouse button in the thread.
pub struct MenuRequest {
    pub at: Point<Pixels>,
    /// The address of the link there.
    pub url: Option<SharedString>,
}

impl EventEmitter<MenuRequest> for ThreadView {}

/// A place in the thread.
#[derive(Clone, Debug, PartialEq)]
struct Caret {
    row: RowId,
    /// Which of the row's texts it is in.
    part: usize,
    spot: Spot,
}

/// The same, but it can be compared for as long as the rows stay the same.
type Place = (usize, usize, Spot);

pub(super) struct Selection {
    anchor: Caret,
    head: Caret,
    /// From the first place to the last one.
    places: Range<Place>,
    drag: Option<Drag>,
}

/// A selection that follows the pointer.
struct Drag {
    /// More than one click selects words, and even more lines.
    clicks: usize,
    /// What the clicks were on, which stays selected.
    start: Range<Caret>,
    pointer: Point<Pixels>,
    /// Scrolls the thread.
    scrolling: Option<Task<()>>,
}

/// One of the texts in a row.
pub(super) enum Source {
    Blocks(Vec<Arc<Block>>),
    Text(Arc<str>),
}

impl Source {
    pub fn text(text: &str) -> Self {
        Self::Text(text.into())
    }

    /// What some clicks select.
    fn unit(&self, spot: Spot, clicks: usize) -> Range<Spot> {
        match self {
            _ if clicks < 2 => spot..spot,
            Self::Blocks(blocks) if clicks == 2 => excerpt::word_in(blocks, spot),
            Self::Blocks(blocks) => excerpt::line_in(blocks, spot),
            Self::Text(text) => {
                let place = text.floor_char_boundary(spot.offset);
                let range = if clicks == 2 { word_at(text, place) } else { line_at(text, place) };
                Spot::new(0, range.start)..Spot::new(0, range.end)
            }
        }
    }

    fn excerpt(&self, range: &Range<Spot>, is_alone: bool) -> String {
        match self {
            Self::Blocks(blocks) => excerpt(blocks, range, is_alone),
            Self::Text(text) => excerpt::part_of(0, text.len(), range)
                .map_or(String::new(), |part| excerpt::slice(text, part).to_owned()),
        }
    }
}

impl ThreadView {
    /// Lets the user select one of the texts in a row.
    pub(super) fn selectable(&self, row: &RowId, part: usize) -> Selectable {
        let selected = self.selection.as_ref().and_then(|selection| {
            let Range { start, end } = &selection.places;
            // Most rows are not near the selection, and only the visible ones ask.
            let index = (start.0..=end.0).find(|index| self.rows.get(*index).is_some_and(|other| other.id == *row))?;
            part_between(&selection.places, index, part)
        });
        let (regions, row) = (self.regions.clone(), row.clone());
        Selectable { regions, row, part, selected, scroll: None, hitboxes: Vec::new() }
    }

    /// Everything in a row that can be selected, with the numbers of the parts in ascending order.
    fn sources(&mut self, row: &Row, window: &Window, cx: &mut Context<Self>) -> Vec<(usize, Source)> {
        let blocks = |document: &Document| Source::Blocks(document.blocks.clone());
        match &row.kind {
            Kind::Prompt { prompt, open, .. } if *open || !prompt.is_folded() => vec![(0, blocks(&prompt.document))],
            Kind::Block { block, .. } => vec![(0, Source::Blocks(vec![block.0.clone()]))],
            Kind::Plan { document, .. } => {
                let (title, blocks) = cards::plan_parts(document);
                vec![(0, Source::Text(title)), (1, Source::Blocks(blocks.to_vec()))]
            }
            Kind::Work { work, .. } => work.detail.iter().map(|message| (0, Source::Text(message.clone()))).collect(),
            Kind::Compaction(compaction) => {
                compaction.failure.iter().map(|failure| (0, Source::Text(failure.clone()))).collect()
            }
            Kind::Event { item, inherited } => {
                let event = Event::of(item, *inherited);
                if !event.is_question {
                    return Vec::new();
                }
                let texts = [Some(event.label), event.detail].into_iter().enumerate();
                texts.filter_map(|(part, text)| Some((part, Source::text(&text?)))).collect()
            }
            Kind::Approval(work) => match &work.item.body {
                ItemBody::Approval(approval) => vec![(0, Source::text(&cards::request(approval)))],
                _ => Vec::new(),
            },
            Kind::Details { work, place, .. } => self.detail_sources(work, *place, window, cx),
            _ => Vec::new(),
        }
    }

    fn place(&self, caret: &Caret) -> Option<Place> {
        let row = self.rows.iter().position(|row| row.id == caret.row)?;
        Some((row, caret.part, caret.spot))
    }

    /// Finds the selection again after the rows have changed. It goes with the rows it began or
    /// ended in.
    pub(super) fn follow_rows(&mut self) {
        let Some(selection) = &self.selection else { return };
        match (self.place(&selection.anchor), self.place(&selection.head)) {
            (Some(anchor), Some(head)) => {
                if let Some(selection) = &mut self.selection {
                    selection.places = anchor.min(head)..anchor.max(head);
                }
            }
            _ => self.selection = None,
        }
    }

    pub fn has_selection(&self) -> bool {
        self.selection.as_ref().is_some_and(|selection| !selection.places.is_empty())
    }

    /// Whether the user has clicked into the thread since doing something else.
    pub fn is_selecting(&self) -> bool {
        self.selection.is_some()
    }

    pub fn deselect(&mut self, cx: &mut Context<Self>) {
        if self.selection.take().is_some() {
            cx.notify();
        }
    }

    pub fn select_all(&mut self, cx: &mut Context<Self>) {
        let (Some(first), Some(last)) = (self.rows.first(), self.rows.last()) else { return };
        let anchor = Caret { row: first.id.clone(), part: 0, spot: Spot::START };
        let head = Caret { row: last.id.clone(), part: usize::MAX, spot: Spot::END };
        cx.emit(Selecting);
        let places = (0, 0, Spot::START)..(self.rows.len() - 1, usize::MAX, Spot::END);
        self.selection = Some(Selection { anchor, head, places, drag: None });
        cx.notify();
    }

    /// What is selected, as Markdown.
    fn selected(&mut self, window: &Window, cx: &mut Context<Self>) -> String {
        let Some(places) = self.selection.as_ref().map(|selection| selection.places.clone()) else {
            return String::new();
        };
        let rows = self.rows.clone();
        let mut parts = Vec::new();
        for (index, row) in rows.iter().enumerate().take(places.end.0 + 1).skip(places.start.0) {
            for (part, source) in self.sources(row, window, cx) {
                let Some(range) = part_between(&places, index, part) else { continue };
                let text = source.excerpt(&range, false);
                if !text.is_empty() {
                    parts.push((source, range, text));
                }
            }
        }
        match parts.as_slice() {
            [(source, range, _)] => source.excerpt(range, true),
            parts => parts.iter().map(|(_, _, text)| &**text).collect::<Vec<_>>().join("\n\n"),
        }
    }

    pub fn copy(&mut self, window: &Window, cx: &mut Context<Self>) {
        let text = self.selected(window, cx);
        if !text.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    /// The place in the thread's text that is closest to a position in the window.
    fn caret_at(&self, position: Point<Pixels>, is_before: bool, window: &Window, cx: &App) -> Option<Caret> {
        let regions = self.regions.borrow();
        let spots = regions.iter().filter_map(|region| {
            let (distance, spot) = region.spot_at(position, is_before, window, cx)?;
            Some((distance, region, spot))
        });
        let (_, region, spot) =
            spots.min_by(|(one, ..), (other, ..)| one.partial_cmp(other).unwrap_or(Ordering::Equal))?;
        Some(Caret { row: region.row.clone(), part: region.part, spot })
    }

    /// What a number of clicks at a place selects.
    fn unit(&mut self, caret: Caret, clicks: usize, window: &Window, cx: &mut Context<Self>) -> Range<Caret> {
        if clicks < 2 {
            return caret.clone()..caret;
        }
        let rows = self.rows.clone();
        let sources = rows.iter().find(|row| row.id == caret.row).map(|row| self.sources(row, window, cx));
        let source = sources.into_iter().flatten().find(|(part, _)| *part == caret.part);
        let Some((_, source)) = source else { return caret.clone()..caret };
        let Range { start, end } = source.unit(caret.spot, clicks);
        Caret { spot: start, ..caret.clone() }..Caret { spot: end, ..caret }
    }

    fn press(&mut self, event: &MouseDownEvent, window: &Window, cx: &mut Context<Self>) {
        cx.emit(Selecting);
        let clicks = event.click_count;
        let Some(caret) = self.caret_at(event.position, clicks > 1, window, cx) else {
            self.deselect(cx);
            return;
        };
        let start = match &self.selection {
            Some(selection) if event.modifiers.shift => selection.anchor.clone()..selection.anchor.clone(),
            _ => self.unit(caret.clone(), clicks, window, cx),
        };
        let clicks = if event.modifiers.shift { 1 } else { clicks };
        let Some(place) = self.place(&start.start) else { return };
        self.selection = Some(Selection {
            anchor: start.start.clone(),
            head: start.start.clone(),
            places: place..place,
            drag: Some(Drag { clicks, start, pointer: event.position, scrolling: None }),
        });
        self.extend(caret, window, cx);
        cx.notify();
    }

    /// Selects from where the drag has begun to another place.
    fn extend(&mut self, caret: Caret, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = self.selection.as_ref().and_then(|selection| selection.drag.as_ref()) else { return };
        let (clicks, start) = (drag.clicks, drag.start.clone());
        let unit = self.unit(caret, clicks, window, cx);
        let is_backwards = self.place(&unit.start) < self.place(&start.start);
        let (anchor, head) = if is_backwards {
            (start.end, unit.start)
        } else if self.place(&unit.end) > self.place(&start.end) {
            (start.start, unit.end)
        } else {
            (start.start, start.end)
        };
        if let Some(selection) = &mut self.selection
            && (selection.anchor != anchor || selection.head != head)
        {
            (selection.anchor, selection.head) = (anchor, head);
            self.follow_rows();
            cx.notify();
        }
    }

    /// Lets the selection end where the pointer is.
    fn follow_pointer(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = self.selection.as_ref().and_then(|selection| selection.drag.as_ref()) else { return };
        let Some(caret) = self.caret_at(drag.pointer, drag.clicks > 1, window, cx) else { return };
        self.extend(caret, window, cx);
    }

    fn drag(&mut self, pointer: Point<Pixels>, window: &Window, cx: &mut Context<Self>) {
        let Some(drag) = self.selection.as_mut().and_then(|selection| selection.drag.as_mut()) else { return };
        drag.pointer = pointer;
        self.follow_pointer(window, cx);
        let drag = self.selection.as_ref().and_then(|selection| selection.drag.as_ref());
        let is_beside_box = drag.and_then(|drag| self.inner_speed(drag)).is_some_and(|(_, speed)| speed != 0.);
        if self.speed(pointer) == 0. && !is_beside_box {
            self.set_scrolling(None);
            return;
        }
        let is_scrolling = self.selection.as_ref().and_then(|selection| selection.drag.as_ref()?.scrolling.as_ref());
        if is_scrolling.is_none() {
            let task = cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(FRAME).await;
                    if this.update(cx, Self::scroll_on).is_err() {
                        return;
                    }
                }
            });
            self.set_scrolling(Some(task));
        }
    }

    fn set_scrolling(&mut self, scrolling: Option<Task<()>>) {
        if let Some(drag) = self.selection.as_mut().and_then(|selection| selection.drag.as_mut()) {
            drag.scrolling = scrolling;
        }
    }

    /// How far to scroll the thread per frame while the pointer is there.
    fn speed(&self, pointer: Point<Pixels>) -> f32 {
        let view = self.list.viewport_bounds();
        speed_outside(pointer.y, view.top()..view.bottom() - px(BELOW + self.composer))
    }

    /// The box in which the drag has begun if it scrolls by itself, and how far to scroll it per
    /// frame while the pointer is there.
    fn inner_speed(&self, drag: &Drag) -> Option<(Rc<Scroll>, f32)> {
        let (start, bottom) = (&drag.start.start, self.list.viewport_bounds().bottom() - px(BELOW + self.composer));
        self.regions.borrow().iter().find_map(|region| {
            let scroll = region.scroll.as_ref().filter(|_| region.row == start.row && region.part == start.part)?;
            let edges = region.shown.top()..region.shown.bottom().min(bottom);
            Some((scroll.clone(), speed_outside(drag.pointer.y, edges)))
        })
    }

    fn scroll_on(&mut self, cx: &mut Context<Self>) {
        let Some(drag) = self.selection.as_ref().and_then(|selection| selection.drag.as_ref()) else { return };
        // The box goes first, and the thread once there is no more in the box.
        let has_moved = self.inner_speed(drag).is_some_and(|(scroll, speed)| scroll.move_by(speed));
        if !has_moved {
            let speed = self.speed(drag.pointer);
            if speed == 0. {
                return;
            }
            self.list.scroll_by(px(speed));
        }
        cx.notify();
    }

    fn release(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(selection) = &mut self.selection else { return };
        if selection.drag.take().is_none() {
            return;
        }
        // Where there is a second clipboard, it holds what was selected last.
        #[cfg(any(target_os = "linux", target_os = "freebsd"))]
        if self.has_selection() {
            let text = self.selected(window, cx);
            if !text.is_empty() {
                cx.write_to_primary(ClipboardItem::new_string(text));
            }
        }
        #[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
        let _ = window;
        cx.notify();
    }

    /// Stands behind everything else in the thread, and gets what no button there wants.
    pub(super) fn selection_area(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let (view, regions) = (cx.weak_entity(), self.regions.clone());
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::Normal),
            move |_, hitbox, window, _| {
                // The rows are painted after this.
                regions.borrow_mut().clear();
                window.on_mouse_event({
                    let view = view.clone();
                    move |event: &MouseDownEvent, phase, window, cx| {
                        if phase != DispatchPhase::Bubble || !hitbox.is_hovered(window) {
                            return;
                        }
                        _ = view.update(cx, |this, cx| match event.button {
                            MouseButton::Left => this.press(event, window, cx),
                            MouseButton::Right => {
                                let at = event.position;
                                let url = this.regions.borrow().iter().find_map(|region| region.url_at(at));
                                cx.emit(MenuRequest { at, url });
                            }
                            _ => {}
                        });
                    }
                });
                window.on_mouse_event({
                    let view = view.clone();
                    move |event: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Bubble && event.dragging() {
                            _ = view.update(cx, |this, cx| this.drag(event.position, window, cx));
                        }
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                    // Also when something else handles it.
                    if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                        _ = view.update(cx, |this, cx| this.release(window, cx));
                    }
                });
            },
        )
        .absolute()
        .size_full()
    }

    /// Text can move away below a pointer that stays where it is.
    pub(super) fn after_rows(&self, cx: &mut Context<Self>) -> Option<impl IntoElement + use<>> {
        self.selection.as_ref()?.drag.as_ref()?;
        let view = cx.weak_entity();
        let check = move |_, (), window: &mut Window, cx: &mut App| {
            window.defer(cx, move |window, cx| {
                _ = view.update(cx, |this, cx| this.follow_pointer(window, cx));
            });
        };
        Some(canvas(|_, _, _| (), check).absolute().size_0())
    }
}

/// What of one text is between two places.
fn part_between(places: &Range<Place>, row: usize, part: usize) -> Option<Range<Spot>> {
    let Range { start, end } = places;
    let at = (row, part);
    if at < (start.0, start.1) || at > (end.0, end.1) {
        return None;
    }
    let from = if at == (start.0, start.1) { start.2 } else { Spot::START };
    let to = if at == (end.0, end.1) { end.2 } else { Spot::END };
    (from < to).then_some(from..to)
}

/// How far to scroll per frame for a pointer above or below what is shown. Further is faster.
fn speed_outside(pointer: Pixels, shown: Range<Pixels>) -> f32 {
    let speed = |distance: Pixels| (f32::from(distance) / 6.).clamp(1., 40.);
    if pointer < shown.start {
        -speed(shown.start - pointer)
    } else if pointer > shown.end {
        speed(pointer - shown.end)
    } else {
        0.
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selections_cover_whole_texts_in_between() {
        let spot = |offset| Spot::new(0, offset);
        let places = (2, 1, spot(4))..(4, 0, spot(7));
        let part = |row, part| part_between(&places, row, part);
        assert_eq!((part(1, 0), part(2, 0), part(4, 1)), (None, None, None));
        assert_eq!(part(2, 1), Some(spot(4)..Spot::END));
        assert_eq!(part(3, 9), Some(Spot::START..Spot::END));
        assert_eq!(part(4, 0), Some(Spot::START..spot(7)));
        let inside = (2, 1, spot(4))..(2, 1, spot(6));
        assert_eq!(part_between(&inside, 2, 1), Some(spot(4)..spot(6)));
        assert_eq!(part_between(&((2, 1, spot(4))..(2, 1, spot(4))), 2, 1), None);
    }

    #[test]
    fn clicks_on_plain_text() {
        let source = Source::text("one two\nthree");
        assert_eq!(source.unit(Spot::new(0, 5), 1), Spot::new(0, 5)..Spot::new(0, 5));
        assert_eq!(source.unit(Spot::new(0, 5), 2), Spot::new(0, 4)..Spot::new(0, 7));
        assert_eq!(source.unit(Spot::new(0, 5), 3), Spot::new(0, 0)..Spot::new(0, 7));
        assert_eq!(source.excerpt(&(Spot::new(0, 4)..Spot::END), true), "two\nthree");
    }

    #[test]
    fn scrolls_only_outside_and_faster_further_away() {
        let speed = |pointer: f32| speed_outside(px(pointer), px(100.)..px(200.));
        assert_eq!([speed(100.), speed(150.), speed(200.)], [0.; 3]);
        assert_eq!((speed(99.), speed(201.)), (-1., 1.));
        assert_eq!((speed(40.), speed(260.)), (-10., 10.));
        assert_eq!((speed(-5000.), speed(5000.)), (-40., 40.));
    }
}
