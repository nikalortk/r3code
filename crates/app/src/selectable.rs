//! Text that the user can select. Everything that shows such text says where it is while it is
//! painted, and the thread around it finds out what the pointer is on.

use std::{cell::RefCell, ops::Range, rc::Rc};

use gpui::{
    App, Bounds, CursorStyle, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId,
    LayoutId, LineLayout, Pixels, Point, SharedString, StyledText, TextLayout, Window, point, px, size,
};
use r3code_core::{
    excerpt::{Spot, part_of},
    timeline::RowId,
};

use crate::{
    canvas::{Canvas, paint_selection},
    text::{LINE_END, place_at},
    theme::Fonts,
    thread::Scroll,
};

/// The texts on the screen, as they were painted last.
pub type Regions = Rc<RefCell<Vec<Region>>>;

pub struct Region {
    pub row: RowId,
    /// Which of the row's texts it is.
    pub part: usize,
    content: Content,
    origin: Point<Pixels>,
    /// The part of it that is not cut off.
    pub shown: Bounds<Pixels>,
    /// Set when it scrolls by itself.
    pub scroll: Option<Rc<Scroll>>,
}

enum Content {
    Canvas(Rc<Canvas>),
    Words(TextLayout),
}

impl Region {
    /// The address of the link that a position is on.
    pub fn url_at(&self, position: Point<Pixels>) -> Option<SharedString> {
        match &self.content {
            Content::Canvas(canvas) if self.shown.contains(&position) => canvas.url_at(position - self.origin).cloned(),
            _ => None,
        }
    }

    /// The place in the text that is closest to a position, and how far away it is. With
    /// `is_before`, the letter at the position is behind the place.
    pub fn spot_at(
        &self,
        position: Point<Pixels>,
        is_before: bool,
        window: &Window,
        cx: &App,
    ) -> Option<((f32, f32), Spot)> {
        // What is cut off can't be meant.
        let inside = position.clamp(&self.shown.origin, &self.shown.bottom_right());
        let outside = (f32::from((position.y - inside.y).abs()), f32::from((position.x - inside.x).abs()));
        let (x, y) = (f32::from(inside.x - self.origin.x), f32::from(inside.y - self.origin.y));
        let (distance, spot) = match &self.content {
            Content::Canvas(canvas) => canvas.spot_at((x, y), is_before, window, Fonts::get(cx))?,
            Content::Words(layout) => ((0., 0.), Spot::new(0, place_in(layout, (x, y), is_before))),
        };
        Some(((outside.0 + distance.0, outside.1 + distance.1), spot))
    }
}

/// What makes a text selectable.
#[derive(Clone)]
pub struct Selectable {
    pub regions: Regions,
    pub row: RowId,
    pub part: usize,
    /// What of it is selected.
    pub selected: Option<Range<Spot>>,
    pub scroll: Option<Rc<Scroll>>,
    pub hitboxes: Vec<Hitbox>,
}

impl Selectable {
    /// Takes the places of the texts.
    pub fn prepaint(&mut self, texts: impl Iterator<Item = Bounds<Pixels>>, window: &mut Window) {
        let mask = window.content_mask().bounds;
        self.hitboxes = texts
            .filter(|text| text.intersects(&mask))
            .map(|text| window.insert_hitbox(text, HitboxBehavior::Normal))
            .collect();
    }

    pub fn paint_canvas(&self, canvas: &Rc<Canvas>, bounds: Bounds<Pixels>, window: &mut Window) {
        if !canvas.passages.is_empty() || canvas.text_rects().next().is_some() {
            self.paint(Content::Canvas(canvas.clone()), bounds, window);
        }
    }

    fn paint(&self, content: Content, bounds: Bounds<Pixels>, window: &mut Window) {
        let shown = bounds.intersect(&window.content_mask().bounds);
        if shown.size.width <= px(0.) || shown.size.height <= px(0.) {
            return;
        }
        for hitbox in &self.hitboxes {
            window.set_cursor_style(CursorStyle::IBeam, hitbox);
        }
        let (row, part, scroll) = (self.row.clone(), self.part, self.scroll.clone());
        self.regions.borrow_mut().push(Region { row, part, content, origin: bounds.origin, shown, scroll });
    }
}

/// Plain text that can be selected. It looks like the text of the element around it.
pub struct Words {
    text: StyledText,
    selectable: Selectable,
}

impl Words {
    pub fn new(text: impl Into<SharedString>, selectable: Selectable) -> Self {
        Self { text: StyledText::new(text), selectable }
    }
}

impl Element for Words {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        self.text.request_layout(id, inspector, window, cx)
    }

    fn prepaint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.text.prepaint(id, inspector, bounds, state, window, cx);
        self.selectable.prepaint(std::iter::once(bounds), window);
    }

    fn paint(
        &mut self,
        id: Option<&GlobalElementId>,
        inspector: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut (),
        prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let layout = self.text.layout().clone();
        if let Some(selected) = &self.selectable.selected {
            let len = layout.len();
            let goes_on = selected.end > Spot::new(0, len);
            for line in part_of(0, len, selected).into_iter().flat_map(|part| marks(&layout, &part, goes_on)) {
                paint_selection(Bounds::new(bounds.origin + line.origin, line.size), window);
            }
        }
        self.selectable.paint(Content::Words(layout), bounds, window);
        self.text.paint(id, inspector, bounds, state, prepaint, window, cx);
    }
}

/// A line on the screen.
struct Line {
    layout: std::sync::Arc<gpui::WrappedLineLayout>,
    /// Where the text up to the next line end begins.
    start: usize,
    /// The part of that text on this line.
    part: Range<usize>,
}

impl Line {
    fn shaped(&self) -> &LineLayout {
        &self.layout.unwrapped_layout
    }

    /// Whether there is a line end behind it.
    fn ends(&self) -> bool {
        self.part.end == self.layout.len()
    }
}

fn lines(layout: &TextLayout) -> Vec<Line> {
    let mut lines = Vec::new();
    let mut start = 0;
    for line in layout.line_layouts() {
        let breaks = line.wrap_boundaries().iter().map(|at| line.runs()[at.run_ix].glyphs[at.glyph_ix].index);
        let mut from = 0;
        for end in breaks.chain([line.len()]) {
            lines.push(Line { layout: line.clone(), start, part: from..end });
            from = end;
        }
        start += line.len() + 1;
    }
    lines
}

fn place_in(layout: &TextLayout, (x, y): (f32, f32), is_before: bool) -> usize {
    let lines = lines(layout);
    let index = ((y / f32::from(layout.line_height())).max(0.) as usize).min(lines.len().saturating_sub(1));
    lines.get(index).map_or(0, |line| line.start + place_at(line.shaped(), line.part.clone(), x, is_before))
}

/// The boxes behind a part of the text, one for each line.
fn marks(layout: &TextLayout, selected: &Range<usize>, goes_on: bool) -> Vec<Bounds<Pixels>> {
    let height = layout.line_height();
    let lines = lines(layout);
    let last = lines.len().saturating_sub(1);
    let marks = lines.iter().enumerate().filter_map(|(index, line)| {
        let range = line.start + line.part.start..line.start + line.part.end;
        let (from, to) = (selected.start.max(range.start), selected.end.min(range.end));
        if from > to {
            return None;
        }
        let ends = line.ends() && if index == last { goes_on } else { selected.end > range.end };
        let left = |place: usize| line.shaped().x_for_index(place - line.start);
        let start = if line.part.start == 0 { px(0.) } else { left(range.start) };
        let width = left(to) - left(from) + px(if ends { LINE_END } else { 0. });
        let corner = point(left(from) - start, height * index as f32);
        (width > px(0.)).then(|| Bounds::new(corner, size(width, height)))
    });
    marks.collect()
}
