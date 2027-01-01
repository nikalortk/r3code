//! What the agents cost, or how many tokens they used, in the window.

use gpui::{
    Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use r3code_core::usage::{CategoryCost, Metric, ModelTotals, PeriodTotals, Provider, SpeedCost, Tokens, format};

use super::{Breakdown, Shown, UsageView, heading, ink, provider_color, provider_mark, segmented};
use crate::{
    assets::{Icon, icon},
    theme::theme,
    ui,
};

/// The left column is no wider than this.
const FIGURES: f32 = 288.;
const GAP: f32 = 24.;

/// A part of a bar that shares out a whole.
struct Part {
    label: &'static str,
    value: f64,
    color: Hsla,
}

impl UsageView {
    pub(super) fn overview(&self, shown: &Shown, width: f32, window: &Window, cx: &mut Context<Self>) -> Div {
        let usage = &shown.usage;
        let is_tokens = self.preferences.metric == Metric::Tokens;
        let dim = if self.is_dim() { 0.4 } else { 1. };
        let is_wide = f32::from(window.viewport_size().width) >= 1024.;
        let amount = move |cost: f64, tokens: f64| if is_tokens { format::tokens(tokens) } else { format::usd(cost) };
        let active = usage.active_providers();
        let mut ranked = active.clone();
        let value = |provider: &Provider| {
            usage.provider(*provider).map_or(0., |totals| if is_tokens { totals.tokens } else { totals.cost })
        };
        ranked.sort_by(|a, b| value(b).total_cmp(&value(a)));

        let messages = shown.summary.messages(&self.preferences.hidden_providers);
        let messages = messages.into_iter().map(|message| div().text_color(theme().muted).child(message));

        let sessions = sessions(usage.sessions);
        let unpriced = usage.quality.unpriced_share;
        let about = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().muted)
            .child(div().opacity(dim).child(sessions))
            .when(!is_tokens, |about| about.child(" · API estimate"))
            .when(!is_tokens && unpriced > 0., |about| {
                let note = format!("API estimate excludes {} unpriced records.", format::percent(unpriced, 1));
                about.child(hint("unpriced", note))
            });
        let figure = div()
            .text_size(px(36.))
            .line_height(px(40.))
            .font_weight(FontWeight::SEMIBOLD)
            .opacity(dim)
            .child(amount(usage.cost, usage.tokens));
        let providers = ranked.iter().map(|&provider| {
            let totals = usage.provider(provider);
            let (cost, tokens) = totals.map_or((0., 0.), |totals| (totals.cost, totals.tokens));
            let share = totals.map_or(0., |totals| if is_tokens { totals.token_share } else { totals.cost_share });
            let share = if is_tokens {
                format!("{} of tokens · {}", format::percent(share, 1), format::usd(cost))
            } else {
                let noun = if tokens.round() == 1. { "token" } else { "tokens" };
                format!("{} of cost · {} {noun}", format::percent(share, 1), format::tokens(tokens))
            };
            let name = div().flex().min_w_0().items_baseline().gap(px(6.)).child(ui::cut_off(provider.label())).child(
                div()
                    .flex_none()
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .text_color(theme().muted)
                    .opacity(dim)
                    .child(self::sessions(totals.map_or(0, |totals| totals.sessions))),
            );
            let label = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(div().flex_none().size(px(8.)).rounded(px(4.)).bg(provider_color(provider)))
                .child(provider_mark(provider, 16.))
                .child(name);
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(
                    div().flex().items_center().justify_between().gap(px(16.)).child(label).child(
                        div().flex_none().font_weight(FontWeight::MEDIUM).opacity(dim).child(amount(cost, tokens)),
                    ),
                )
                .child(
                    div().text_size(px(12.)).line_height(px(16.)).text_color(theme().muted).opacity(dim).child(share),
                )
        });
        let left_width = if is_wide { FIGURES } else { width };
        let right_width = if is_wide { width - FIGURES - GAP } else { width };
        let left = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(left_width))
            .gap(px(20.))
            .child(div().flex().flex_col().gap(px(4.)).child(figure).child(about))
            .children(providers);
        let title = match (shown.window.is_hourly(), is_tokens) {
            (true, true) => "Hourly processed tokens",
            (true, false) => "Hourly cost",
            (false, true) => "Daily processed tokens",
            (false, false) => "Daily cost",
        };
        let right = div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(right_width))
            .gap(px(12.))
            .child(heading(title))
            .child(self.chart(shown, is_tokens, &active, right_width, cx));
        let top = div().flex().gap(px(GAP)).when(!is_wide, |top| top.flex_col()).child(left).child(right);

        let columns = if f32::from(window.viewport_size().width) >= 768. { 5 } else { 2 };
        let cell = (width - (columns - 1) as f32 * GAP) / columns as f32;
        let total = |label: &'static str, value: String| {
            div()
                .flex()
                .flex_col()
                .gap(px(2.))
                .w(px(cell))
                .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme().muted).child(label))
                .child(
                    div()
                        .text_size(px(16.))
                        .line_height(px(24.))
                        .font_weight(FontWeight::MEDIUM)
                        .opacity(dim)
                        .child(value),
                )
        };
        let totals = div().flex().flex_col().gap(px(8.)).child(heading("Totals")).child(
            div()
                .flex()
                .flex_wrap()
                .gap_x(px(GAP))
                .gap_y(px(16.))
                .py(px(4.))
                .child(total("Processed tokens", format::tokens(usage.tokens)))
                .child(total("Cached input", format::tokens(usage.types.cached_input_tokens as f64)))
                .child(total("Uncached input", format::tokens(usage.types.uncached_input_tokens as f64)))
                .child(total("Output", format::tokens(usage.types.output_tokens as f64)))
                .child(total("Cache savings", format::cache_savings(&usage.quality))),
        );

        let share_width = if is_wide { (width - 48.) / 2. } else { width };
        let shares = (usage.tokens > 0.).then(|| {
            let bars: Vec<Div> = if is_tokens {
                share_bar("Tokens by type", &token_parts(&usage.types), share_width, format::tokens, None)
                    .into_iter()
                    .collect()
            } else {
                let mut bars: Vec<Div> =
                    share_bar("Cost by type", &cost_parts(&usage.category), share_width, format::usd, None)
                        .into_iter()
                        .collect();
                if usage.speed.fast + usage.speed.ultrafast > 0. {
                    let premium = div()
                        .text_size(px(12.))
                        .line_height(px(16.))
                        .text_color(theme().muted)
                        .child("Premium ")
                        .child(div().text_color(theme().foreground).child(format::usd(usage.speed.premium)));
                    let premium = premium.flex().items_baseline();
                    bars.extend(share_bar(
                        "Cost by speed",
                        &speed_parts(&usage.speed),
                        share_width,
                        format::usd,
                        Some(premium),
                    ));
                }
                bars
            };
            div().flex().flex_wrap().gap_x(px(48.)).gap_y(px(32.)).opacity(dim).children(bars)
        });

        div()
            .flex()
            .flex_col()
            .gap(px(GAP))
            .children(messages)
            .child(top)
            .child(totals)
            .children(shares)
            .child(self.breakdown(shown, &active, width, dim, cx))
    }

    fn breakdown(&self, shown: &Shown, active: &[Provider], width: f32, dim: f32, cx: &mut Context<Self>) -> Div {
        let is_tokens = self.preferences.metric == Metric::Tokens;
        let is_hourly = shown.window.is_hourly();
        let options = [(Breakdown::Model, "Model"), (Breakdown::Time, if is_hourly { "Hour" } else { "Day" })];
        let toggle = segmented(
            "breakdown",
            &options,
            self.breakdown,
            |this, breakdown, cx| {
                this.breakdown = breakdown;
                cx.notify();
            },
            cx,
        );
        let title =
            div().flex().items_center().justify_between().gap(px(12.)).child(heading("Breakdown")).child(toggle);
        let table = match self.breakdown {
            Breakdown::Model => self.models(shown, is_tokens, width, dim),
            Breakdown::Time => self.periods(shown, active, dim),
        };
        div().flex().flex_col().gap(px(12.)).child(title).child(table)
    }

    fn models(&self, shown: &Shown, is_tokens: bool, width: f32, dim: f32) -> Div {
        let mut models: Vec<&ModelTotals> = shown.usage.models.iter().collect();
        if is_tokens {
            models.sort_by(|a, b| b.tokens.total_cmp(&a.tokens).then(b.cost.total_cmp(&a.cost)));
        }
        let worth = |model: &ModelTotals| if is_tokens { model.tokens } else { model.cost };
        let peak = models.iter().map(|model| worth(model)).fold(0., f64::max);
        let has_share = width >= 560.;
        let head = row()
            .border_color(theme().border)
            .py(px(8.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().muted)
            .child(div().flex_none().w(px(36.)).pl(px(8.)).child("#"))
            .child(div().flex_1().min_w_0().child("Model"))
            .child(figure(96.).child("Cost"))
            .when(has_share, |head| head.child(figure(80.).child("Share")))
            .child(figure(96.).pr(px(8.)).child("Tokens"));
        if models.is_empty() {
            return div().flex().flex_col().child(head).child(empty());
        }
        let rows = models.into_iter().enumerate().map(|(index, model)| {
            let value = worth(model);
            let bar = (value > 0. && peak > 0.).then(|| {
                let share = (value / peak) as f32;
                let length = (192. * share).clamp(8., 192.);
                div().mt(px(6.)).h(px(2.)).w(px(length)).rounded(px(1.)).bg(provider_color(model.provider)).opacity(dim)
            });
            let name = div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .text_color(theme().foreground)
                        .when(bar.is_none(), |name| name.py(px(4.)))
                        .child(provider_mark(model.provider, 14.))
                        .child(ui::cut_off(ui::shared(&model.model))),
                )
                .children(bar);
            let share = if is_tokens {
                Some(model.token_share)
            } else {
                (!model.is_cost_unknown()).then_some(model.cost_share)
            };
            let cost = if model.is_cost_unknown() {
                div().text_color(theme().muted).child("Unpriced")
            } else {
                div().text_color(theme().foreground).child(format::usd(model.cost))
            };
            row()
                .id(("model", index))
                .border_color(theme().divider)
                .py(px(10.))
                .text_color(theme().muted)
                .hover(|style| style.bg(theme().well))
                .child(div().flex_none().w(px(36.)).pl(px(8.)).text_size(px(12.)).child(format!("{}", index + 1)))
                .child(name)
                .child(figure(96.).opacity(dim).child(cost))
                .when(has_share, |row| {
                    row.child(
                        figure(80.).opacity(dim).child(share.map_or(String::new(), |share| format::percent(share, 1))),
                    )
                })
                .child(figure(96.).pr(px(8.)).opacity(dim).child(format::tokens(model.tokens)))
        });
        div().flex().flex_col().child(head).children(rows)
    }

    fn periods(&self, shown: &Shown, active: &[Provider], dim: f32) -> Div {
        let is_hourly = shown.window.is_hourly();
        let periods: &[PeriodTotals] = if is_hourly { &shown.usage.hourly } else { &shown.usage.daily };
        let head = row()
            .border_color(theme().border)
            .py(px(8.))
            .text_size(px(12.))
            .line_height(px(16.))
            .text_color(theme().muted)
            .child(div().flex_basis(gpui::relative(0.4)).flex_shrink_0().pl(px(8.)).child(if is_hourly {
                "Hour"
            } else {
                "Day"
            }))
            .children(active.iter().map(|provider| column().child(provider.label())))
            .child(column().child("Total"))
            .child(column().pr(px(8.)).child("Tokens"));
        if periods.is_empty() {
            return div().flex().flex_col().child(head).child(empty());
        }
        let hours = shown.window.periods();
        let rows = periods.iter().rev().enumerate().map(|(index, period)| {
            let label =
                if is_hourly { hour_label(&period.key, &hours, &self.clock) } else { format::day_short(&period.key) };
            row()
                .id(("period", index))
                .border_color(theme().divider)
                .py(px(8.))
                .hover(|style| style.bg(theme().well))
                .child(div().flex_basis(gpui::relative(0.4)).flex_shrink_0().pl(px(8.)).child(label))
                .children(active.iter().map(|&provider| {
                    column().text_color(theme().muted).opacity(dim).child(format::usd(period.of(provider).cost))
                }))
                .child(column().opacity(dim).child(format::usd(period.total.cost)))
                .child(
                    column()
                        .pr(px(8.))
                        .text_color(theme().muted)
                        .opacity(dim)
                        .child(format::tokens(period.total.tokens)),
                )
        });
        div().flex().flex_col().child(head).children(rows)
    }
}

/// A row of a table, with a line below.
fn row() -> Div {
    div().flex().items_center().border_b_1().whitespace_nowrap()
}

/// A cell of figures in a table with a fixed width.
fn figure(width: f32) -> Div {
    div().flex().flex_none().justify_end().w(px(width)).pl(px(24.))
}

/// A cell of figures that shares the row with others.
fn column() -> Div {
    div().flex().flex_1().min_w_0().justify_end().pl(px(16.))
}

fn empty() -> Div {
    div().flex().justify_center().py(px(24.)).text_color(theme().muted).child("No activity in this window.")
}

fn sessions(count: u64) -> String {
    format!("{} {}", format::count(count as f64), if count == 1 { "session" } else { "sessions" })
}

/// An icon that explains something while the pointer is on it.
fn hint(id: &'static str, text: String) -> impl IntoElement {
    let note = div()
        .absolute()
        .bottom(px(20.))
        .left(px(-8.))
        .w(px(240.))
        .px(px(8.))
        .py(px(6.))
        .rounded(px(theme().round(8.)))
        .border_1()
        .border_color(theme().popover_edge)
        .bg(theme().popover)
        .text_color(theme().foreground)
        .invisible()
        .group_hover(id, |style| style.visible())
        .child(text);
    div().id(id).group(id).relative().flex().items_center().child(icon(Icon::Info, 12., theme().muted)).child(note)
}

/// A day's or an hour's name in the breakdown. A day that starts and ends on the same hour, when
/// the clocks change, names the day of those two.
fn hour_label(start: &str, hours: &[std::sync::Arc<str>], clock: &r3code_core::time::Clock) -> String {
    let label = |hour: &str| format::hour_short(hour, clock);
    let (Some(first), Some(last)) = (hours.first(), hours.last()) else { return label(start) };
    let ends_collide = first != last && label(first) == label(last);
    if ends_collide && (start == &**first || start == &**last) {
        format::date_time_short(start, clock)
    } else {
        label(start)
    }
}

fn cost_parts(cost: &CategoryCost) -> [Part; 5] {
    [
        Part { label: "Input", value: cost.input, color: ink(0.6) },
        Part { label: "Cache read", value: cost.cache_read, color: ink(0.3) },
        Part { label: "Cache write", value: cost.cache_write, color: ink(0.72) },
        Part { label: "Output", value: cost.output, color: ink(1.) },
        Part { label: "Other", value: if cost.unsplit >= 0.005 { cost.unsplit } else { 0. }, color: ink(0.44) },
    ]
}

fn token_parts(tokens: &Tokens) -> [Part; 5] {
    let (thinking, output) = tokens.split_output();
    [
        Part { label: "Input", value: tokens.uncached_input_tokens as f64, color: ink(0.6) },
        Part { label: "Cache read", value: tokens.cached_input_tokens as f64, color: ink(0.3) },
        Part { label: "Cache write", value: tokens.cache_creation_tokens as f64, color: ink(0.72) },
        Part { label: "Thinking", value: thinking as f64, color: ink(0.44) },
        Part { label: if thinking > 0 { "Other output" } else { "Output" }, value: output as f64, color: ink(1.) },
    ]
}

fn speed_parts(cost: &SpeedCost) -> [Part; 3] {
    [
        Part { label: "Standard", value: cost.standard, color: ink(0.34) },
        Part { label: "Fast", value: cost.fast, color: ink(0.66) },
        Part { label: "Ultrafast", value: cost.ultrafast, color: ink(1.) },
    ]
}

/// A bar split by share, with a legend below. `None` without anything to share out.
fn share_bar(
    label: &'static str,
    parts: &[Part],
    width: f32,
    format: fn(f64) -> String,
    aside: Option<Div>,
) -> Option<Div> {
    let visible: Vec<&Part> = parts.iter().filter(|part| part.value > 0.).collect();
    let total: f64 = visible.iter().map(|part| part.value).sum();
    if total <= 0. {
        return None;
    }
    let room = width - 2. * (visible.len() as f32 - 1.);
    let count = visible.len();
    let segments = visible.iter().enumerate().map(|(index, part)| {
        let length = (room * (part.value / total) as f32).max(4.);
        let (left, right) = (if index == 0 { 4. } else { 2. }, if index + 1 == count { 4. } else { 2. });
        div()
            .flex_none()
            .w(px(length))
            .h_full()
            .rounded_tl(px(left))
            .rounded_bl(px(left))
            .rounded_tr(px(right))
            .rounded_br(px(right))
            .bg(part.color)
    });
    let legend = visible.iter().map(|part| {
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_none().size(px(8.)).rounded(px(2.)).bg(part.color))
            .child(div().text_color(theme().muted).child(part.label))
            .child(div().child(SharedString::from(format(part.value))))
    });
    let title = div().flex().items_baseline().justify_between().gap(px(12.)).child(heading(label)).children(aside);
    Some(
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(px(width))
            .gap(px(10.))
            .child(title)
            .child(div().flex().h(px(8.)).gap(px(2.)).overflow_hidden().children(segments))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_x(px(16.))
                    .gap_y(px(4.))
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .children(legend),
            ),
    )
}
