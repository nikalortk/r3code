//! Cost or tokens by day or hour, one line per provider, as T3 Code's `UsageProviderChart` draws them.

use gpui::{
    App, Bounds, Context, Div, InteractiveElement, IntoElement, MouseMoveEvent, ParentElement, PathBuilder, Pixels,
    Point, StatefulInteractiveElement, Styled, Window, canvas, div, fill, point, prelude::FluentBuilder, px, size,
};
use r3code_core::usage::{
    Provider,
    chart::{self, Chart},
    format,
};

use super::{Shown, UsageView, provider_color, provider_mark};
use crate::theme::{fade, theme};

const HEIGHT: f32 = 224.;
/// The labels of the values, left of the plot.
const AXIS: f32 = 56.;
const GAP: f32 = 8.;
const TOOLTIP: f32 = 176.;

impl UsageView {
    pub(super) fn chart(
        &self,
        shown: &Shown,
        is_tokens: bool,
        providers: &[Provider],
        width: f32,
        cx: &mut Context<Self>,
    ) -> Div {
        let window = &shown.window;
        let totals = if window.is_hourly() { &shown.usage.hourly } else { &shown.usage.daily };
        let chart = Chart::new(window.periods(), totals, is_tokens, providers);
        let amount = move |value: f64| if is_tokens { format::tokens(value) } else { format::usd(value) };
        let plot_width = width - AXIS - GAP;
        let labels = chart.scale.ticks.iter().map(|&tick| {
            let top = chart.scale.y(tick) as f32 * HEIGHT;
            div()
                .absolute()
                .right_0()
                .top(px(top - 7.))
                .text_size(px(10.))
                .line_height(px(14.))
                .text_color(theme().muted)
                .child(if tick == 0. { "0".to_owned() } else { amount(tick) })
        });
        let axis = div().relative().flex_none().w(px(AXIS)).h(px(HEIGHT)).children(labels);

        let hovered = self.hover.and_then(|at| chart.index_at(f64::from(f32::from(at.x) / plot_width)));
        let plot = self.plot.clone();
        let drawn = chart.clone();
        let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
            plot.set(bounds);
            paint(&drawn, hovered, bounds, window);
        };
        let tooltip = hovered.zip(self.hover).map(|(index, at)| {
            let label = chart.periods.get(index).map_or(String::new(), |period| match &window.until_time {
                Some(until) if window.is_hourly() => format::relative_hour_short(period, until, &self.clock),
                _ => format::day_short(period),
            });
            tooltip(&chart, index, providers, label, amount, at, plot_width)
        });
        let surface = div()
            .id("usage-chart")
            .relative()
            .flex_none()
            .w(px(plot_width))
            .h(px(HEIGHT))
            .child(canvas(|_, _, _| (), paint).size_full())
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let bounds = this.plot.get();
                let local = event.position - bounds.origin;
                let inside = bounds.contains(&event.position);
                let hover = inside.then_some(local);
                if this.hover != hover {
                    this.hover = hover;
                    cx.notify();
                }
            }))
            .on_hover(cx.listener(|this, is_over: &bool, _, cx| {
                if !is_over && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .children(tooltip);

        let name = |index: usize| {
            chart.periods.get(index).map_or(String::new(), |period| {
                let name = if window.is_hourly() {
                    format::hour_short(period, &self.clock)
                } else {
                    format::day_short(period)
                };
                name.to_uppercase()
            })
        };
        let count = chart.periods.len();
        let names = div()
            .flex()
            .justify_between()
            .pl(px(AXIS + GAP))
            .text_size(px(10.))
            .line_height(px(14.))
            .text_color(theme().muted)
            .when(count > 0, |names| names.child(name(0)).child(name(count / 2)).child(name(count - 1)));
        div().flex().flex_col().gap(px(4.)).child(div().flex().gap(px(GAP)).child(axis).child(surface)).child(names)
    }
}

fn paint(chart: &Chart, hovered: Option<usize>, bounds: Bounds<Pixels>, window: &mut Window) {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let at =
        |point: chart::Point| gpui::point(bounds.origin.x + px(point.x as f32), bounds.origin.y + px(point.y as f32));
    for &tick in &chart.scale.ticks {
        let top = (chart.scale.y(tick) as f32 * height).min(height - 1.);
        let line = Bounds::new(point(bounds.origin.x, bounds.origin.y + px(top)), size(bounds.size.width, px(1.)));
        window.paint_quad(fill(line, theme().border));
    }
    for &provider in &chart.series {
        let segments = chart.line(provider, f64::from(width), f64::from(height));
        let Some(first) = segments.first() else { continue };
        let color = provider_color(provider);
        let mut area = PathBuilder::fill();
        let mut line = PathBuilder::stroke(px(2.));
        area.move_to(at(first.from));
        line.move_to(at(first.from));
        for segment in &segments {
            area.cubic_bezier_to(at(segment.to), at(segment.control_a), at(segment.control_b));
            line.cubic_bezier_to(at(segment.to), at(segment.control_a), at(segment.control_b));
        }
        area.line_to(point(bounds.origin.x + px(width), bounds.origin.y + px(height)));
        area.line_to(point(bounds.origin.x, bounds.origin.y + px(height)));
        area.close();
        if let Ok(path) = area.build() {
            window.paint_path(path, fade(color, 0.12));
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, color);
        }
    }
    if let Some(index) = hovered {
        let step = if chart.periods.len() < 2 { 0. } else { width / (chart.periods.len() - 1) as f32 };
        let top = chart::TOP as f32 * height;
        let x = (index as f32 * step).min(width - 1.);
        let line =
            Bounds::new(point(bounds.origin.x + px(x), bounds.origin.y + px(top)), size(px(1.), px(height - top)));
        window.paint_quad(fill(line, theme().muted));
    }
}

/// What each provider used in the period under the pointer.
fn tooltip(
    chart: &Chart,
    index: usize,
    providers: &[Provider],
    label: String,
    amount: impl Fn(f64) -> String,
    at: Point<Pixels>,
    plot_width: f32,
) -> impl IntoElement {
    let column = chart.columns.get(index).copied().unwrap_or_default();
    let rows = providers.iter().map(|&provider| {
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_color(theme().muted)
                    .child(provider_mark(provider, 12.))
                    .child(provider.label()),
            )
            .child(amount(column[provider as usize]))
    });
    let height = 16. + 20. + providers.len() as f32 * 16. + 21.;
    let (x, y) = (f32::from(at.x), f32::from(at.y));
    let left = if x + 12. + TOOLTIP <= plot_width { x + 12. } else { x - 12. - TOOLTIP };
    let top = if y + 12. + height <= HEIGHT { y + 12. } else { y - 12. - height };
    div()
        .absolute()
        .left(px(left.clamp(0., (plot_width - TOOLTIP).max(0.))))
        .top(px(top.clamp(0., (HEIGHT - height).max(0.))))
        .w(px(TOOLTIP))
        .flex()
        .flex_col()
        .px(px(10.))
        .py(px(8.))
        .rounded(px(theme().round(12.)))
        .border_1()
        .border_color(fade(theme().border, 0.5))
        .bg(theme().popover)
        .shadow_lg()
        .text_size(px(12.))
        .line_height(px(16.))
        .child(div().mb(px(4.)).text_color(theme().muted).child(label))
        .children(rows)
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(12.))
                .mt(px(4.))
                .pt(px(4.))
                .border_t_1()
                .border_color(theme().border)
                .child(div().text_color(theme().muted).child("Total"))
                .child(amount(chart.total(index, providers))),
        )
}
