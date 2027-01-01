//! Dragging the sidebar's edge, and dragging a hidden sidebar back into the window.

use gpui::{
    Context, CursorStyle, DispatchPhase, Div, InteractiveElement, IntoElement, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, ParentElement, Stateful, Styled, Window, canvas, div, prelude::FluentBuilder, px,
    relative,
};
use r3code_core::preferences::Preferences;

use super::Root;
use crate::{
    header,
    sidebar::{self, LEAST_WIDTH},
    theme::theme,
};

/// A pointer that moved no further than this has not dragged anything.
const STILL: f32 = 2.;
/// An edge that is dragged this close to the window's hides the sidebar.
const HIDES_BELOW: f32 = LEAST_WIDTH / 4.;
/// A hidden sidebar comes back once it was dragged this far.
const SHOWS_FROM: f32 = 48.;
/// How wide the edge is for the pointer. Half of it lies over the page.
const EDGE: f32 = 16.;
/// What shows where a hidden sidebar can be dragged from.
const HANDLE: (f32, f32) = (16., 64.);
const HANDLE_LEFT: f32 = 8.;

/// What the user took hold of.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Grip {
    /// The edge between the sidebar and the page.
    Edge,
    /// The handle that is there instead of a hidden sidebar.
    Handle,
}

/// The sidebar follows the pointer until it is let go. Only then does anything of it stay.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Drag {
    grip: Grip,
    /// Where the pointer took hold of it.
    from: f32,
    /// How wide the sidebar was there.
    before: f32,
    most: f32,
    pub width: f32,
    /// Whether the sidebar would be there if the user let go now.
    pub is_open: bool,
    has_moved: bool,
}

impl Drag {
    fn new(grip: Grip, pointer: f32, width: f32, window_width: f32) -> Self {
        let most = sidebar::most_width(window_width);
        let is_open = grip == Grip::Edge;
        let width = width.clamp(LEAST_WIDTH, most);
        Self { grip, from: pointer, before: if is_open { width } else { 0. }, most, width, is_open, has_moved: false }
    }

    fn move_to(&mut self, pointer: f32, window_width: f32) {
        let distance = pointer - self.from;
        self.has_moved |= distance.abs() > STILL;
        let wanted = self.before + distance;
        let width = wanted.clamp(LEAST_WIDTH, self.most);
        match self.grip {
            Grip::Edge => {
                self.is_open = wanted >= HIDES_BELOW;
                // The window can have become narrower meanwhile.
                if width <= self.width || width <= sidebar::most_width(window_width) {
                    self.width = width;
                }
            }
            Grip::Handle => (self.is_open, self.width) = (wanted >= SHOWS_FROM, width),
        }
    }

    /// What the page leaves for the sidebar.
    pub fn shown(&self) -> f32 {
        if self.is_open { self.width } else { 0. }
    }

    /// `clicks` is how many there were in a row, with this one.
    fn finish(self, clicks: usize, preferences: &mut Preferences) {
        match self.grip {
            Grip::Edge => {
                // Two clicks go back to the usual width.
                preferences.sidebar_width = (clicks != 2).then_some(self.width);
                preferences.sidebar_open &= self.is_open || !self.has_moved;
            }
            Grip::Handle if !self.has_moved => preferences.sidebar_open = true,
            Grip::Handle if self.is_open => {
                preferences.sidebar_width = Some(self.width);
                preferences.sidebar_open = true;
            }
            Grip::Handle => {}
        }
    }
}

impl Root {
    fn hold_sidebar(&mut self, grip: Grip, event: &MouseDownEvent, window: &Window, cx: &mut Context<Self>) {
        let window_width = window.viewport_size().width.into();
        self.drag = Some(Drag::new(grip, event.position.x.into(), self.place.width(), window_width));
        cx.stop_propagation();
        cx.notify();
    }

    fn drag_sidebar(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = &mut self.drag else { return };
        cx.stop_propagation();
        if event.pressed_button.is_none() {
            // It was let go where the window could not see it.
            return self.drop_sidebar(window, cx);
        }
        let shown = drag.shown();
        drag.move_to(event.position.x.into(), window.viewport_size().width.into());
        if drag.shown() != shown {
            self.fit_column(window, cx);
            cx.notify();
        }
    }

    fn release_sidebar(&mut self, event: &MouseUpEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut drag) = self.drag.take() else { return };
        cx.stop_propagation();
        drag.move_to(event.position.x.into(), window.viewport_size().width.into());
        let before = self.preferences.clone();
        drag.finish(event.click_count, &mut self.preferences);
        if self.preferences != before {
            // If that fails, only the next start shows the sidebar as it was before.
            _ = self.preferences.store();
        }
        self.fit_column(window, cx);
        cx.notify();
    }

    /// Ends a drag as if it had never begun.
    pub(super) fn drop_sidebar(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() {
            self.fit_column(window, cx);
            cx.notify();
        }
    }

    /// Follows the pointer wherever it goes during a drag. This has to be drawn before everything
    /// that could want the pointer, too.
    pub(super) fn drag_area(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let cursor = self.drag.map(|drag| cursor(drag.grip)).or(self.around.cursor());
        let paint = move |_, (), window: &mut Window, _: &mut _| {
            if let Some(cursor) = cursor {
                window.set_window_cursor_style(cursor);
            }
            // A button can be released before the next frame, so these are always there.
            window.on_mouse_event({
                let view = view.clone();
                move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        _ = view.update(cx, |this, cx| {
                            this.drag_sidebar(event, window, cx);
                            this.drag_edge(event, window, cx);
                        });
                    }
                }
            });
            window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                if phase == DispatchPhase::Capture && event.button == MouseButton::Left {
                    _ = view.update(cx, |this, cx| {
                        this.release_sidebar(event, window, cx);
                        this.release_edge(event, window, cx);
                    });
                }
            });
        };
        canvas(|_, _, _| (), paint).absolute().size_0()
    }

    /// What the user can take hold of. Nothing, while the sidebar lies over the page.
    pub(super) fn grip(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        if self.place.is_sheet() {
            return None;
        }
        // During a drag it stays what it was, whether or not the sidebar shows.
        let grip = if self.preferences.sidebar_open { Grip::Edge } else { Grip::Handle };
        let grip_area = match grip {
            Grip::Edge => edge(self.docked_width(), self.drag.is_some()),
            Grip::Handle => handle(self.drag.is_some()),
        };
        let hold = cx.listener(move |this, event: &MouseDownEvent, window, cx| {
            this.hold_sidebar(grip, event, window, cx);
        });
        Some(grip_area.absolute().occlude().cursor(cursor(grip)).on_mouse_down(MouseButton::Left, hold))
    }
}

fn cursor(grip: Grip) -> CursorStyle {
    match grip {
        Grip::Edge => CursorStyle::ResizeColumn,
        Grip::Handle => CursorStyle::ResizeRight,
    }
}

/// The line between the sidebar and the page is thicker under the pointer. The title bar still
/// moves the window there.
fn edge(sidebar: f32, is_held: bool) -> Stateful<Div> {
    const GROUP: &str = "sidebar-edge";
    let line = div().absolute().top(px(-header::HEIGHT)).bottom_0().left(px(EDGE / 2.)).w(px(2.));
    div()
        .id(GROUP)
        .group(GROUP)
        .top(px(header::HEIGHT))
        .bottom_0()
        .left(px(sidebar - 1. - EDGE / 2.))
        .w(px(EDGE))
        .child(line.map(|line| marked(line, GROUP, is_held)))
}

/// In the middle of the window's edge. It only shows once the pointer is there.
fn handle(is_held: bool) -> Stateful<Div> {
    const GROUP: &str = "sidebar-handle";
    let bar = div().h_full().w(px(HANDLE.0 / 2.)).rounded(px(theme().round(6.)));
    div()
        .id(GROUP)
        .group(GROUP)
        .top(relative(0.5))
        .mt(px(HANDLE.1 / -2.))
        .left(px(HANDLE_LEFT))
        .w(px(HANDLE.0))
        .h(px(HANDLE.1))
        .child(bar.map(|bar| marked(bar, GROUP, is_held)))
}

/// Shows something while it is held, or while the pointer is on what it is for.
pub(super) fn marked(mark: Div, group: &'static str, is_held: bool) -> Div {
    let mark = mark.bg(theme().sidebar_border);
    if is_held { mark } else { mark.invisible().group_hover(group, |style| style.visible()) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: f32 = 1512.;

    /// Takes hold, moves through some places, lets go, and returns what stays of it.
    fn drag(grip: Grip, from: f32, through: &[f32], clicks: usize) -> (Option<f32>, bool) {
        let mut preferences =
            Preferences { sidebar_open: grip == Grip::Edge, sidebar_width: Some(300.), ..Preferences::default() };
        let mut drag = Drag::new(grip, from, 300., WINDOW);
        for pointer in through {
            drag.move_to(*pointer, WINDOW);
        }
        drag.finish(clicks, &mut preferences);
        (preferences.sidebar_width, preferences.sidebar_open)
    }

    #[test]
    fn the_edge_follows_the_pointer_within_limits() {
        // It doesn't jump to the pointer, which seldom hits it in the middle.
        assert_eq!(drag(Grip::Edge, 296., &[310., 396.], 1), (Some(400.), true));
        assert_eq!(drag(Grip::Edge, 300., &[120.], 1), (Some(208.), true));
        assert_eq!(drag(Grip::Edge, 300., &[1500.], 1), (Some(872.), true));
        assert_eq!(drag(Grip::Edge, 300., &[120., 350.], 1), (Some(350.), true));
    }

    #[test]
    fn the_edge_hides_the_sidebar_close_to_the_window_s() {
        assert_eq!(drag(Grip::Edge, 300., &[52.], 1), (Some(208.), true));
        assert_eq!(drag(Grip::Edge, 300., &[51.], 1), (Some(208.), false));
        assert_eq!(drag(Grip::Edge, 300., &[-20., 250.], 1), (Some(250.), true));
    }

    #[test]
    fn clicks_on_the_edge() {
        assert_eq!(drag(Grip::Edge, 300., &[], 1), (Some(300.), true));
        assert_eq!(drag(Grip::Edge, 300., &[], 2), (None, true));
    }

    #[test]
    fn the_handle_brings_the_sidebar_back() {
        // With a click, the sidebar is as wide as before.
        assert_eq!(drag(Grip::Handle, 12., &[14.], 1), (Some(300.), true));
        assert_eq!(drag(Grip::Handle, 12., &[59.], 1), (Some(300.), false));
        assert_eq!(drag(Grip::Handle, 12., &[60.], 1), (Some(208.), true));
        assert_eq!(drag(Grip::Handle, 12., &[412.], 1), (Some(400.), true));
        assert_eq!(drag(Grip::Handle, 12., &[412., 20.], 1), (Some(300.), false));
        assert_eq!(drag(Grip::Handle, 12., &[412., 12.], 1), (Some(300.), false));
    }

    #[test]
    fn a_window_that_gets_narrower_stops_the_edge() {
        let mut drag = Drag::new(Grip::Edge, 300., 300., WINDOW);
        drag.move_to(400., 1000.);
        assert_eq!(drag.shown(), 300.);
        drag.move_to(360., 1000.);
        assert_eq!(drag.shown(), 360.);
    }
}
