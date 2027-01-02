//! People on the host: their pictures, their names, and what they think of the pull request.

use std::sync::Arc;

use gpui::{
    Context, Div, FontWeight, Hsla, InteractiveElement, ObjectFit, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, StyledImage, div, img, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Asset, ImageRequest},
    pull_request::{
        conversation::Outcome,
        model::{Actor, Decision, Detail, Verdict},
    },
    raster::{Fit, Space},
};

use super::{
    PullRequestView,
    parts::{self, AVATAR},
};
use crate::{
    assets::{Icon, icon},
    images::Loaded,
    theme::{cover, fade, theme},
    ui,
};

/// The name and the login, for a tip.
fn full_name(actor: Option<&Actor>) -> String {
    let login = parts::login(actor);
    match actor.and_then(|actor| actor.name.as_ref()).filter(|name| !name.is_empty() && ***name != *login) {
        Some(name) => format!("{name} (@{login})"),
        None => login.to_string(),
    }
}

/// Where the host tells more about someone.
fn profile_url(actor: &Actor, detail: &Detail) -> Option<String> {
    let (scheme, rest) = detail.url.split_once("://")?;
    let host = rest.split('/').next()?;
    if !matches!(&*detail.provider, "github" | "gitlab" | "forgejo") {
        return None;
    }
    Some(match actor.login.strip_suffix("[bot]") {
        Some(app) => format!("{scheme}://{host}/apps/{app}"),
        None => format!("{scheme}://{host}/{}", actor.login),
    })
}

/// What a review came to: its color, its icon and its name.
fn verdict_look(verdict: Verdict) -> Option<(Hsla, Icon, &'static str)> {
    match verdict {
        Verdict::Approve => Some((theme().success, Icon::Check, "Approved")),
        Verdict::RequestChanges => Some((theme().error, Icon::X, "Changes requested")),
        Verdict::Comment | Verdict::Unknown => None,
    }
}

/// What all reviews together decided.
pub(super) fn decision_look(decision: Decision) -> Option<(Icon, Hsla, &'static str)> {
    match decision {
        Decision::Approved => Some((Icon::UserCheck, theme().success, "Approved")),
        Decision::ChangesRequested => Some((Icon::UserRoundX, theme().warning, "Changes requested")),
        Decision::Required => Some((Icon::UserRound, fade(theme().muted, 0.6), "Awaiting review")),
        Decision::Unknown => None,
    }
}

impl PullRequestView {
    /// Someone's picture. Until it is there, and without one, their letter stands in for it.
    pub(super) fn avatar(&self, actor: Option<&Actor>, size: f32, is_quiet: bool, cx: &mut Context<Self>) -> Div {
        let side = (size * self.scale).round() as u32;
        let picture = actor.and_then(|actor| actor.avatar_url.as_ref()).map(|url| {
            let space = Space { width: side, height: side, fit: Fit::Contain };
            let request = ImageRequest { asset: Asset::Web(url.clone()), space };
            self.images.update(cx, |images, _| images.get(request))
        });
        let avatar = match picture {
            Some(Loaded::Ready(picture)) => div().flex_none().size(px(size)).child(
                img(picture.image)
                    .size(px(size))
                    .rounded(px(theme().circle(size)))
                    .object_fit(ObjectFit::Cover)
                    .grayscale(is_quiet),
            ),
            _ => parts::letter(actor, size),
        };
        avatar.when(is_quiet, |avatar| avatar.opacity(0.45))
    }

    /// Someone's picture and name, which lead to their page on the host.
    pub(super) fn person(
        &self,
        id: impl Into<SharedString>,
        actor: Option<&Actor>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let profile = actor.zip(self.detail.as_ref()).and_then(|(actor, detail)| profile_url(actor, detail));
        let tip = format!("{}{}", full_name(actor), if profile.is_some() { " · Open profile" } else { "" });
        let person = div()
            .id(id.into())
            .flex()
            .min_w_0()
            .items_center()
            .gap(px(6.))
            .child(self.avatar(actor, AVATAR, false, cx))
            .child(ui::cut_off(parts::login(actor)).font_weight(FontWeight::MEDIUM).text_color(theme().foreground))
            .when_some(profile, |person, url| {
                person.cursor_pointer().hover(|style| style.underline()).on_click(move |_, _, cx| cx.open_url(&url))
            });
        ui::tipped(person, tip)
    }

    /// Everyone's picture, in a ring that says what they think of it.
    pub(super) fn reviewer_pictures(&self, reviewers: &[Outcome], cx: &mut Context<Self>) -> Div {
        const RING: f32 = 2.;
        let pictures = reviewers.iter().enumerate().map(|(index, outcome)| {
            let look = outcome.verdict.and_then(verdict_look);
            let name = full_name(outcome.actor.as_ref());
            let tip = match look {
                Some((_, _, word)) if outcome.is_outdated => format!("{name}: {word} earlier changes"),
                Some((_, _, word)) => format!("{name}: {word}"),
                None => name,
            };
            let whole = AVATAR + 2. * RING;
            let picture = div()
                .id(("reviewer", index))
                .relative()
                .flex_none()
                .size(px(whole))
                .rounded(px(theme().circle(whole)))
                .p(px(RING))
                // The pictures overlap, but the rings of most don't.
                .when(index > 0, |picture| picture.ml(px(-4. - 2. * RING)))
                .when_some(look, |picture, (color, ..)| {
                    let part = if outcome.is_outdated { 0.35 } else { 1. };
                    picture.bg(cover(theme().background, fade(color, part)))
                })
                .child(self.avatar(outcome.actor.as_ref(), AVATAR, false, cx))
                .children(look.map(|(color, symbol, _)| mark(color, symbol, outcome.is_outdated)));
            ui::tipped(picture, tip)
        });
        div().flex().flex_none().items_center().ml(px(-RING)).children(pictures.collect::<Vec<_>>())
    }

    /// What all reviews together decided, in words.
    pub(super) fn decision(&self, detail: &Detail) -> Option<Div> {
        let (symbol, color, word) = decision_look(detail.review_decision)?;
        Some(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .text_color(theme().muted)
                .child(icon(symbol, 14., color))
                .child(word),
        )
    }
}

/// A verdict's sign at the corner of a picture. Its shape says it without the color.
fn mark(color: Hsla, symbol: Icon, is_outdated: bool) -> Div {
    const SIZE: f32 = 12.;
    let sign = div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(SIZE - 2.))
        .rounded(px(theme().circle(SIZE)))
        .bg(color)
        .child(icon(symbol, SIZE - 4., theme().background));
    div()
        .absolute()
        .right(px(-2.))
        .bottom(px(-2.))
        .p(px(1.))
        .rounded(px(theme().circle(SIZE)))
        .bg(theme().background)
        .child(sign.when(is_outdated, |sign| sign.opacity(0.5)))
}

/// Everyone in a list, each only once and in the order they come.
pub(super) fn different<'a>(actors: impl Iterator<Item = Option<&'a Actor>>) -> Vec<&'a Actor> {
    let mut known: Vec<&Arc<str>> = Vec::new();
    actors
        .flatten()
        .filter(|actor| {
            let is_new = !known.contains(&&actor.login);
            known.push(&actor.login);
            is_new
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn actor(login: &str, name: Option<&str>) -> Actor {
        Actor { login: login.into(), name: name.map(Into::into), ..Actor::default() }
    }

    #[test]
    fn tips_say_the_whole_name() {
        assert_eq!(full_name(Some(&actor("mona", Some("Mona Lisa")))), "Mona Lisa (@mona)");
        assert_eq!(full_name(Some(&actor("mona", Some("mona")))), "mona");
        assert_eq!(full_name(None), "ghost");
    }

    #[test]
    fn people_and_apps_have_pages_on_the_host() {
        let json = r#"{"provider":"github","repository":"o/r","number":7,"title":"t","url":"https://github.com/o/r/pull/7",
            "state":"open","headBranch":"a","baseBranch":"main","createdAt":"2026-01-01T00:00:00Z",
            "updatedAt":"2026-01-01T00:00:00Z"}"#;
        let detail: Detail = serde_json::from_str(json).expect("a pull request");
        let url = |login: &str| profile_url(&actor(login, None), &detail);
        assert_eq!(url("mona").as_deref(), Some("https://github.com/mona"));
        assert_eq!(url("linter[bot]").as_deref(), Some("https://github.com/apps/linter"));
    }

    #[test]
    fn everyone_is_counted_once() {
        let (mona, leo) = (actor("mona", None), actor("leo", None));
        let all = different([Some(&mona), None, Some(&leo), Some(&mona)].into_iter());
        assert_eq!(all, [&mona, &leo]);
    }
}
