//! Rows about more than a step: subagents, plans and pages, and what happened to the thread.

use std::sync::Arc;

use gpui::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
};
use r3code_core::{
    markdown::{Block, Document},
    model::{ApprovalRequest, ItemBody, ItemStatus, TurnItem},
    time::Ts,
    timeline::{
        Agent, Compaction, Page, Row, Toggle, Work,
        event::{self, Event},
    },
};

use super::{
    ThreadView,
    motion::{Light, lit, turned, width_of},
    small,
    steps::{EDGE, LABEL, cell, icon_color, line},
};
use crate::{
    assets::{Icon, Mark, icon, log_icon, mark},
    canvas::CanvasElement,
    document::Setting,
    selectable::{Selectable, Words},
    text::Type,
    theme::{Fonts, fade, theme},
    ui,
};

fn card() -> Div {
    div().border_1().border_color(fade(theme().border, 0.6)).bg(theme().card)
}

/// Says that the agent now works with a summary of what came before.
/// `steps` says how far the light on it has moved, while it goes on.
pub(super) fn compaction(
    compaction: &Compaction,
    steps: Option<u32>,
    selectable: Selectable,
    window: &Window,
    cx: &App,
) -> AnyElement {
    let symbol = if compaction.failed { Icon::CircleAlert } else { Icon::Minimize };
    let color = if compaction.failed { theme().error } else { theme().muted };
    let tokens = compaction.tokens.as_ref().map(|(before, after)| {
        small(SharedString::from(format!("({before}")), theme().muted)
            .flex()
            .items_center()
            .gap(px(2.))
            .child(icon(Icon::ArrowRight, 12., theme().muted))
            .child(SharedString::from(format!("{after} tokens)")))
    });
    let label = ui::shared(&compaction.label);
    let line = line("compaction").my(px(2.));
    let line = match steps {
        Some(steps) => {
            let light = Light::over_line(steps, width_of(&label, window, cx) + LABEL + 2. * EDGE);
            line.child(cell(log_icon(symbol, 16., light.on(EDGE + 12., color)))).child(lit(
                label,
                light.from(EDGE + LABEL),
                window,
                cx,
            ))
        }
        None => line.child(cell(log_icon(symbol, 16., color))).child(ui::cut_off(label).text_color(color)),
    };
    div()
        .child(line.children(tokens))
        .children(
            compaction
                .failure
                .as_ref()
                .map(|failure| Words::new(ui::shared(failure), selectable))
                .map(|failure| div().pl(px(30.)).text_color(fade(theme().foreground, 0.8)).child(failure)),
        )
        .into_any_element()
}

/// One line about what happened to the thread, or a card when the agent waits for an answer.
pub(super) fn event(
    index: usize,
    item: &TurnItem,
    inherited: bool,
    selectable: impl Fn(usize) -> Selectable,
) -> AnyElement {
    let event = Event::of(item, inherited);
    let symbol = |size: f32, color| match event.icon {
        event::Icon::Stop => log_icon(Icon::CircleStop, size, color),
        event::Icon::Fork => log_icon(Icon::GitFork, size, color),
        event::Icon::Handoff => log_icon(Icon::ArrowRightLeft, size, color),
        event::Icon::T3 => mark(Mark::R3, size, color),
        event::Icon::Key => log_icon(Icon::KeyRound, size, color),
        event::Icon::Link => log_icon(Icon::Link, size, color),
        event::Icon::Check => log_icon(Icon::Check, size, color),
        event::Icon::Lock => log_icon(Icon::Lock, size, color),
    };
    if event.is_question {
        return card()
            .rounded(px(theme().round(12.)))
            .p(px(4.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .min_h(px(36.))
                    .px(px(10.))
                    .py(px(6.))
                    .gap(px(8.))
                    .child(symbol(16., theme().warning))
                    .child(
                        div()
                            .min_w_0()
                            .font_weight(FontWeight::MEDIUM)
                            .child(Words::new(event.label.clone(), selectable(0))),
                    ),
            )
            .children(event.detail.clone().map(|detail| {
                div().px(px(10.)).pb(px(8.)).text_color(theme().muted).child(Words::new(detail, selectable(1)))
            }))
            .into_any_element();
    }
    let color = if event.failed { theme().error } else { theme().muted };
    let is_answered = matches!(item.body, ItemBody::Secret(_) | ItemBody::LinkRequest | ItemBody::HandoffRequest);
    let is_step = matches!(item.body, ItemBody::InterruptResult(_));
    // Only the end of a run is a step like the others.
    let around = if is_step { 2. } else { 6. };
    line(("event", index))
        .my(px(around))
        .child(cell(symbol(if is_answered { 14. } else { 16. }, fade(color, if is_step { 0.7 } else { 1. }))))
        .child(ui::cut_off(event.label.clone()).flex_none().max_w_full().text_color(color))
        .children(event.detail.clone().map(|detail| ui::cut_off(detail).text_color(fade(color, 0.7))))
        .when(matches!(item.body, ItemBody::ThreadCreated(_)), |line| {
            line.child(small("Open chat", theme().muted).font_weight(FontWeight::MEDIUM).ml(px(4.)))
        })
        .into_any_element()
}

/// Whether the row of a subagent has a mark that turns.
pub(super) fn is_busy(agent: &Agent) -> bool {
    !matches!(agent.status, ItemStatus::Failed | ItemStatus::Completed | ItemStatus::Idle) && !agent.is_settled()
}

/// `steps` says how far the mark of a busy one has turned.
pub(super) fn subagent(index: usize, agent: &Agent, steps: u32) -> AnyElement {
    let has_failed = agent.status == ItemStatus::Failed;
    let detail = if has_failed { theme().error } else { theme().muted };
    let outcome = match agent.status {
        ItemStatus::Failed => icon(Icon::X, 14., theme().error),
        ItemStatus::Completed => icon(Icon::Check, 14., theme().success),
        _ if is_busy(agent) => turned(icon(Icon::LoaderCircle, 14., theme().muted), steps),
        _ => icon(Icon::CircleStop, 14., theme().muted),
    };
    line(("subagent", index))
        .my(px(2.))
        .child(cell(log_icon(Icon::Bot, 16., icon_color())))
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_baseline()
                .gap(px(8.))
                .child(ui::cut_off(ui::shared(&agent.title)).flex_none().max_w_full().font_weight(FontWeight::MEDIUM))
                .children(agent.detail.as_ref().map(|text| ui::cut_off(ui::shared(text)).flex_1().text_color(detail))),
        )
        .children(agent.elapsed(Ts::now()).map(|elapsed| small(elapsed, theme().muted)))
        .child(outcome)
        .into_any_element()
}

/// Stands in for a page that the agent made. Showing it takes a browser.
pub(super) fn page(page: &Page) -> AnyElement {
    card()
        .flex()
        .items_center()
        .mx(px(4.))
        .px(px(12.))
        .py(px(10.))
        .gap(px(12.))
        .rounded(px(theme().round(12.)))
        .child(icon(Icon::LayoutGrid, 16., theme().muted))
        .child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(ui::cut_off(ui::shared(&page.title)).font_weight(FontWeight::MEDIUM).line_height(px(20.)))
                .child(small("Rendered page. Open the thread in T3 Code to see it.", theme().muted)),
        )
        .into_any_element()
}

/// The title of a request, and whether it is about a command.
fn approval_kind(approval: &ApprovalRequest) -> (&'static str, bool) {
    match approval.request_kind.as_deref() {
        Some("command") => ("Command approval", true),
        Some("file-change") => ("File change approval", false),
        Some("file-read") => ("File read approval", false),
        Some("permission") => ("App permission approval", false),
        Some("mcp-elicitation") => ("App access approval", false),
        _ => ("Approval requested", false),
    }
}

/// What the agent asks for.
pub(super) fn request(approval: &ApprovalRequest) -> Arc<str> {
    let prompt = approval.prompt.as_ref().filter(|prompt| !prompt.trim().is_empty());
    prompt.cloned().unwrap_or_else(|| approval_kind(approval).0.into())
}

/// The title of a plan, and what follows it.
pub(super) fn plan_parts(document: &Document) -> (Arc<str>, &[Arc<Block>]) {
    if let Some((first, rest)) = document.blocks.split_first()
        && let Block::Heading(_, title) = &**first
    {
        return (title.text.clone(), rest);
    }
    ("Proposed plan".into(), &document.blocks)
}

/// Something the agent may only do once the user allows it.
pub(super) fn approval(work: &Work, selectable: Selectable, fonts: &Fonts) -> AnyElement {
    let ItemBody::Approval(approval) = &work.item.body else { return div().into_any_element() };
    let (title, is_command) = approval_kind(approval);
    let request = Words::new(request(approval), selectable);
    card()
        .flex()
        .flex_col()
        .my(px(6.))
        .p(px(12.))
        .gap(px(10.))
        .rounded(px(theme().round(12.)))
        .text_size(px(12.))
        .line_height(px(16.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(icon(Icon::Shield, 16., theme().warning))
                .child(div().text_size(px(14.)).line_height(px(20.)).font_weight(FontWeight::MEDIUM).child(title)),
        )
        .child(
            div()
                .rounded(px(theme().round(8.)))
                .border_1()
                .border_color(theme().border)
                .bg(theme().background)
                .px(px(10.))
                .py(px(8.))
                .map(|request| match is_command {
                    true => request.font_family(fonts.code.clone()).text_color(fade(theme().foreground, 0.85)),
                    false => request.text_color(theme().muted),
                })
                .child(request),
        )
        .child(div().text_color(theme().muted).child("Answer this in T3 Code."))
        .into_any_element()
}

impl ThreadView {
    pub(super) fn more_subagents(
        &self,
        index: usize,
        toggle: &Toggle,
        count: usize,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = if open { "Show less".into() } else { SharedString::from(format!("Show {count} more")) };
        let toggle = toggle.clone();
        div()
            .flex()
            .pl(px(28.))
            .child(
                div()
                    .id(("more-subagents", index))
                    .flex()
                    .items_center()
                    .h(px(24.))
                    .px(px(4.))
                    .gap(px(4.))
                    .cursor_pointer()
                    .text_size(px(12.))
                    .line_height(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(theme().muted)
                    .hover(|style| style.text_color(theme().foreground))
                    .child(label)
                    .child(icon(if open { Icon::ChevronUp } else { Icon::ChevronDown }, 14., theme().muted))
                    .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx))),
            )
            .into_any_element()
    }

    /// What the agent wants to do, for the user to agree to.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn plan(
        &mut self,
        index: usize,
        row: &Row,
        document: &Document,
        toggle: &Toggle,
        open: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        const PADDING: f32 = 20.;
        const SIDE: f32 = 4.;
        const TALLEST: f32 = 416.;
        let (title, blocks) = plan_parts(document);
        let setting = Setting::new(self.width - 2. * (SIDE + PADDING + 1.), Type::body());
        let canvas = self.canvas(&row.id, blocks, setting, window, cx);
        let is_long = canvas.height > TALLEST;
        let toggle = toggle.clone();
        let text = CanvasElement::new(canvas)
            .on_picture(self.opens_picture(&row.id, cx))
            .selectable(self.selectable(&row.id, 1));
        let text = if is_long && !open {
            let color = theme().plan;
            let fade_out = linear_gradient(180., linear_color_stop(fade(color, 0.), 0.), linear_color_stop(color, 1.));
            div()
                .relative()
                .h(px(TALLEST))
                // Numbers of lists can stand out on the left.
                .ml(px(-PADDING))
                .pl(px(PADDING))
                .overflow_hidden()
                .child(text)
                .child(div().absolute().left_0().right_0().bottom_0().h(px(96.)).bg(fade_out))
        } else {
            div().child(text)
        };
        let button = is_long.then(|| {
            let label = if open { "Collapse plan" } else { "Expand plan" };
            let button = ui::outline_button(("whole-plan", index), label).h(px(28.)).px(px(9.)).cursor_pointer();
            let button = button.on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx)));
            div().flex().justify_center().mt(px(16.)).child(button)
        });
        let badge = div()
            .flex_none()
            .px(px(5.))
            .py(px(1.))
            .rounded(px(theme().round(4.)))
            .bg(theme().badge)
            .text_size(px(12.))
            .line_height(px(16.))
            .font_weight(FontWeight::MEDIUM)
            .child("Plan");
        div()
            .px(px(SIDE))
            .py(px(2.))
            .child(
                div()
                    .rounded(px(theme().round(16.)))
                    .border_1()
                    .border_color(fade(theme().border, 0.8))
                    .bg(theme().plan)
                    .p(px(PADDING))
                    .child(
                        div().flex().items_center().gap(px(8.)).child(badge).child(
                            div()
                                .min_w_0()
                                .truncate()
                                .flex_1()
                                .font_weight(FontWeight::MEDIUM)
                                .child(Words::new(ui::shared(&title), self.selectable(&row.id, 0))),
                        ),
                    )
                    .child(div().mt(px(16.)).child(text))
                    .children(button),
            )
            .into_any_element()
    }
}
