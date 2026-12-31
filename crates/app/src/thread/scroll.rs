//! Parts of a row that are too tall to show at once.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, DispatchPhase, Element, ElementId, GlobalElementId, Hitbox,
    HitboxBehavior, InspectorElementId, IntoElement, LayoutId, Pixels, ScrollEvent, Style, Window, fill, point, px,
    size,
};

use crate::{
    canvas::{Canvas, CanvasElement},
    selectable::Selectable,
    theme::theme,
};

/// How far a part is scrolled. Kept while the part itself comes and goes.
#[derive(Debug, Default)]
pub struct Scroll {
    offset: Cell<f32>,
    /// The furthest it could go the last time it showed.
    furthest: Cell<f32>,
    moved_at: Cell<Option<Instant>>,
}

impl Scroll {
    /// Fits the scroll to its content. While more is added at the end, the end stays in view.
    fn fit(&self, furthest: f32, is_live: bool) {
        let was_at_end = self.offset.get() >= self.furthest.replace(furthest) - 4.;
        self.offset.set(if is_live && was_at_end { furthest } else { self.offset.get().clamp(0., furthest) });
    }

    /// Scrolls down, or up with a negative distance. Returns whether there was room for that.
    pub fn move_by(&self, distance: f32) -> bool {
        let offset = (self.offset.get() + distance).clamp(0., self.furthest.get());
        self.offset.replace(offset) != offset
    }

    /// Returns whether the wheel's movement ends here. What is left at an end moves the thread,
    /// but not within the same swipe.
    fn wheel(&self, delta: f32, now: Instant) -> bool {
        let offset = (self.offset.get() - delta).clamp(0., self.furthest.get());
        let is_same_swipe = self.moved_at.get().is_some_and(|at| now - at < Duration::from_millis(150));
        if offset == self.offset.get() && !is_same_swipe {
            return false;
        }
        self.offset.set(offset);
        self.moved_at.set(Some(now));
        true
    }
}

/// Shows a document that scrolls by itself once it is taller than some height.
pub struct ScrollBox {
    scroll: Rc<Scroll>,
    canvas: Rc<Canvas>,
    height: f32,
    selectable: Option<Selectable>,
}

impl ScrollBox {
    /// With `is_live`, the end stays in view while more is added to it.
    pub fn new(scroll: Rc<Scroll>, canvas: Rc<Canvas>, tallest: f32, is_live: bool) -> Self {
        let height = canvas.height.min(tallest);
        scroll.fit(canvas.height - height, is_live);
        Self { scroll, canvas, height, selectable: None }
    }

    /// Lets the user select the text.
    pub fn selectable(self, selectable: Selectable) -> Self {
        Self { selectable: Some(Selectable { scroll: Some(self.scroll.clone()), ..selectable }), ..self }
    }
}

impl Element for ScrollBox {
    type RequestLayoutState = ();
    type PrepaintState = (AnyElement, Hitbox);

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let size = size(px(self.canvas.width).into(), px(self.height).into());
        let style = Style { size, flex_shrink: 0., ..Style::default() };
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> (AnyElement, Hitbox) {
        let hitbox = window.insert_hitbox(bounds, HitboxBehavior::Normal);
        let content = CanvasElement::new(self.canvas.clone());
        let mut content = match self.selectable.take() {
            Some(selectable) => content.selectable(selectable).into_any_element(),
            None => content.into_any_element(),
        };
        let space = size(AvailableSpace::MaxContent, AvailableSpace::MaxContent);
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            content.prepaint_as_root(bounds.origin - point(px(0.), px(self.scroll.offset.get())), space, window, cx);
        });
        (content, hitbox)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        (content, hitbox): &mut (AnyElement, Hitbox),
        window: &mut Window,
        cx: &mut App,
    ) {
        window.with_content_mask(Some(ContentMask { bounds }), |window| content.paint(window, cx));
        let furthest = self.scroll.furthest.get();
        if furthest <= 0. {
            return;
        }
        if hitbox.is_hovered(window) {
            const WIDTH: f32 = 4.;
            let length = (self.height * self.height / self.canvas.height).max(24.);
            let top = (self.height - length) * self.scroll.offset.get() / furthest;
            let origin = bounds.top_right() + point(px(-WIDTH - 1.), px(top));
            let thumb = Bounds::new(origin, size(px(WIDTH), px(length)));
            window.paint_quad(fill(thumb, theme().scroll_thumb).corner_radii(px(theme().circle(WIDTH))));
        }
        let (scroll, hitbox, view) = (self.scroll.clone(), hitbox.clone(), window.current_view());
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            // The list around it would otherwise be asked first.
            if phase != DispatchPhase::Capture || !hitbox.should_handle_scroll(window) {
                return;
            }
            let delta = event.delta.pixel_delta(px(20.));
            if delta.y.abs() > delta.x.abs() && scroll.wheel(delta.y.into(), Instant::now()) {
                cx.notify(view);
                cx.stop_propagation();
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at_end() -> Scroll {
        let scroll = Scroll::default();
        scroll.fit(100., false);
        assert!(scroll.wheel(-400., Instant::now()));
        scroll
    }

    #[test]
    fn a_wheel_moves_the_thread_once_the_part_is_at_its_end() {
        let scroll = at_end();
        let now = Instant::now();
        assert_eq!(scroll.offset.get(), 100.);
        assert!(scroll.wheel(-10., now), "the same swipe stops at the end");
        assert!(!scroll.wheel(-10., now + Duration::from_millis(500)));
        assert!(scroll.wheel(10., now + Duration::from_millis(500)));
        assert_eq!(scroll.offset.get(), 90.);
    }

    #[test]
    fn a_selection_scrolls_up_to_the_end() {
        let scroll = at_end();
        assert!(!scroll.move_by(5.));
        assert!(scroll.move_by(-30.));
        assert_eq!(scroll.offset.get(), 70.);
        assert!(!Scroll::default().move_by(1.));
    }

    #[test]
    fn live_parts_follow_their_end() {
        let scroll = at_end();
        scroll.fit(150., true);
        assert_eq!(scroll.offset.get(), 150.);
        scroll.wheel(50., Instant::now());
        scroll.fit(200., true);
        assert_eq!(scroll.offset.get(), 100.);
        scroll.fit(20., false);
        assert_eq!(scroll.offset.get(), 20.);
    }
}
