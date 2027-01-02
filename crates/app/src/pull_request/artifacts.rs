//! The last tab: what was made for the pull request, such as reports.

use std::sync::Arc;

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, px,
};
use r3code_core::pull_request::{
    Part,
    model::{self, Artifact, Detail, short},
};
use rustc_hash::FxHashMap;

use super::{
    PullRequestView, actions,
    parts::{self, INSET, Tone},
};
use crate::{
    assets::{Icon, icon},
    theme::{Fonts, fade, theme},
    ui,
};

#[derive(Default)]
pub struct Artifacts {
    /// Counted from zero.
    page: u32,
    list: Option<Arc<model::Artifacts>>,
    failure: Option<SharedString>,
    /// The one that shows what is in it.
    open: Option<u64>,
    /// The web pages that were read, as a block of code.
    html: FxHashMap<u64, Arc<str>>,
    is_asked: bool,
}

/// What an artifact's page is called on the host, next to the pull request's own.
fn url_of(detail: &Detail, number: u64) -> String {
    format!("{}/artifacts/{number}", detail.url)
}

/// Text as code in Markdown. The fence is longer than any in the text.
fn as_code(html: &str) -> Arc<str> {
    let longest = html.split(|letter| letter != '`').map(str::len).max().unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}html\n{html}\n{fence}").into()
}

impl PullRequestView {
    pub(super) fn load_artifacts(&mut self) {
        let head = self.detail.as_ref().and_then(|detail| detail.head_sha.clone());
        self.artifacts.is_asked = true;
        self.artifacts.failure = None;
        self.load(Part::Artifacts { page: self.artifacts.page + 1, head, html: None });
    }

    pub(super) fn show_artifacts(&mut self) {
        if !self.artifacts.is_asked {
            self.load_artifacts();
        }
    }

    pub(super) fn set_artifacts(&mut self, page: u32, html: Option<u64>, list: Arc<model::Artifacts>) {
        if let Some(number) = html {
            if let Some(html) = &list.html {
                self.artifacts.html.insert(number, as_code(html));
            }
        } else if page == self.artifacts.page + 1 {
            self.artifacts.list = Some(list);
            self.artifacts.failure = None;
        }
    }

    pub(super) fn could_not_read_artifacts(&mut self, reason: SharedString) {
        self.artifacts.failure = Some(reason);
    }

    fn turn_artifacts(&mut self, page: u32, cx: &mut Context<Self>) {
        (self.artifacts.page, self.artifacts.list, self.artifacts.open) = (page, None, None);
        self.load_artifacts();
        cx.notify();
    }

    fn open_artifact(&mut self, artifact: &Artifact, cx: &mut Context<Self>) {
        let is_open = self.artifacts.open == Some(artifact.number);
        self.artifacts.open = (!is_open).then_some(artifact.number);
        if let Some(updated_at) = artifact.html_updated_at.clone().filter(|_| !is_open)
            && !self.artifacts.html.contains_key(&artifact.number)
        {
            let head = self.detail.as_ref().and_then(|detail| detail.head_sha.clone());
            let html = Some((artifact.number, updated_at));
            self.load(Part::Artifacts { page: self.artifacts.page + 1, head, html });
        }
        cx.notify();
    }

    pub(super) fn artifacts_page(
        &mut self,
        detail: &Arc<Detail>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if let Some(reason) = self.artifacts.failure.clone() {
            let retry = parts::live(
                parts::button("retry-artifacts", None, "Try again", Tone::Outline),
                true,
                cx.listener(|this, _, _, cx| {
                    this.load_artifacts();
                    cx.notify();
                }),
            );
            let buttons = vec![retry.into_any_element()];
            return super::header::notice("Could not load artifacts".into(), reason, buttons).into_any_element();
        }
        let Some(list) = self.artifacts.list.clone() else {
            return parts::skeleton(self.width).into_any_element();
        };
        if list.items.is_empty() && self.artifacts.page == 0 {
            return nothing().into_any_element();
        }
        let mut rows = Vec::new();
        for artifact in &list.items {
            rows.push(self.artifact(detail, artifact, window, cx));
        }
        let page = self.artifacts.page;
        let turns = (page > 0 || list.has_next_page).then(|| {
            let back = parts::button("previous-artifacts", None, "Previous", Tone::Outline);
            let forth = parts::button("next-artifacts", None, "Next", Tone::Outline);
            let turn_back = cx.listener(move |this, _: &ClickEvent, _, cx| {
                this.turn_artifacts(page.saturating_sub(1), cx);
            });
            let turn_forth = cx.listener(move |this, _: &ClickEvent, _, cx| this.turn_artifacts(page + 1, cx));
            div().flex().justify_between().py(px(12.)).child(parts::live(back, page > 0, turn_back)).child(parts::live(
                forth,
                list.has_next_page,
                turn_forth,
            ))
        });
        div()
            .id("artifacts")
            .size_full()
            .overflow_y_scroll()
            .px(px(INSET))
            .pb(px(80.))
            .children(rows)
            .children(turns)
            .into_any_element()
    }

    fn artifact(
        &mut self,
        detail: &Arc<Detail>,
        artifact: &Artifact,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let fonts = Fonts::get(cx).clone();
        let is_page = artifact.html_updated_at.is_some();
        let can_open = artifact.markdown.is_some() || is_page;
        let is_open = can_open && self.artifacts.open == Some(artifact.number);
        let url = url_of(detail, artifact.number);
        let about = div()
            .flex()
            .gap(px(8.))
            .text_color(theme().muted)
            .children(artifact.author.as_ref().map(|author| ui::cut_off(format!("@{author}"))))
            .children(
                artifact
                    .commit_sha
                    .as_ref()
                    .map(|sha| div().font_family(fonts.code.clone()).child(SharedString::new(short(sha)))),
            );
        let name = div()
            .flex_1()
            .min_w_0()
            .child(
                div()
                    .text_size(px(14.))
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .child(ui::shared(&artifact.name)),
            )
            .child(about);
        let end = match (can_open, is_open) {
            (false, _) => icon(Icon::ExternalLink, 14., theme().muted),
            (true, false) => icon(Icon::ChevronRight, 16., theme().muted),
            (true, true) => icon(Icon::ChevronDown, 16., theme().muted),
        };
        let (opened, own_url) = (artifact.clone(), url.clone());
        let row = div()
            .id(("artifact", artifact.number))
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(8.))
            .py(px(10.))
            .rounded(px(theme().round(6.)))
            .cursor_pointer()
            .hover(|style| style.bg(fade(theme().accent, 0.5)))
            .child(icon(if is_page { Icon::CodeXml } else { Icon::FileText }, 16., theme().muted).flex_none())
            .child(name)
            .child(end.flex_none())
            .on_click(cx.listener(
                move |this, _, _, cx| {
                    if can_open { this.open_artifact(&opened, cx) } else { cx.open_url(&own_url) }
                },
            ));
        let content = is_open.then(|| self.artifact_content(detail, artifact, url, window, cx));
        div().py(px(4.)).border_b_1().border_color(fade(theme().border, 0.6)).child(row).children(content)
    }

    fn artifact_content(
        &mut self,
        detail: &Detail,
        artifact: &Artifact,
        url: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let width = self.width - 2. * INSET - 16.;
        let text = artifact.markdown.clone().and_then(|body| {
            let canvas = self.text(&body, width, window, cx)?;
            Some(self.readable(&body, canvas, cx))
        });
        let html =
            artifact.html_updated_at.as_ref().map(|_| match self.artifacts.html.get(&artifact.number).cloned() {
                Some(html) => {
                    let canvas = self.text(&html, width, window, cx).map(|canvas| self.readable(&html, canvas, cx));
                    div().id(("html", artifact.number)).max_h(px(320.)).overflow_y_scroll().children(canvas)
                }
                None => parts::muted("Loading...").id(("html", artifact.number)),
            });
        let open = div()
            .id(("open-artifact", artifact.number))
            .flex()
            .items_center()
            .gap(px(4.))
            .text_color(theme().muted)
            .cursor_pointer()
            .hover(|style| style.text_color(theme().foreground))
            .child(actions::open_label(detail))
            .child(icon(Icon::ExternalLink, 14., theme().muted))
            .on_click(move |_, _, cx| cx.open_url(&url));
        div().flex().flex_col().gap(px(8.)).p(px(8.)).children(text).children(html).child(div().flex().child(open))
    }
}

fn nothing() -> Div {
    div()
        .flex()
        .flex_col()
        .size_full()
        .items_center()
        .justify_center()
        .gap(px(12.))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(36.))
                .rounded(px(theme().round(8.)))
                .border_1()
                .border_color(theme().border)
                .bg(theme().card)
                .child(icon(Icon::PackageOpen, 18., theme().foreground)),
        )
        .child(
            div()
                .text_size(px(14.))
                .line_height(px(20.))
                .font_weight(FontWeight::MEDIUM)
                .child("No artifacts for this revision"),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code_cannot_end_its_block_early() {
        assert_eq!(&*as_code("<p>"), "```html\n<p>\n```");
        assert_eq!(&*as_code("a ```` b"), "`````html\na ```` b\n`````");
    }
}
