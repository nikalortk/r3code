//! What shows while the pointer rests on something in the header.

use std::time::Duration;

use gpui::{
    AnyView, App, AppContext, Context, Div, Entity, IntoElement, ParentElement, Render, Styled, Window, div, px,
};
use r3code_core::pull_request::model::{Action, Breakdown, Lines, UpdateMethod};

use super::{
    PullRequestView,
    parts::{self, Tone},
};
use crate::{
    assets::Icon,
    theme::{Fonts, fade, theme},
    ui::{self, grouped},
};

pub const DELAY: Duration = ui::TIP_DELAY;

/// Says how far the branch is behind its base, and catches up.
struct Behind(Entity<PullRequestView>);

/// How many of the changed lines are code, tests and so on.
struct Kinds(Entity<PullRequestView>);

pub fn behind(page: Entity<PullRequestView>, cx: &mut App) -> AnyView {
    cx.new(|cx| {
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        Behind(page)
    })
    .into()
}

pub fn breakdown(page: Entity<PullRequestView>, cx: &mut App) -> AnyView {
    page.update(cx, |page, _| page.ask_for_breakdown());
    cx.new(|cx| {
        cx.observe(&page, |_, _, cx| cx.notify()).detach();
        Kinds(page)
    })
    .into()
}

impl Render for Behind {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text = Fonts::get(cx).text.clone();
        let frame = ui::tip_frame().font_family(text).p(px(12.)).flex().flex_col().gap(px(8.));
        let page = self.0.read(cx);
        let Some(detail) = page.detail.clone() else { return frame };
        let can_run = detail.can(Action::UpdateBranch) && page.running().is_none();
        let by = match detail.behind_by {
            Some(1) => " by 1 commit".into(),
            Some(count) => format!(" by {} commits", grouped(count)),
            None => String::new(),
        };
        let buttons = detail.update_methods().into_iter().enumerate().map(|(index, method)| {
            let word = if method == UpdateMethod::Rebase { "Update with rebase" } else { "Update branch" };
            let button = parts::small_button(("update", index), Some(Icon::GitMerge), word, Tone::Outline, 12.);
            let page = self.0.clone();
            parts::live(button, can_run, move |_, _, cx| page.update(cx, |page, cx| page.update_branch(method, cx)))
        });
        let buttons: Vec<_> = buttons.filter(|_| detail.can(Action::UpdateBranch)).collect();
        frame
            .child(format!("This branch is out-of-date with {}{by}.", detail.base_branch))
            .child(parts::muted("Changes can be cleanly merged."))
            .child(div().flex().gap(px(8.)).children(buttons))
    }
}

impl Render for Kinds {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let fonts = Fonts::get(cx).clone();
        let frame = ui::tip_frame().font_family(fonts.text.clone());
        let page = self.0.read(cx);
        let Some(detail) = page.detail.as_ref() else { return frame };
        let total = Lines { additions: detail.additions, deletions: detail.deletions };
        let Some(kinds) = page.breakdown else {
            return frame.child(row("Total", total, &fonts));
        };
        let rows = rows(&kinds).into_iter().map(|(name, lines)| row(name, lines, &fonts));
        let line = div().h(px(1.)).my(px(4.)).bg(fade(theme().border, 0.6));
        frame.flex().flex_col().gap(px(2.)).children(rows).child(line).child(row("Total", total, &fonts))
    }
}

/// The kinds that have any changed lines.
fn rows(kinds: &Breakdown) -> Vec<(&'static str, Lines)> {
    let all = [
        ("Code", kinds.code),
        ("Tests", kinds.tests),
        ("Mocks", kinds.mocks),
        ("Generated", kinds.generated),
        ("Docs", kinds.docs),
    ];
    all.into_iter().filter(|(_, lines)| lines.additions + lines.deletions > 0).collect()
}

fn row(name: &'static str, lines: Lines, fonts: &Fonts) -> Div {
    div().flex().justify_between().gap(px(16.)).child(parts::muted(name)).child(parts::lines(
        lines.additions,
        lines.deletions,
        12.,
        fonts,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_kinds_with_changes_are_listed() {
        let some = Lines { additions: 3, deletions: 0 };
        let none = Lines::default();
        let kinds = Breakdown { code: some, tests: none, mocks: none, generated: none, docs: some };
        assert_eq!(rows(&kinds).iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["Code", "Docs"]);
    }
}
