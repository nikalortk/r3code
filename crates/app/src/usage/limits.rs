//! How much of their limits the providers have left, as T3 Code's `UsageLimitsPooled` shows it.

use gpui::{
    App, Bounds, ContentMask, Context, Div, FontWeight, Hsla, InteractiveElement, IntoElement, ParentElement, Pixels,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Window, canvas, div, point, prelude::FluentBuilder, px,
    relative,
};
use r3code_core::{
    theme::Color,
    usage::{
        format::{self, Resets},
        limits::{CHATGPT_USAGE_URL, Kind, Limits, Link, Pace, Page, Pool, PoolWindow},
    },
};

use super::{UsageView, provider_color, provider_mark};
use crate::{
    assets::{Icon, Mark, icon, mark},
    theme::{IntoHsla, fade, theme},
    ui,
};

/// The left part of a card, with the percentage.
const FIGURE: f32 = 176.;
const BAR: f32 = 32.;
/// The stripes on what a reset gives back.
const HATCH: f32 = 7.;

impl UsageView {
    pub(super) fn limits_page(&self, limits: &Limits, width: f32, cx: &mut Context<Self>) -> Div {
        let page = Page::new(limits, &self.environment_label(), &self.preferences.hidden_providers, self.now);
        let is_placed = |link: &&Link| page.pools.iter().any(|pool| pool.driver == link.driver);
        let mut pools = Vec::with_capacity(page.pools.len());
        for pool in &page.pools {
            let links: Vec<&Link> = page.links.iter().filter(|link| link.driver == pool.driver).collect();
            pools.push(self.pool(pool, &links, width, cx));
        }
        let unplaced = page.links.iter().filter(|link| !is_placed(link)).enumerate();
        let unplaced: Vec<Div> = unplaced.map(|(index, link)| link_card(index, link, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(32.))
            .when(page.is_empty(), |page| {
                page.child(
                    div()
                        .text_color(theme().muted)
                        .child("No provider on the selected environments reports subscription limits."),
                )
            })
            .children(pools)
            .children(unplaced)
            .when(!page.notices.is_empty(), |body| body.child(notices(&page.notices)))
    }

    fn pool(&self, pool: &Pool, links: &[&Link], width: f32, cx: &mut Context<Self>) -> Div {
        let color = pool.provider().map_or(theme().foreground, provider_color);
        let symbol = match pool.provider() {
            Some(provider) => provider_mark(provider, 16.),
            None => icon(Icon::Bot, 16., theme().muted).into_any_element(),
        };
        let infos: Vec<_> = links.iter().enumerate().map(|(index, link)| info(index, link, cx)).collect();
        let title = div()
            .flex()
            .items_center()
            .gap(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .justify_center()
                            .size(px(20.))
                            .opacity(0.8)
                            .child(symbol),
                    )
                    .child(SharedString::from(pool.label().to_owned())),
            )
            .children(infos);
        let cards = pool.windows.iter().map(|window| self.card(pool, window, color, width));
        div().flex().flex_col().gap(px(12.)).child(title).children(cards)
    }

    fn card(&self, pool: &Pool, window: &PoolWindow, color: Hsla, width: f32) -> Div {
        let is_wide = width >= 560.;
        let pace = window.pace.map(|pace| {
            let symbol = match pace {
                Pace::Ahead => Icon::TrendingUp,
                Pace::On => Icon::Gauge,
                Pace::Under => Icon::TrendingDown,
            };
            icon(symbol, 14., theme().muted)
        });
        let refill = window.next_refill(self.now).filter(|_| window.columns.len() > 1).map(|reset| {
            div()
                .flex()
                .gap(px(4.))
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme().muted)
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(theme().foreground)
                        .child(format!("↻ +{}%", reset.restores_percent)),
                )
                .child(format!("in {}", format::duration(reset.at.0 - self.now.0)))
        });
        let figure = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap(px(4.))
            .when(is_wide, |figure| figure.w(px(FIGURE)))
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(ui::shared(&window.label))
                    .when_some(window.title, |label, title| label.child(SharedString::from(title))),
            )
            .child(
                div()
                    .flex()
                    .items_baseline()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(30.))
                            .line_height(px(36.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("{}%", window.remaining_percent)),
                    )
                    .child(
                        div().flex().items_center().gap(px(8.)).text_color(theme().muted).child("left").children(pace),
                    ),
            )
            .children(refill);
        let bar_width = if is_wide { width - 2. * 17. - FIGURE - 24. } else { width - 34. };
        let bar = self.bar(pool, window, color, bar_width);
        let body = div()
            .flex()
            .items_center()
            .gap_x(px(24.))
            .gap_y(px(12.))
            .when(!is_wide, |body| body.flex_col().items_start())
            .child(figure)
            .child(bar);
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(fade(theme().border, 0.6))
            .child(body)
            .when_some(window.description, |card, description| {
                card.child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme().muted).child(description))
            })
    }

    /// One part per account, filled by what is left.
    fn bar(&self, pool: &Pool, window: &PoolWindow, color: Hsla, width: f32) -> Div {
        let count = window.columns.len().max(1);
        let part = (width - 4. * (count - 1) as f32) / count as f32;
        let is_shared = count > 1;
        let parts = window.columns.iter().enumerate().map(|(index, member)| {
            let account = &pool.accounts[index];
            let Some(member) = member.map(|member| &window.members[member]) else {
                let is_capped = window.kind == Kind::Monthly && account.has_zero_spend_cap();
                return div().flex().flex_none().w(px(part)).h(px(BAR)).when(is_capped, |cap| {
                    cap.items_center()
                        .gap(px(6.))
                        .px(px(8.))
                        .rounded(px(theme().round(6.)))
                        .border_1()
                        .border_dashed()
                        .border_color(theme().border)
                        .text_size(px(12.))
                        .text_color(theme().muted)
                        .child(ui::cut_off(SharedString::from(account.name().to_owned())))
                        .child("$0 cap")
                });
            };
            let color = account.accent_color.as_deref().and_then(accent).unwrap_or(color);
            let remaining = member.window.remaining_percent();
            let time_left = member.window.elapsed_share(self.now).map(|elapsed| ((1. - elapsed) * 100.).round() as f32);
            let resets = window.resets.iter().find(|reset| window.members[reset.member].account == index);
            let hatch = (remaining < 100 && resets.is_some() && member.refill_percent > 0.)
                .then(|| ((100 - remaining) as f64).min(member.refill_percent) as f32);
            let fill = div()
                .absolute()
                .top_0()
                .bottom_0()
                .left_0()
                .w(relative(remaining as f32 / 100.))
                .rounded(px(theme().round(6.)))
                .bg(fade(color, 0.35));
            let stripes = hatch.map(|share| {
                let stripe = fade(color, 0.2);
                let paint = move |bounds: Bounds<Pixels>, (), window: &mut Window, _: &mut App| {
                    hatching(bounds, stripe, window)
                };
                div()
                    .absolute()
                    .top_0()
                    .bottom_0()
                    .right_0()
                    .w(relative(share / 100.))
                    .child(canvas(|_, _, _| (), paint).size_full())
            });
            let marker = time_left.map(|left| {
                let at = (part * left / 100.).clamp(3., part - 3.);
                let tick = || div().w(px(2.)).rounded(px(1.)).bg(theme().foreground);
                let place = div().absolute().top_0().bottom_0().left(px(at - 3.)).w(px(6.)).flex().flex_col();
                if is_shared {
                    let notch = || {
                        div().flex().justify_center().h(px(6.)).py(px(1.)).bg(theme().background).child(tick().h_full())
                    };
                    place.justify_between().child(notch().rounded_b(px(2.))).child(notch().rounded_t(px(2.)))
                } else {
                    place.items_center().py(px(2.)).bg(theme().background).child(tick().h_full())
                }
            });
            let refill = format::resets_in(member.window.resets_at, self.now, Resets::Refill);
            let credits = account.reset_credits();
            let badge = (refill.is_some() || credits > 0).then(|| {
                let keeps_left = time_left.is_some_and(|left| left > 50.);
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(6.))
                    .px(px(6.))
                    .py(px(2.))
                    .rounded(px(theme().round(4.)))
                    .bg(fade(theme().background, 0.85))
                    .text_size(px(11.))
                    .line_height(px(16.))
                    .whitespace_nowrap()
                    .overflow_hidden()
                    .when(!is_shared, |badge| badge.max_w(px(part / 2. - 8.)))
                    .when(is_shared || !keeps_left, |badge| badge.ml_auto())
                    .children(refill.clone())
                    .when(credits > 0, |badge| {
                        badge
                            .when(refill.is_some(), |badge| badge.child(div().text_color(theme().muted).child("·")))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(2.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(icon(Icon::Ticket, 12., theme().foreground))
                                    .child(credits.to_string()),
                            )
                    })
            });
            let label = div()
                .relative()
                .flex()
                .h_full()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .px(px(8.))
                .text_size(px(12.))
                .line_height(px(16.))
                .when(is_shared, |label| {
                    label
                        .child(
                            ui::cut_off(SharedString::from(account.name().to_owned())).font_weight(FontWeight::MEDIUM),
                        )
                        .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(format!("{remaining}%")))
                })
                .children(badge);
            div()
                .relative()
                .flex_none()
                .w(px(part))
                .h(px(BAR))
                .rounded(px(theme().round(6.)))
                .overflow_hidden()
                .bg(theme().track)
                .child(fill)
                .children(stripes)
                .children(marker)
                .child(label)
        });
        div().flex().flex_none().w(px(width)).gap(px(4.)).children(parts)
    }
}

/// Diagonal lines, a tile apart, as T3 Code's repeating gradient draws them.
fn hatching(bounds: Bounds<Pixels>, color: Hsla, window: &mut Window) {
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    window.with_content_mask(Some(ContentMask { bounds }), |window| {
        let mut path = gpui::PathBuilder::stroke(px(1.));
        let mut x = -height;
        while x < width {
            path.move_to(point(bounds.origin.x + px(x), bounds.origin.y + px(height)));
            path.line_to(point(bounds.origin.x + px(x + height), bounds.origin.y));
            x += HATCH;
        }
        if let Ok(path) = path.build() {
            window.paint_path(path, color);
        }
    });
}

/// A provider's own color, as "#rrggbb".
fn accent(color: &str) -> Option<Hsla> {
    Color::parse(color).map(IntoHsla::into_hsla)
}

fn manage(id: (&'static str, usize), link: &Link, cx: &mut Context<UsageView>) -> Stateful<Div> {
    let url = link.url.clone();
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(4.))
        .h(px(24.))
        .px(px(8.))
        .rounded(px(theme().round(6.)))
        .text_size(px(12.))
        .line_height(px(16.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(theme().muted)
        .cursor_pointer()
        .hover(|style| style.bg(theme().accent).text_color(theme().foreground))
        .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)))
        .child("Manage usage")
        .child(icon(Icon::ExternalLink, 14., theme().muted))
}

/// Where to see the usage of a provider that has no bars.
fn link_card(index: usize, link: &Link, cx: &mut Context<UsageView>) -> Div {
    let is_chatgpt = &*link.url == CHATGPT_USAGE_URL;
    let words = div()
        .flex()
        .flex_col()
        .gap(px(4.))
        .min_w_0()
        .child(div().font_weight(FontWeight::MEDIUM).child(ui::shared(&link.label)))
        .child(small(link.accounts.join(", ")))
        .children(link.message().map(|message| small(message.to_owned()).max_w(px(576.))));
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(12.))
        .p(px(16.))
        .rounded(px(theme().round(12.)))
        .border_1()
        .border_color(theme().border)
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(12.))
                .when(is_chatgpt, |row| row.child(mark(Mark::OpenAi, 20., theme().foreground)))
                .child(words),
        )
        .child(manage(("manage", index), link, cx))
}

/// The same for a provider that has bars too, behind an icon next to its name.
fn info(index: usize, link: &Link, cx: &mut Context<UsageView>) -> Stateful<Div> {
    let group: SharedString = format!("usage-info-{index}").into();
    let note = div()
        .absolute()
        .top(px(20.))
        .left_0()
        .w(px(320.))
        .flex()
        .flex_col()
        .items_start()
        .gap(px(6.))
        .p(px(10.))
        .rounded(px(theme().round(8.)))
        .border_1()
        .border_color(theme().popover_edge)
        .bg(theme().popover)
        .shadow_lg()
        .text_size(px(12.))
        .line_height(px(16.))
        .invisible()
        .group_hover(group.clone(), |style| style.visible())
        .children(link.message().map(|message| div().child(message.to_owned())))
        .child(div().text_color(theme().muted).child(link.accounts.join(", ")))
        .child(div().ml(px(-8.)).child(manage(("manage-placed", index), link, cx)));
    div()
        .id(("usage-info", index))
        .group(group)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .size(px(20.))
        .rounded(px(theme().round(6.)))
        .hover(|style| style.bg(theme().accent))
        .child(icon(Icon::Info, 14., theme().muted))
        .child(note)
}

fn small(text: String) -> Div {
    div().text_size(px(12.)).line_height(px(16.)).text_color(theme().muted).child(text)
}

/// Why some providers have no bars.
fn notices(notices: &[String]) -> Div {
    let lines = notices.iter().map(|notice| div().font_weight(FontWeight::MEDIUM).child(notice.clone()));
    div()
        .flex()
        .items_start()
        .gap(px(8.))
        .px(px(14.))
        .py(px(12.))
        .rounded(px(theme().round(12.)))
        .border_1()
        .border_color(theme().warning_edge)
        .bg(theme().warning_surface)
        .text_color(theme().warning)
        .child(div().flex_none().pt(px(2.)).child(icon(Icon::TriangleAlert, 16., theme().warning_icon)))
        .child(div().flex().flex_col().min_w_0().gap(px(2.)).children(lines))
}
