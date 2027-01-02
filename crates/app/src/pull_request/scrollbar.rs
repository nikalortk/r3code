//! Shows how far a list has scrolled, at its right edge.

use gpui::{
    App, Bounds, DispatchPhase, Hitbox, HitboxBehavior, IntoElement, ListOffset, ListState, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Styled, Window, canvas, fill, point, px, size,
};

use crate::theme::theme;

const WIDTH: f32 = 6.;
/// Where the pointer can grab it.
const GRIP: f32 = 12.;
const SHORTEST: f32 = 24.;

/// How tall each row about is. Rows that were never on the screen have no height yet.
pub type Heights = Vec<f32>;

/// The thumb in a list this tall: where it begins, and how long it is.
fn thumb(heights: &[f32], top: (usize, f32), height: f32) -> Option<(f32, f32)> {
    let whole: f32 = heights.iter().sum();
    if whole <= height || height <= 0. {
        return None;
    }
    let above: f32 = heights.iter().take(top.0).sum::<f32>() + top.1;
    let length = (height * height / whole).max(SHORTEST).min(height);
    let part = (above / (whole - height)).clamp(0., 1.);
    Some(((height - length) * part, length))
}

/// The row, and how far into it, that is at the top when the thumb begins there.
fn target(heights: &[f32], at: f32, height: f32) -> (usize, f32) {
    let whole: f32 = heights.iter().sum();
    let length = (height * height / whole.max(1.)).max(SHORTEST).min(height);
    let mut left = (at / (height - length).max(1.)).clamp(0., 1.) * (whole - height).max(0.);
    for (index, row) in heights.iter().enumerate() {
        if left < *row {
            return (index, left);
        }
        left -= row;
    }
    (heights.len(), 0.)
}

/// What is known of the rows' heights now, with `usual` for those that are not.
pub fn heights(list: &ListState, usual: impl Fn(usize) -> f32) -> Heights {
    let known = |index| list.bounds_for_item(index).map(|bounds| f32::from(bounds.size.height));
    (0..list.item_count()).map(|index| known(index).unwrap_or_else(|| usual(index))).collect()
}

pub fn scrollbar(list: ListState, heights: Heights) -> impl IntoElement {
    let paint = move |bounds: Bounds<Pixels>, hitbox: Hitbox, window: &mut Window, _: &mut App| {
        let top = list.logical_scroll_top();
        let height = f32::from(bounds.size.height);
        let Some((begin, length)) = thumb(&heights, (top.item_ix, f32::from(top.offset_in_item)), height) else {
            return;
        };
        let origin = bounds.top_right() + point(px(-WIDTH), px(begin));
        let place = Bounds::new(origin, size(px(WIDTH), px(length)));
        window.paint_quad(fill(place, theme().scroll_thumb).corner_radii(px(theme().circle(WIDTH))));
        drag(&list, heights, bounds, (begin, length), hitbox, window);
    };
    canvas(|bounds, window, _| window.insert_hitbox(bounds, HitboxBehavior::BlockMouseExceptScroll), paint)
        .absolute()
        .top_0()
        .bottom_0()
        .right_0()
        .w(px(GRIP))
}

/// Lets the user move the thumb, or click where it should be.
fn drag(
    list: &ListState,
    heights: Heights,
    bounds: Bounds<Pixels>,
    (begin, length): (f32, f32),
    hitbox: Hitbox,
    window: &mut Window,
) {
    let view = window.current_view();
    let height = f32::from(bounds.size.height);
    let go = move |list: &ListState, heights: &[f32], begin: f32| {
        let (item_ix, offset) = target(heights, begin, height);
        list.scroll_to(ListOffset { item_ix, offset_in_item: px(offset) });
    };
    let (pressed, known) = (list.clone(), heights.clone());
    window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || event.button != MouseButton::Left || !hitbox.is_hovered(window) {
            return;
        }
        let at = f32::from(event.position.y - bounds.top());
        if !(begin..begin + length).contains(&at) {
            go(&pressed, &known, at - length / 2.);
        }
        pressed.scrollbar_drag_started();
        cx.stop_propagation();
        cx.notify(view);
    });
    let moved = list.clone();
    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
        if phase == DispatchPhase::Capture && moved.is_scrollbar_dragging() && event.dragging() {
            let at = f32::from(event.position.y - bounds.top());
            go(&moved, &heights, at - length / 2.);
            cx.stop_propagation();
            cx.notify(view);
        }
    });
    let released = list.clone();
    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, _| {
        if phase == DispatchPhase::Capture && released.is_scrollbar_dragging() {
            released.scrollbar_drag_ended();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thumb_shows_which_part_is_in_view() {
        let heights = [100., 300., 400.];
        assert_eq!(thumb(&heights, (0, 0.), 200.), Some((0., 50.)));
        assert_eq!(thumb(&heights, (1, 200.), 200.), Some((75., 50.)), "half of what there is to scroll");
        assert_eq!(thumb(&heights, (2, 200.), 200.), Some((150., 50.)));
        assert_eq!(thumb(&heights, (0, 0.), 800.), None, "all of it fits");
    }

    #[test]
    fn moving_the_thumb_finds_the_row() {
        let heights = [100., 300., 400.];
        assert_eq!(target(&heights, 0., 200.), (0, 0.));
        assert_eq!(target(&heights, 75., 200.), (1, 200.));
        assert_eq!(target(&heights, 500., 200.), (2, 200.));
    }
}
