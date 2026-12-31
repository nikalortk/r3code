//! What the agent wrote, and the lines that sum up its turns.

use gpui::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::{
    markdown::Block,
    model::{Id, ItemStatus, TurnItem},
    time::{Ts, whole_seconds},
    timeline::{Reply, Row, Same, Toggle},
};

use super::{
    INSET, ThreadView,
    motion::{Light, lit, width_of},
    small, small_button,
};
use crate::{
    assets::{Icon, icon},
    canvas::CanvasElement,
    document::Setting,
    text::Type,
    theme::{Fonts, fade, theme},
};

const FOLD: &str = "fold";

impl ThreadView {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn block(
        &mut self,
        index: usize,
        row: &Row,
        block: &Same<Block>,
        reply: &Id,
        is_first: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let setting = Setting::new(self.width - 2. * INSET, Type::body());
        let canvas = self.canvas(&row.id, std::slice::from_ref(&block.0), setting, window, cx);
        self.reply_part(index, reply, cx)
            .when(is_first, |part| part.pt(px(2.)))
            .child(
                CanvasElement::new(canvas)
                    .on_picture(self.opens_picture(&row.id, cx))
                    .selectable(self.selectable(&row.id, 0)),
            )
            .into_any_element()
    }

    /// The pointer on any part of a reply shows the line below it.
    fn reply_part(&self, index: usize, reply: &Id, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let reply = reply.clone();
        div().id(("reply", index)).px(px(INSET)).on_hover(cx.listener(move |this, is_hovered: &bool, _, cx| {
            if *is_hovered {
                this.hovered = Some(reply.clone());
            } else if this.hovered.as_ref() == Some(&reply) {
                this.hovered = None;
            }
            cx.notify();
        }))
    }

    pub(super) fn meta(
        &mut self,
        index: usize,
        reply: &Reply,
        item: &TurnItem,
        id: &Id,
        after_tools: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let is_shown = after_tools || self.hovered.as_ref() == Some(id);
        let line = div().flex().items_center().h(px(24.)).gap(px(8.)).when(is_shown, |line| {
            line.children((item.status != ItemStatus::Completed).then(|| badge(status(item.status), Fonts::get(cx))))
                .when(!reply.text.trim().is_empty() && !reply.streaming, |line| {
                    line.child(small_button(("copy-reply", index), Icon::Copy, theme().foreground))
                        .child(small_button(("fork", index), Icon::GitFork, theme().foreground))
                        .child(small_button(("answer", index), Icon::Reply, theme().muted))
                })
                .when(!reply.streaming, |line| line.child(small(self.time(item.updated_at), theme().muted)))
        });
        self.reply_part(index, id, cx).when(after_tools, |part| part.pt(px(2.))).child(line).into_any_element()
    }

    /// "Worked for 6m 53s", which opens to the steps of a turn.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn fold(
        &mut self,
        index: usize,
        label: &str,
        toggle: &Toggle,
        open: bool,
        created_at: Ts,
        agents: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let label = match agents {
            _ if open => SharedString::new(label),
            0 => SharedString::new(label),
            1 => format!("{label} · 1 active agent").into(),
            count => format!("{label} · {count} active agents").into(),
        };
        underlined()
            .id(("fold", index))
            .group(FOLD)
            .child(self.disclosure(index, label, toggle, open, cx))
            .child(
                div()
                    .invisible()
                    .group_hover(FOLD, |style| style.visible())
                    .child(small(self.time(created_at), theme().muted).mr(px(4.))),
            )
            .into_any_element()
    }

    pub(super) fn attempt(
        &mut self,
        index: usize,
        label: &str,
        toggle: &Toggle,
        open: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        underlined()
            .justify_start()
            .child(self.disclosure(index, SharedString::new("Superseded attempt"), toggle, open, cx))
            .child(small(SharedString::new(label), theme().muted))
            .into_any_element()
    }

    fn disclosure(
        &self,
        index: usize,
        label: SharedString,
        toggle: &Toggle,
        open: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let toggle = toggle.clone();
        div()
            .id(("disclosure", index))
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(INSET))
            .cursor_pointer()
            .text_color(theme().muted)
            .hover(|style| style.text_color(theme().foreground))
            .child(label)
            .child(icon(if open { Icon::ChevronDown } else { Icon::ChevronRight }, 14., theme().muted))
            .on_click(cx.listener(move |this, _, _, cx| this.toggle(&toggle, cx)))
    }
}

/// A line with a rule below it.
fn underlined() -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.))
        .pt(px(4.))
        .pr(px(2.))
        .pb(px(8.))
        .border_b_1()
        .border_color(fade(theme().border, 0.6))
}

/// How long the agent has been at it. The time is worked out for every frame.
/// `compacting` says how far the light on the line has moved, while the context is made smaller.
pub(super) fn working(since: Option<Ts>, compacting: Option<u32>, window: &Window, cx: &App) -> AnyElement {
    let elapsed = since.map(|since| whole_seconds((Ts::now().0 - since.0).max(0)));
    let line = underlined().justify_start().gap(px(6.)).px(px(INSET)).text_color(theme().muted);
    let Some(steps) = compacting else {
        let label = elapsed.map_or("Working...".into(), |elapsed| format!("Working for {elapsed}"));
        return line.child(SharedString::from(label)).into_any_element();
    };
    let label = SharedString::from(elapsed.map_or("Compacting…".into(), |elapsed| format!("Compacting for {elapsed}")));
    /// From the line's start to its label.
    const START: f32 = 18.;
    let light = Light::over_line(steps, START + width_of(&label, window, cx));
    line.child(icon(Icon::Minimize, 12., light.on(6., theme().muted)))
        .child(lit(label, light.from(START), window, cx))
        .into_any_element()
}

/// Marks a reply that was cut off.
pub(super) fn interrupted(fonts: &Fonts) -> AnyElement {
    div().flex().px(px(INSET)).child(badge("interrupted", fonts)).into_any_element()
}

fn badge(label: &'static str, fonts: &Fonts) -> Div {
    div()
        .flex()
        .flex_none()
        .items_center()
        .px(px(6.))
        .py(px(2.))
        .rounded(px(theme().circle(20.)))
        .border_1()
        .border_color(fade(theme().border, 0.7))
        .font_family(fonts.code.clone())
        .text_size(px(10.))
        .line_height(px(14.))
        .text_color(theme().muted)
        .child(label)
}

fn status(status: ItemStatus) -> &'static str {
    match status {
        ItemStatus::Pending => "pending",
        ItemStatus::Running => "running",
        ItemStatus::Waiting => "waiting",
        ItemStatus::Idle => "idle",
        ItemStatus::Completed => "completed",
        ItemStatus::Failed => "failed",
        ItemStatus::Cancelled => "cancelled",
        ItemStatus::Interrupted => "interrupted",
        ItemStatus::Unknown => "unknown",
    }
}
