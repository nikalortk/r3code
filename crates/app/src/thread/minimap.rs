//! The marks at the left edge, one for each prompt. A click on one jumps there.

use std::rc::Rc;

use gpui::{
    AnyElement, Bounds, BoxShadow, Context, FontWeight, InteractiveElement, IntoElement, ListOffset, ListState,
    MouseMoveEvent, ParentElement, Pixels, SharedString, StatefulInteractiveElement, Styled, Window, canvas, div, fill,
    point, prelude::FluentBuilder, px, size,
};
use r3code_core::timeline::Kind;

use super::{FADE, ThreadView};
use crate::{
    header,
    theme::{fade, theme},
};

/// Threads with fewer prompts need no map.
const FEWEST: usize = 2;
/// The room it needs next to the column.
const GUTTER: f32 = 48.;
const LEFT: f32 = 32.;
/// The area around the marks that the pointer finds them in, and how far it reaches past the ends.
const WIDTH: f32 = 40.;
const REACH: f32 = 4.;
/// How far apart marks are, and how close together they may get before prompts share them.
const PITCH: f32 = 8.;
const CLOSEST: f32 = 5.;
/// What always stays free above and below the marks.
const FREE: f32 = 236.;
const SHORTEST: f32 = 64.;

/// How the marks are spread.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Rail {
    prompts: usize,
    marks: usize,
    height: f32,
}

impl Rail {
    /// Needs at least two prompts.
    fn new(prompts: usize, window_height: f32) -> Self {
        let height = ((prompts - 1) as f32 * PITCH).min((window_height - FREE).max(SHORTEST));
        let room = (height / CLOSEST) as usize + 1;
        Self { prompts, marks: prompts.min(room.max(2)), height }
    }

    /// The mark nearest to a prompt's own place.
    fn mark_of(self, prompt: usize) -> usize {
        if self.marks == self.prompts {
            return prompt;
        }
        (prompt as f32 / (self.prompts - 1) as f32 * (self.marks - 1) as f32).round() as usize
    }

    /// How far down a mark is.
    fn offset_of(self, mark: usize) -> f32 {
        mark as f32 / (self.marks - 1) as f32 * self.height
    }

    fn prompt_at(self, offset: f32) -> usize {
        ((offset / self.height).clamp(0., 1.) * (self.prompts - 1) as f32).round() as usize
    }
}

impl ThreadView {
    pub(super) fn minimap(&self, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.prompts.len() < FEWEST || self.left < GUTTER {
            return None;
        }
        let window_height = f32::from(window.viewport_size().height);
        let rail = Rail::new(self.prompts.len(), window_height);
        // In the middle of the window, though this view starts below the header.
        let top = (window_height - rail.height) / 2. - header::HEIGHT;
        let pointed = self.pointed.filter(|prompt| *prompt < rail.prompts);
        let area = div()
            .id("minimap")
            .absolute()
            .left(px(LEFT))
            .top(px(top - REACH))
            .w(px((self.left - LEFT).min(WIDTH)))
            .h(px(rail.height + 2. * REACH))
            .cursor_pointer()
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, _, cx| {
                let offset = f32::from(event.position.y) - header::HEIGHT - top;
                this.point_at(Some(rail.prompt_at(offset)), cx);
            }))
            .on_hover(cx.listener(|this, is_inside, _, cx| {
                if !is_inside {
                    this.point_at(None, cx);
                }
            }))
            .on_click(cx.listener(|this, _, _, cx| this.jump(cx)));
        let (list, prompts) = (self.list.clone(), self.prompts.clone());
        let marks = canvas(
            // The list above is laid out by now, so its rows have their places.
            move |_, _, _| in_view(&list, &prompts, rail),
            move |bounds, in_view, window, _| {
                paint(bounds, rail, &in_view, pointed.map(|prompt| rail.mark_of(prompt)), window)
            },
        );
        let map = div()
            .absolute()
            .inset_0()
            .child(area)
            .child(marks.absolute().left(px(LEFT)).top(px(top)).w(px(24.)).h(px(rail.height)))
            .children(pointed.map(|prompt| self.preview(prompt, top + rail.offset_of(rail.mark_of(prompt)))));
        Some(map.into_any_element())
    }

    fn point_at(&mut self, prompt: Option<usize>, cx: &mut Context<Self>) {
        if self.pointed != prompt {
            self.pointed = prompt;
            cx.notify();
        }
    }

    fn jump(&mut self, cx: &mut Context<Self>) {
        let Some(row) = self.pointed.and_then(|prompt| self.prompts.get(prompt)) else { return };
        // The prompt shows below the part that fades out. The first row has that space already.
        let above = if *row == 0 { 0. } else { FADE };
        self.list.scroll_to(ListOffset { item_ix: *row, offset_in_item: px(-above) });
        cx.notify();
    }

    /// The beginning of a prompt and of the last reply to it.
    fn preview(&self, prompt: usize, middle: f32) -> impl IntoElement + use<> {
        /// More than any preview needs. It stands in the middle of this.
        const SPACE: f32 = 200.;
        let start = self.prompts[prompt];
        let end = self.prompts.get(prompt + 1).copied().unwrap_or(self.rows.len());
        let question = match &self.rows[start].kind {
            Kind::Prompt { prompt, .. } => prompt.document.preview(),
            _ => String::new(),
        };
        let reply = self.rows[start..end].iter().rev().find_map(|row| match &row.kind {
            Kind::Block { reply, .. } => Some(reply),
            _ => None,
        });
        let answer = reply
            .and_then(|id| Some(self.timeline.as_ref()?.reply(id)?.document.preview()))
            .filter(|answer| !answer.is_empty());
        let card = div()
            .p(px(12.))
            .rounded(px(theme().round(12.)))
            .border_1()
            .border_color(theme().popover_edge)
            .bg(theme().preview)
            .shadow(vec![BoxShadow {
                color: theme().popover_shadow,
                offset: point(px(0.), px(20.)),
                blur_radius: px(25.),
                spread_radius: px(-5.),
                inset: false,
            }])
            .line_height(px(20.))
            .child(div().truncate().font_weight(FontWeight::MEDIUM).child(match question {
                question if question.is_empty() => "User message".into(),
                question => SharedString::from(question),
            }))
            .when_some(answer, |card, answer| {
                card.child(
                    div()
                        .mt(px(4.))
                        .line_clamp(3)
                        .text_ellipsis()
                        .text_color(theme().muted)
                        .child(SharedString::from(answer)),
                )
            });
        div()
            .absolute()
            .left(px(LEFT + 32.))
            .top(px(middle - SPACE / 2.))
            .w(px(320.))
            .h(px(SPACE))
            .flex()
            .flex_col()
            .justify_center()
            .child(card)
    }
}

/// Which marks stand for a prompt that shows, or whose replies do.
fn in_view(list: &ListState, prompts: &Rc<[usize]>, rail: Rail) -> Vec<bool> {
    let bottom = list.viewport_bounds().bottom();
    let first = list.logical_scroll_top().item_ix;
    let count =
        (first..).take_while(|row| list.bounds_for_item(*row).is_some_and(|bounds| bounds.top() < bottom)).count();
    let mut marks = vec![false; rail.marks];
    for (index, start) in prompts.iter().enumerate() {
        let ends_above = prompts.get(index + 1).is_some_and(|next| *next <= first);
        if !ends_above && *start < first + count {
            marks[rail.mark_of(index)] = true;
        }
    }
    marks
}

fn paint(bounds: Bounds<Pixels>, rail: Rail, in_view: &[bool], pointed: Option<usize>, window: &mut Window) {
    for (mark, is_in_view) in in_view.iter().enumerate() {
        let distance = pointed.map(|pointed| pointed.abs_diff(mark));
        let width = match distance {
            Some(0) => 24.,
            Some(1) => 16.,
            Some(2) => 10.,
            _ => 8.,
        };
        let origin = bounds.origin + point(px(0.), px(rail.offset_of(mark) - 1.));
        let mark = Bounds { origin, size: size(px(width), px(2.)) };
        let opacity = if distance == Some(0) { 0.6 } else { 0.25 };
        window.paint_quad(fill(mark, fade(theme().muted, opacity)).corner_radii(px(theme().fixed(1.))));
        if *is_in_view {
            window.paint_quad(fill(mark, fade(theme().foreground, 0.55)).corner_radii(px(theme().fixed(1.))));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_keep_their_distance_while_there_is_room() {
        let rail = Rail::new(5, 853.);
        assert_eq!(rail, Rail { prompts: 5, marks: 5, height: 32. });
        assert_eq!((0..5).map(|mark| rail.offset_of(mark)).collect::<Vec<_>>(), [0., 8., 16., 24., 32.]);
        assert_eq!([-4., 3., 5., 31., 40.].map(|offset| rail.prompt_at(offset)), [0, 0, 1, 4, 4]);
    }

    #[test]
    fn prompts_of_long_threads_share_marks() {
        let rail = Rail::new(200, 853.);
        assert_eq!((rail.height, rail.marks), (617., 124));
        assert_eq!((rail.mark_of(0), rail.mark_of(199)), (0, 123));
        let steps = (1..200).map(|prompt| rail.mark_of(prompt) - rail.mark_of(prompt - 1));
        assert!(steps.into_iter().all(|step| step <= 1), "no mark is left out");
        assert_eq!(Rail::new(200, 100.).height, SHORTEST);
    }
}
