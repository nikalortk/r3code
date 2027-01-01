//! The page of what the agents cost, how many tokens they used, and how much of their
//! subscriptions' limits is left, as T3 Code's usage page has it.

mod chart;
mod limits;
mod overview;

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration};

use gpui::{
    Animation, AnimationExt, AnyElement, BoxShadow, Context, DismissEvent, Div, EventEmitter, FocusHandle, FontWeight,
    Hsla, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement, Pixels, Point, Render,
    ScrollHandle, SharedString, Stateful, StatefulInteractiveElement, Styled, Task, Transformation, Window, canvas,
    div, percentage, point, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Client, Command},
    model::Environment,
    preferences::UsagePreferences,
    time::{Clock, Ts},
    usage::{self, Metric, Period, Provider, Summary, Usage, limits::Limits},
};

use crate::{
    assets::{Icon, Mark, icon, mark},
    theme::{BLACK, CLAUDE, cover, fade, hex, theme},
    ui,
};

/// T3 Code's page is never larger than this.
const LARGEST: (f32, f32) = (1280., 960.);
/// Nor its content wider.
const CONTENT: f32 = 1024.;
const HEADER: f32 = 48.;
/// How often the times to the next reset count down.
const TICK: Duration = Duration::from_secs(15);

/// The user changed what the page shows, which the next start remembers.
pub struct Changed(pub UsagePreferences);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Dropdown {
    Environments,
    Providers,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Breakdown {
    #[default]
    Model,
    Time,
}

/// A summary that is shown, possibly of an earlier window while the new one loads.
struct Shown {
    window: Arc<usage::Window>,
    summary: Arc<Summary>,
    usage: Usage,
}

pub struct UsageView {
    client: Client,
    focus: FocusHandle,
    environment: Option<Arc<Environment>>,
    preferences: UsagePreferences,
    /// Whether this computer's usage shows. There is no other environment yet.
    is_selected: bool,
    /// The window asked for last.
    window: Arc<usage::Window>,
    shown: Option<Shown>,
    is_loading: bool,
    error: Option<String>,
    limits: Option<Arc<Limits>>,
    limits_error: Option<String>,
    is_refreshing_limits: bool,
    dropdown: Option<Dropdown>,
    /// Where the buttons that open the dropdowns were drawn.
    anchors: [Rc<Cell<Option<gpui::Bounds<Pixels>>>>; 2],
    breakdown: Breakdown,
    /// Where the chart was drawn, and where the pointer is on it.
    plot: Rc<Cell<gpui::Bounds<Pixels>>>,
    hover: Option<Point<Pixels>>,
    scroll: ScrollHandle,
    clock: Clock,
    now: Ts,
    _tick: Task<()>,
}

impl EventEmitter<DismissEvent> for UsageView {}
impl EventEmitter<Changed> for UsageView {}

impl UsageView {
    pub fn new(
        client: Client,
        environment: Option<Arc<Environment>>,
        limits: Option<Arc<Limits>>,
        preferences: UsagePreferences,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let tick = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(TICK).await;
                let ticked = this.update(cx, |this, cx| {
                    this.now = Ts::now();
                    cx.notify();
                });
                if ticked.is_err() {
                    return;
                }
            }
        });
        let clock = Clock::system();
        let mut view = Self {
            client,
            focus,
            environment,
            window: Arc::new(usage::Window::new(preferences.period, Ts::now(), clock.zone())),
            preferences,
            is_selected: true,
            shown: None,
            is_loading: false,
            error: None,
            limits,
            limits_error: None,
            is_refreshing_limits: false,
            dropdown: None,
            anchors: Default::default(),
            breakdown: Breakdown::default(),
            plot: Rc::default(),
            hover: None,
            scroll: ScrollHandle::new(),
            clock,
            now: Ts::now(),
            _tick: tick,
        };
        view.load(false);
        view
    }

    /// Asks for what the page shows now.
    fn load(&mut self, fresh: bool) {
        if self.preferences.metric == Metric::Limits {
            self.is_refreshing_limits = true;
            self.client.send(Command::LoadLimits { fresh });
            return;
        }
        let window = usage::Window::new(self.preferences.period, Ts::now(), self.clock.zone());
        let is_same = self.shown.as_ref().is_some_and(|shown| *shown.window == window);
        if is_same && !fresh && !self.is_loading && self.error.is_none() {
            return;
        }
        self.window = Arc::new(window);
        self.is_loading = true;
        self.error = None;
        self.client.send(Command::LoadUsage { window: self.window.clone(), fresh });
    }

    pub fn set_environment(&mut self, environment: Option<Arc<Environment>>, cx: &mut Context<Self>) {
        self.environment = environment;
        cx.notify();
    }

    pub fn set_usage(
        &mut self,
        window: &Arc<usage::Window>,
        summary: Option<Result<Arc<Summary>, String>>,
        is_final: bool,
        cx: &mut Context<Self>,
    ) {
        if **window != *self.window {
            return;
        }
        match summary {
            Some(Ok(summary)) => {
                let usage = Usage::of(&summary, &self.preferences.hidden_providers);
                self.shown = Some(Shown { window: window.clone(), summary, usage });
                self.error = None;
            }
            Some(Err(reason)) => {
                let reason = if reason.is_empty() { "This environment could not report usage.".into() } else { reason };
                self.error = Some(reason);
            }
            None => {}
        }
        if is_final {
            self.is_loading = false;
        }
        cx.notify();
    }

    pub fn set_limits(&mut self, limits: Result<Arc<Limits>, String>, cx: &mut Context<Self>) {
        match limits {
            Ok(limits) => {
                self.limits = Some(limits);
                self.limits_error = None;
            }
            Err(reason) => self.limits_error = Some(reason).filter(|reason| !reason.is_empty()),
        }
        self.is_refreshing_limits = false;
        cx.notify();
    }

    fn change(&mut self, cx: &mut Context<Self>) {
        cx.emit(Changed(self.preferences.clone()));
        cx.notify();
    }

    fn set_metric(&mut self, metric: Metric, cx: &mut Context<Self>) {
        if self.preferences.metric == metric {
            return;
        }
        self.preferences.metric = metric;
        self.hover = None;
        self.load(false);
        self.change(cx);
    }

    fn set_period(&mut self, period: Period, cx: &mut Context<Self>) {
        if self.preferences.period == period {
            return;
        }
        self.preferences.period = period;
        self.hover = None;
        self.load(false);
        self.change(cx);
    }

    fn set_hidden(&mut self, hidden: Vec<Provider>, cx: &mut Context<Self>) {
        self.preferences.hidden_providers = hidden;
        if let Some(shown) = &mut self.shown {
            shown.usage = Usage::of(&shown.summary, &self.preferences.hidden_providers);
        }
        self.change(cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.is_refreshing() {
            return;
        }
        self.load(true);
        cx.notify();
    }

    fn is_refreshing(&self) -> bool {
        if self.preferences.metric == Metric::Limits { self.is_refreshing_limits } else { self.is_loading }
    }

    /// Whether the figures are about to change: they are of another window, or records are still read.
    fn is_dim(&self) -> bool {
        self.shown.as_ref().is_some_and(|shown| {
            (self.is_loading && shown.window != self.window) || (self.is_loading && shown.summary.is_refreshing())
        })
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let key = &*event.keystroke.key;
        if key == "escape" {
            if self.dropdown.take().is_none() {
                cx.emit(DismissEvent);
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if modifiers.secondary(cx) && !modifiers.alt {
            // Shift is left out of a key that it already changed: Ctrl+Shift+1 arrives as Ctrl+!.
            let period = match (key, modifiers.shift) {
                ("1", true) | ("!", _) => Some(Period::Day),
                ("2", true) | ("@", _) => Some(Period::Week),
                ("3", true) | ("#", _) => Some(Period::Month),
                ("4", true) | ("$", _) => Some(Period::Quarter),
                _ => None,
            };
            if let Some(period) = period {
                self.set_period(period, cx);
                cx.stop_propagation();
                return;
            }
        }
        if modifiers.modified() {
            return;
        }
        let metric = match key {
            "c" => Metric::Cost,
            "t" => Metric::Tokens,
            "l" => Metric::Limits,
            _ => return,
        };
        self.set_metric(metric, cx);
        cx.stop_propagation();
    }

    fn environment_label(&self) -> SharedString {
        match &self.environment {
            Some(environment) if !environment.label.is_empty() => ui::shared(&environment.label),
            _ => "This computer".into(),
        }
    }

    fn header(&self, width: f32, cx: &mut Context<Self>) -> Div {
        let is_limits = self.preferences.metric == Metric::Limits;
        let hidden = &self.preferences.hidden_providers;
        let visible: Vec<Provider> = Provider::ALL.into_iter().filter(|provider| !hidden.contains(provider)).collect();
        let providers: SharedString = match visible.len() {
            count if count == Provider::ALL.len() => "All providers".into(),
            0 => "No providers".into(),
            1 => visible[0].label().into(),
            count => format!("{count} providers").into(),
        };
        let environments: SharedString = match (&self.environment, self.is_selected) {
            (Some(_), true) => "All environments".into(),
            (Some(_), false) => "0 environments".into(),
            (None, _) => "All environments".into(),
        };
        let separator = || div().flex_none().text_color(theme().muted).child("/");
        let breadcrumb = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(12.))
            .font_weight(FontWeight::MEDIUM)
            .child(div().flex_none().text_color(theme().muted).child("Usage"))
            .child(separator())
            .child(self.trigger(Dropdown::Environments, environments, cx))
            .child(separator())
            .child(self.trigger(Dropdown::Providers, providers, cx));
        // Only a wide header has room for the dates.
        let dates = (!is_limits && width >= 1280.).then(|| {
            let shown = self.shown.as_ref().map_or(&self.window, |shown| &shown.window);
            div()
                .flex_none()
                .text_size(px(12.))
                .line_height(px(16.))
                .text_color(theme().muted)
                .child(dates(shown, &self.clock))
        });
        let periods = Period::ALL.map(|period| (period, period.label()));
        let metrics = Metric::ALL.map(|metric| (metric, metric.label()));
        let is_refreshing = self.is_refreshing();
        let spinning = icon(Icon::RefreshCw, 16., theme().foreground);
        let refresh_icon = if is_refreshing {
            spinning
                .with_animation("refreshing", Animation::new(Duration::from_secs(1)).repeat(), |svg, turned| {
                    svg.with_transformation(Transformation::rotate(percentage(turned)))
                })
                .into_any_element()
        } else {
            spinning.into_any_element()
        };
        let refresh = div()
            .id("refresh")
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(px(28.))
            .rounded(px(theme().round(8.)))
            .when(is_refreshing, |button| button.opacity(0.64))
            .when(!is_refreshing, |button| button.cursor_pointer().hover(|style| style.bg(theme().accent)))
            .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)))
            .child(refresh_icon);
        let controls = div()
            .flex()
            .flex_none()
            .ml_auto()
            .items_center()
            .gap(px(8.))
            .when(!is_limits, |controls| {
                controls.child(segmented("period", &periods, self.preferences.period, Self::set_period, cx))
            })
            .child(segmented("metric", &metrics, self.preferences.metric, Self::set_metric, cx))
            .child(refresh);
        let close = ui::icon_button("close", Icon::X, 28., 16., theme().foreground)
            .cursor_pointer()
            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissEvent)));
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(4.))
            .min_h(px(HEADER))
            .pl(px(20.))
            .pr(px(8.))
            .border_b_1()
            .border_color(theme().border)
            .child(
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap(px(12.))
                    .py(px(8.))
                    .child(breadcrumb)
                    .children(dates)
                    .child(controls),
            )
            .child(close)
    }

    /// A word in the path at the top that opens a dropdown.
    fn trigger(&self, dropdown: Dropdown, label: SharedString, cx: &mut Context<Self>) -> Stateful<Div> {
        let anchor = self.anchors[dropdown as usize].clone();
        let is_open = self.dropdown == Some(dropdown);
        let id = match dropdown {
            Dropdown::Environments => "environments",
            Dropdown::Providers => "providers",
        };
        div()
            .id(id)
            .relative()
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .text_color(theme().foreground)
            .hover(|style| style.underline())
            .child(ui::cut_off(label))
            .child(icon(Icon::ChevronDown, 14., fade(theme().muted, if is_open { 1. } else { 0.6 })))
            .child(canvas(move |bounds, _, _| anchor.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
            .on_click(cx.listener(move |this, _, _, cx| {
                this.dropdown = if this.dropdown == Some(dropdown) { None } else { Some(dropdown) };
                cx.notify();
            }))
    }

    fn dropdown(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let dropdown = self.dropdown?;
        let anchor = self.anchors[dropdown as usize].get()?;
        let rows: Vec<AnyElement> = match dropdown {
            Dropdown::Environments => self.environment_rows(cx),
            Dropdown::Providers => self.provider_rows(cx),
        };
        let panel = div()
            .absolute()
            .left(anchor.left() - px(4.))
            .top(anchor.bottom() + px(4.))
            .min_w(px(160.))
            .flex()
            .flex_col()
            .p(px(4.))
            .rounded(px(theme().round(8.)))
            .border_1()
            .border_color(theme().popover_edge)
            .bg(theme().popover)
            .shadow(vec![BoxShadow {
                color: fade(BLACK, if theme().is_dark { 0.8 } else { 0.55 }),
                offset: point(px(0.), px(16.)),
                blur_radius: px(40.),
                spread_radius: px(-18.),
                inset: false,
            }])
            .text_size(px(14.))
            .line_height(px(20.))
            .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
            .children(rows);
        let close = cx.listener(|this, _, _, cx| {
            this.dropdown = None;
            cx.notify();
        });
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .on_mouse_down(MouseButton::Left, close)
                .child(panel)
                .into_any_element(),
        )
    }

    fn environment_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let Some(environment) = &self.environment else {
            let note = div().px(px(8.)).py(px(8.)).text_size(px(12.)).line_height(px(16.)).text_color(theme().muted);
            return vec![note.child("No environments connected.").into_any_element()];
        };
        let toggle = cx.listener(|this, _, _, cx| {
            this.is_selected = !this.is_selected;
            cx.notify();
        });
        let status = (self.preferences.metric != Metric::Limits).then(|| {
            let status = if self.error.is_some() {
                "Unavailable"
            } else if self.shown.is_none() && self.is_loading {
                "Scanning…"
            } else if self.is_loading {
                "Refreshing…"
            } else {
                "Ready"
            };
            let color = if self.error.is_some() { theme().error } else { theme().muted };
            div().flex_none().text_size(px(12.)).line_height(px(16.)).text_color(color).child(status)
        });
        let label = div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .child(ui::cut_off(ui::shared(&environment.label)).flex_1())
            .children(status);
        vec![
            check_row("all-environments", self.is_selected, "All environments").on_click(toggle).into_any_element(),
            line().into_any_element(),
            check_row("environment", self.is_selected, label)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.is_selected = !this.is_selected;
                    cx.notify();
                }))
                .into_any_element(),
        ]
    }

    fn provider_rows(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let hidden = &self.preferences.hidden_providers;
        let all =
            check_row("all-providers", hidden.is_empty(), "All providers").on_click(cx.listener(|this, _, _, cx| {
                let hidden =
                    if this.preferences.hidden_providers.is_empty() { Provider::ALL.to_vec() } else { Vec::new() };
                this.set_hidden(hidden, cx);
            }));
        let rows = Provider::ALL.into_iter().map(|provider| {
            let label = div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(px(8.))
                .child(provider_mark(provider, 14.))
                .child(ui::cut_off(provider.label()));
            check_row(("provider", provider as usize), !hidden.contains(&provider), label)
                .on_click(cx.listener(move |this, _, _, cx| {
                    let mut hidden = this.preferences.hidden_providers.clone();
                    match hidden.iter().position(|known| *known == provider) {
                        Some(index) => _ = hidden.remove(index),
                        None => hidden.push(provider),
                    }
                    hidden.sort();
                    this.set_hidden(hidden, cx);
                }))
                .into_any_element()
        });
        [all.into_any_element(), line().into_any_element()].into_iter().chain(rows).collect()
    }

    /// What the page says instead of figures, if it has none to show.
    fn note(&self) -> Option<SharedString> {
        let is_limits = self.preferences.metric == Metric::Limits;
        let what = if is_limits { "limits" } else { "usage" };
        if self.environment.is_none() {
            return Some(format!("Connect an environment to see {what}.").into());
        }
        if !self.is_selected {
            return Some(format!("Select an environment to see {what}.").into());
        }
        None
    }

    fn body(&self, width: f32, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        if let Some(note) = self.note() {
            return muted(note).into_any_element();
        }
        if self.preferences.metric == Metric::Limits {
            return match (&self.limits, &self.limits_error) {
                (Some(limits), _) => self.limits_page(limits, width, cx).into_any_element(),
                (None, Some(reason)) => failure(reason.clone()).into_any_element(),
                (None, None) => skeleton(width, true).into_any_element(),
            };
        }
        let shown = self.shown.as_ref().filter(|shown| self.error.is_none() || shown.window == self.window);
        match (shown, &self.error) {
            (None, Some(reason)) => failure(reason.clone()).into_any_element(),
            (None, None) => skeleton(width, false).into_any_element(),
            (Some(shown), _) if !shown.summary.is_compatible() => {
                let environment = self.environment_label();
                let reason = if shown.summary.is_behind() {
                    format!("{environment} runs an older T3 Code. Update it to see its usage here.")
                } else {
                    format!(
                        "{environment} runs a newer T3 Code than R3 Code can read. Update R3 Code to see its usage."
                    )
                };
                failure(reason).into_any_element()
            }
            (Some(shown), _) => self.overview(shown, width, window, cx).into_any_element(),
        }
    }
}

impl Render for UsageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let viewport = window.viewport_size();
        let (viewport_width, viewport_height) = (f32::from(viewport.width), f32::from(viewport.height));
        let margin = if viewport_width >= 1024. {
            40.
        } else if viewport_width >= 640. {
            24.
        } else {
            0.
        };
        let width = (viewport_width - 2. * margin).min(LARGEST.0);
        let height = (viewport_height - 2. * margin).min(LARGEST.1);
        let content = width.min(CONTENT) - 48.;
        let page = div().flex().flex_col().w(px(content)).pt(px(24.)).pb(px(48.)).child(self.body(content, window, cx));
        let body = div()
            .id("usage-page")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(div().flex().justify_center().child(page));
        let popup = div()
            .flex()
            .flex_col()
            .w(px(width))
            .h(px(height))
            .overflow_hidden()
            .when(margin > 0., |popup| {
                popup.rounded(px(theme().round(16.))).border_1().border_color(theme().border).shadow(vec![BoxShadow {
                    color: fade(BLACK, 0.4),
                    offset: point(px(0.), px(25.)),
                    blur_radius: px(50.),
                    spread_radius: px(-12.),
                    inset: false,
                }])
            })
            .bg(theme().background)
            .text_color(theme().foreground)
            .text_size(px(14.))
            .line_height(px(20.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(self.header(width, cx))
            .child(body);
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .bg(fade(theme().background, 0.64))
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .child(popup)
            .children(self.dropdown(cx))
    }
}

/// T3 Code's segmented toggle group.
fn segmented<T: Copy + PartialEq + 'static>(
    id: &'static str,
    options: &[(T, &'static str)],
    current: T,
    pick: fn(&mut UsageView, T, &mut Context<UsageView>),
    cx: &mut Context<UsageView>,
) -> Div {
    let items = options.iter().enumerate().map(|(index, &(value, label))| {
        let is_on = value == current;
        div()
            .id((id, index))
            .flex()
            .flex_none()
            .items_center()
            .h(px(24.))
            .px(px(10.))
            .rounded(px(theme().round(6.)))
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(FontWeight::MEDIUM)
            .whitespace_nowrap()
            .cursor_pointer()
            .text_color(if is_on { theme().foreground } else { theme().muted })
            .when(is_on, |item| {
                item.bg(theme().segment_on).when(!theme().is_dark, |item| {
                    item.shadow(vec![BoxShadow {
                        color: fade(BLACK, 0.1),
                        offset: point(px(0.), px(1.)),
                        blur_radius: px(2.),
                        spread_radius: px(0.),
                        inset: false,
                    }])
                })
            })
            .when(!is_on, |item| item.hover(|style| style.bg(theme().segment_hover).text_color(theme().foreground)))
            .on_click(cx.listener(move |this, _, _, cx| pick(this, value, cx)))
            .child(label)
    });
    div().flex().flex_none().gap(px(2.)).p(px(2.)).rounded(px(theme().round(8.))).bg(theme().segments).children(items)
}

/// A row of a dropdown that is checked or not.
fn check_row(id: impl Into<gpui::ElementId>, is_checked: bool, content: impl IntoElement) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(8.))
        .min_h(px(28.))
        .py(px(4.))
        .pl(px(8.))
        .pr(px(16.))
        .rounded(px(theme().round(4.)))
        .cursor_pointer()
        .hover(|style| style.bg(theme().accent))
        .child(div().flex_none().size(px(16.)).children(is_checked.then(|| icon(Icon::Check, 16., theme().foreground))))
        .child(content)
}

fn line() -> Div {
    div().mx(px(8.)).my(px(4.)).h(px(1.)).bg(theme().border)
}

fn muted(text: impl Into<SharedString>) -> Div {
    div().text_color(theme().muted).child(text.into())
}

fn failure(reason: impl Into<SharedString>) -> Div {
    div().flex().justify_center().py(px(48.)).text_color(theme().muted).child(reason.into())
}

fn heading(text: impl Into<SharedString>) -> Div {
    div().font_weight(FontWeight::MEDIUM).child(text.into())
}

/// Stands in for figures that are on their way.
fn skeleton(width: f32, is_limits: bool) -> Div {
    let block = |width: f32, height: f32| {
        div().flex_none().w(px(width)).h(px(height)).rounded(px(theme().round(6.))).bg(fade(theme().foreground, 0.06))
    };
    if is_limits {
        return div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(block(120., 20.))
            .child(block(width, 96.))
            .child(block(width, 96.));
    }
    let column = div().flex().flex_col().gap(px(8.)).w(px(288.)).child(block(144., 40.)).child(block(128., 16.));
    let column = (0..3).fold(column, |column, _| column.child(block(288., 36.)));
    div()
        .flex()
        .gap(px(24.))
        .child(column)
        .child(div().flex().flex_col().gap(px(12.)).flex_1().child(block(96., 20.)).child(block(width - 312., 224.)))
}

/// "Dec 2 to Dec 31", or the hours of the past day.
fn dates(window: &usage::Window, clock: &Clock) -> String {
    match (&window.since_time, &window.until_time) {
        (Some(since), Some(until)) if window.is_hourly() => {
            format!(
                "{} to {}",
                usage::format::date_time_short(since, clock),
                usage::format::date_time_short(until, clock)
            )
        }
        _ => format!(
            "{} to {}",
            usage::format::day_short(&window.since_day),
            usage::format::day_short(&window.until_day)
        ),
    }
}

/// The color that T3 Code gives a provider's lines and bars.
fn provider_color(provider: Provider) -> Hsla {
    match provider {
        Provider::Codex => theme().foreground,
        Provider::Claude => hex(CLAUDE),
        Provider::Grok => ink(0.72),
        Provider::Cursor => hex(0x8b8b8b),
        Provider::Opencode => hex(0x5b9bbd),
        Provider::Antigravity => hex(0x8c7bd1),
        Provider::Pi => hex(0x4d9f8a),
        Provider::GithubCopilot => hex(0xbe62bb),
        Provider::Muse => hex(0x0866ff),
    }
}

/// The text color mixed into the background.
fn ink(share: f32) -> Hsla {
    cover(theme().background, fade(theme().foreground, share))
}

fn provider_mark(provider: Provider, size: f32) -> AnyElement {
    match provider {
        Provider::Codex => mark(Mark::OpenAi, size, theme().foreground).into_any_element(),
        Provider::Claude => mark(Mark::Claude, size, hex(CLAUDE)).into_any_element(),
        Provider::Opencode => mark(Mark::OpenCode, size, theme().foreground).into_any_element(),
        Provider::GithubCopilot => mark(Mark::GitHub, size, theme().foreground).into_any_element(),
        _ => icon(Icon::Bot, size, theme().muted).into_any_element(),
    }
}
