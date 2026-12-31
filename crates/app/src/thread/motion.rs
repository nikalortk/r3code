//! What moves while an agent works: a light that passes over labels, and marks that turn.
//!
//! Everything moves in steps instead of with every frame, and only while it is drawn at all.

use std::time::{Duration, Instant};

use gpui::{
    App, Context, Div, Hsla, ParentElement, SharedString, Styled, StyledText, Svg, Task, Transformation, Window, div,
    radians,
};

use super::ThreadView;
use crate::{
    text::{self, Type},
    theme::{Fonts, cover, fade, theme},
};

/// How long the light takes to pass, and in how many steps.
const PASS: Duration = Duration::from_millis(2200);
const STEPS: u32 = 30;
/// How wide the light is.
const WIDTH: f32 = 72.;

pub(super) struct Motion {
    started: Instant,
    /// Draws the next step.
    next: Option<Task<()>>,
}

impl Default for Motion {
    fn default() -> Self {
        Self { started: Instant::now(), next: None }
    }
}

impl ThreadView {
    /// How far things have moved. Whatever asks is drawn again with the next step.
    pub(super) fn steps(&mut self, cx: &mut Context<Self>) -> u32 {
        let pause = PASS / STEPS;
        let elapsed = self.motion.started.elapsed();
        let steps = (elapsed.as_nanos() / pause.as_nanos()) as u32;
        if self.motion.next.is_none() {
            let wait = pause * (steps + 1) - elapsed;
            self.motion.next = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                _ = this.update(cx, |this, cx| {
                    this.motion.next = None;
                    cx.notify();
                });
            }));
        }
        steps
    }
}

/// Turns a mark once per second.
pub(super) fn turned(mark: Svg, steps: u32) -> Svg {
    // Five passes take a whole number of seconds.
    let turns = PASS.as_secs_f32() * (steps % (5 * STEPS)) as f32 / STEPS as f32;
    mark.with_transformation(Transformation::rotate(radians(turns.fract() * std::f32::consts::TAU)))
}

/// A light on its way from left to right.
#[derive(Clone, Copy, Debug)]
pub(super) struct Light {
    /// Its left edge, as seen from the left edge of what it passes over.
    left: f32,
    /// How bright it is, by the distance from that edge.
    stops: &'static [(f32, f32)],
}

impl Light {
    /// Passes over an icon and its label, which together are this wide.
    pub fn over_line(steps: u32, width: f32) -> Self {
        const STOPS: [(f32, f32); 7] =
            [(0., 0.), (0.15, 0.12), (0.35, 0.55), (0.5, 1.), (0.65, 0.55), (0.85, 0.12), (1., 0.)];
        Self::new(steps, width + 2. * WIDTH, &STOPS)
    }

    /// Passes over a label. It starts again as soon as it has left.
    pub fn over_label(steps: u32, width: f32) -> Self {
        Self::new(steps, width + WIDTH, &[(0., 0.), (0.5, 1.), (1., 0.)])
    }

    fn new(steps: u32, way: f32, stops: &'static [(f32, f32)]) -> Self {
        Self { left: way * (steps % STEPS) as f32 / STEPS as f32 - WIDTH, stops }
    }

    /// The same light, as seen from further right.
    pub fn from(self, x: f32) -> Self {
        Self { left: self.left - x, ..self }
    }

    fn at(self, x: f32) -> f32 {
        let place = (x - self.left) / WIDTH;
        self.stops.windows(2).find(|part| (part[0].0..part[1].0).contains(&place)).map_or(0., |part| {
            let [(start, from), (end, to)] = [part[0], part[1]];
            from + (to - from) * (place - start) / (end - start)
        })
    }

    /// A color with the light on it, `x` from the left edge.
    pub fn on(self, x: f32, color: Hsla) -> Hsla {
        match self.at(x) {
            0. => color,
            light => cover(color, fade(theme().foreground, light)),
        }
    }
}

/// How wide a label is.
pub(super) fn width_of(label: &str, window: &Window, cx: &App) -> f32 {
    Type::body().shape(label, window, Fonts::get(cx)).width.into()
}

/// A label with a light on it. The light brightens whole letters.
pub(super) fn lit(label: SharedString, light: Light, window: &Window, cx: &App) -> Div {
    let fonts = Fonts::get(cx);
    let line = Type::body().shape(&label, window, fonts);
    let mut runs = Vec::new();
    for (start, letter) in label.char_indices() {
        let end = start + letter.len_utf8();
        let middle = f32::from(line.x_for_index(start) + line.x_for_index(end)) / 2.;
        let color = light.on(middle, theme().muted);
        match runs.last_mut() {
            Some(gpui::TextRun { len, color: before, .. }) if *before == color => *len += end - start,
            _ => runs.push(text::run(end - start, fonts.text(Type::body().weight), color)),
        }
    }
    div().min_w_0().truncate().child(StyledText::new(label).with_runs(runs))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_passes_over_everything() {
        let light = |steps| Light::over_label(steps, 100.);
        assert_eq!((light(0).at(0.), light(0).at(100.)), (0., 0.));
        assert_eq!(light(0).left, light(STEPS).left);
        // In the middle of its way it is as bright as it gets in the middle of the label.
        assert!((light(15).at(50.) - 1.).abs() < 0.001);
        assert!(light(29).at(99.9) > 0.);
        // Over a line it leaves completely before it comes back.
        assert_eq!(Light::over_line(29, 100.).at(100.), 0.);
    }

    fn near(one: Hsla, other: Hsla) -> bool {
        let (one, other) = (gpui::Rgba::from(one), gpui::Rgba::from(other));
        let apart = [one.r - other.r, one.g - other.g, one.b - other.b, one.a - other.a];
        apart.iter().all(|difference| difference.abs() < 0.002)
    }

    #[test]
    fn light_brightens_what_shines_through() {
        let light = Light::over_label(15, 100.);
        assert!(near(light.on(50., theme().muted), theme().foreground));
        assert_eq!(light.on(500., theme().muted), theme().muted);
        let icon = fade(theme().muted, 0.5);
        assert_eq!(light.on(500., icon), icon);
        assert!(near(light.on(50., icon), theme().foreground));
    }
}
