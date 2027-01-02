//! What people said: texts, reactions, and conversations with their replies.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, ClickEvent, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Asset, ImageRequest},
    markdown::{Document, Flavor},
    pull_request::{
        Part,
        change::Kind,
        conversation::{Conversation, Judged, visible_body},
        handoff::Finding,
        model::{Comment, Reaction},
    },
    raster::Fit,
};

use super::{
    Popup, PullRequestView,
    fields::Field,
    parts::{self, Tone},
};
use crate::{
    assets::{Icon, icon},
    canvas::{Canvas, CanvasElement},
    document::{Layouter, MAX_IMAGE, Setting},
    images::Loaded,
    text::Type,
    theme::{Fonts, fade, theme},
    thread::space,
    ui,
};

/// Comments that are longer only show this much at first.
const FOLDED: f32 = 240.;
const FADE: f32 = 40.;

/// Whether the server can load it. It can with the user's access to GitHub.
fn is_github_media(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let (host, path) = rest.split_once('/').unwrap_or((rest, ""));
    match host {
        "github.com" => path.starts_with("user-attachments/") || path.contains("/assets/") || path.contains("/raw/"),
        _ => host.ends_with(".githubusercontent.com"),
    }
}

/// Applies what the user changed to what the host said last.
fn with_reaction(reactions: &mut Vec<Reaction>, changed: r3code_core::pull_request::model::Reacted, is_added: bool) {
    match reactions.iter_mut().find(|known| known.content == changed) {
        Some(known) if known.viewer_has_reacted != is_added => {
            known.viewer_has_reacted = is_added;
            known.count = if is_added { known.count + 1 } else { known.count.saturating_sub(1) };
        }
        None if is_added => reactions.push(Reaction { content: changed, count: 1, viewer_has_reacted: true }),
        _ => {}
    }
    reactions.retain(|known| known.count > 0);
}

/// The name of what a review decided, and its color.
pub(super) fn judged_look(judged: Judged) -> Option<(&'static str, gpui::Hsla, Icon)> {
    match judged {
        Judged::Approved => Some(("Approved", theme().success, Icon::CircleCheck)),
        Judged::ChangesRequested => Some(("Changes requested", theme().warning, Icon::UserRoundX)),
        Judged::Dismissed => Some(("Dismissed", theme().muted, Icon::CircleSlash)),
        Judged::Commented | Judged::Nothing => None,
    }
}

impl PullRequestView {
    /// Lays out Markdown, or finds the layout from before. `None` without anything to read.
    pub(super) fn text(
        &mut self,
        body: &Arc<str>,
        width: f32,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Option<Rc<Canvas>> {
        let document = match self.documents.get(body) {
            Some(known) => known.clone(),
            None => {
                let document = Rc::new(Document::parse(&visible_body(body)?.into(), Flavor::Reply, None));
                self.documents.insert(body.clone(), document.clone());
                document
            }
        };
        let arrived = self.images.read(cx).arrived();
        if let Some(canvas) = self.layouts.get(&document.blocks, width, arrived) {
            return Some(canvas);
        }
        let fonts = Fonts::get(cx).clone();
        let space = space((MAX_IMAGE, MAX_IMAGE), Fit::Contain, window);
        let folder = self.folder.clone();
        let mut images = |source: &str, _: (f32, f32)| match &folder {
            Some(cwd) if is_github_media(source) => {
                let asset = Asset::GithubMedia { cwd: cwd.clone(), url: source.into() };
                self.images.update(cx, |images, _| images.get(ImageRequest { asset, space }))
            }
            _ => Loaded::Missing,
        };
        let setting = Setting::new(width, Type::body());
        let mut layouter = Layouter { window, fonts: &fonts, images: &mut images, setting, leaf: 0 };
        let canvas = Rc::new(layouter.lay_out(&document.blocks));
        self.awaits_images |= canvas.is_waiting;
        self.layouts.insert(&document.blocks, width, arrived, canvas.clone());
        Some(canvas)
    }

    /// The text of a comment, or the field to change it. Long ones only show their beginning.
    pub(super) fn comment_text(
        &mut self,
        comment: &Comment,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let editing = Field::Comment(comment.id.clone());
        if let Some(field) = self.field_with_buttons(&editing, "Comment", "Save", width, window, cx) {
            return Some(field);
        }
        let canvas = self.text(&comment.body, width, window, cx)?;
        let is_long = canvas.height > FOLDED;
        let is_open = self.unfolded.contains(&comment.id);
        let text = div().relative().child(CanvasElement::new(canvas));
        if !is_long {
            return Some(text.into_any_element());
        }
        let text = text.when(!is_open, |text| {
            let back = theme().background;
            let (below, above) = (linear_color_stop(back, 0.), linear_color_stop(fade(back, 0.), 1.));
            let end = div().absolute().bottom_0().left_0().right_0().h(px(FADE)).bg(linear_gradient(0., below, above));
            text.h(px(FOLDED)).overflow_hidden().child(end)
        });
        let id = comment.id.clone();
        let word = if is_open { "Show less" } else { "Show full comment" };
        let more = parts::live(
            parts::button(SharedString::from(format!("unfold-{id}")), None, word, Tone::Quiet),
            true,
            cx.listener(move |this, _, _, cx| {
                if !this.unfolded.remove(&id) {
                    this.unfolded.insert(id.clone());
                }
                this.remeasure();
                cx.notify();
            }),
        );
        Some(div().child(text).child(div().flex().mt(px(8.)).child(more)).into_any_element())
    }

    pub(super) fn can_react(&self) -> bool {
        self.detail.as_ref().is_some_and(|detail| detail.capabilities.reactions)
    }

    /// The reactions to a comment or the pull request itself, with those that are on their way.
    pub(super) fn reactions_of(&self, subject: Option<&Arc<str>>) -> Vec<Reaction> {
        let mut reactions = match subject {
            None => self.activity.as_ref().map(|activity| activity.reactions.clone()).unwrap_or_default(),
            Some(id) => {
                let mut comments = self.items.iter().flat_map(|item| item.comments());
                comments.find(|comment| comment.id == *id).map(|comment| comment.reactions.clone()).unwrap_or_default()
            }
        };
        for pending in &self.pending {
            if let Kind::React { subject: of, reaction, is_added } = &pending.change.kind
                && of.as_ref() == subject
            {
                with_reaction(&mut reactions, *reaction, *is_added);
            }
        }
        reactions
    }

    pub(super) fn reaction_bar(&self, subject: Option<&Arc<str>>, cx: &mut Context<Self>) -> Option<Div> {
        let reactions = self.reactions_of(subject);
        let can_react = self.can_react();
        if reactions.is_empty() && !can_react {
            return None;
        }
        let name = subject.map_or("pull-request", |id| id);
        let pill = |id: SharedString| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .px(px(7.))
                .rounded(px(theme().circle(24.)))
                .border_1()
                .border_color(fade(theme().border, 0.7))
                .text_color(theme().muted)
        };
        let pills = reactions.into_iter().map(|Reaction { content, count, viewer_has_reacted }| {
            let subject = subject.cloned();
            pill(format!("{name}-{content}").into())
                .when(viewer_has_reacted, |pill| {
                    pill.border_color(fade(theme().primary, 0.6))
                        .bg(fade(theme().primary, 0.1))
                        .text_color(theme().foreground)
                })
                .child(content.emoji())
                .child(SharedString::from(count.to_string()))
                .when(can_react, |pill| {
                    pill.cursor_pointer().hover(|style| style.border_color(fade(theme().primary, 0.6))).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let is_added = !viewer_has_reacted;
                            this.change(Kind::React { subject: subject.clone(), reaction: content, is_added }, cx);
                        }),
                    )
                })
        });
        let pills: Vec<_> = pills.collect();
        let add = can_react.then(|| {
            let subject = subject.cloned();
            pill(format!("{name}-add").into())
                .px(px(5.))
                .cursor_pointer()
                .hover(|style| style.border_color(fade(theme().primary, 0.6)))
                .child(icon(Icon::SmilePlus, 14., theme().muted))
                .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                    let popup = Popup::Reactions { subject: subject.clone(), at: event.position() };
                    this.show_popup(popup, window, cx);
                }))
        });
        Some(div().flex().flex_wrap().min_w_0().items_center().gap(px(4.)).children(pills).children(add))
    }

    /// What can be done with a comment.
    pub(super) fn comment_tools(
        &self,
        comment: &Comment,
        fixes: Option<&Arc<Conversation>>,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = |name: &str| SharedString::from(format!("{name}-{}", comment.id));
        let can_edit = self.detail.as_ref().is_some_and(|detail| detail.can_edit_comment(comment));
        let edit = can_edit.then(|| {
            let (of, body) = (Field::Comment(comment.id.clone()), comment.body.clone());
            ui::icon_button(id("edit"), Icon::Pencil, 24., 12., theme().muted).cursor_pointer().on_click(cx.listener(
                move |this, _, window, cx| {
                    this.open_field(of.clone(), &body, window, cx);
                },
            ))
        });
        let (comment_to_fix, thread) = (comment.clone(), fixes.cloned());
        let fix = visible_body(&comment.body).map(|_| {
            let button = parts::button(id("fix"), Some(Icon::Hammer), "Fix", Tone::Quiet);
            parts::live(
                button,
                true,
                cx.listener(move |this, _, _, cx| match &thread {
                    Some(thread) => this.fix(&Finding::Thread(thread), cx),
                    None => this.fix(&Finding::Comment(&comment_to_fix), cx),
                }),
            )
        });
        let open = comment.url.clone().map(|url| {
            ui::icon_button(id("open"), Icon::ExternalLink, 24., 12., theme().muted)
                .cursor_pointer()
                .on_click(move |_, _, cx| cx.open_url(&url))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(px(2.))
            .children(edit)
            .children(fix)
            .children(self.reaction_bar(Some(&comment.id), cx))
            .children(open)
    }

    /// Who wrote it, and when.
    pub(super) fn byline(&self, comment: &Comment) -> Div {
        div()
            .flex()
            .flex_1()
            .min_w_0()
            .items_center()
            .gap(px(8.))
            .text_color(theme().muted)
            .child(parts::person(comment.author.as_ref()))
            .children(comment.is_by_bot().then(|| parts::badge("bot", theme().muted)))
            .child(div().flex_none().child(parts::ago(comment.created_at)))
            .children(comment.edited_at.map(|_| div().flex_none().child("edited")))
    }

    /// "src/main.rs:12", and whether that line is still there.
    pub(super) fn place_of(&self, conversation: &Conversation, cx: &Context<Self>) -> Option<Div> {
        let thread = &conversation.thread;
        let path = thread.path.as_ref()?;
        let place = match thread.line {
            Some(line) => format!("{path}:{line}"),
            None => path.to_string(),
        };
        let place = ui::cut_off(place).font_family(Fonts::get(cx).code.clone());
        let row = div().flex().min_w_0().items_center().gap(px(6.)).text_color(theme().muted);
        Some(
            row.child(icon(Icon::FileCode, 12., theme().muted).flex_none())
                .child(place)
                .when(thread.is_outdated, |row| row.child(div().flex_none().child("Outdated"))),
        )
    }

    pub(super) fn resolve_button(&self, conversation: &Conversation, cx: &mut Context<Self>) -> Option<AnyElement> {
        let thread = &conversation.thread;
        let can_resolve = self.detail.as_ref().is_some_and(|detail| detail.can_resolve());
        if !(can_resolve && thread.can_resolve.unwrap_or(true)) {
            return None;
        }
        let is_sending = self.is_changing(|kind| matches!(kind, Kind::Resolve { thread: of, .. } if *of == thread.id));
        let word = if thread.is_resolved { "Unresolve" } else { "Resolve" };
        let button = parts::button(SharedString::from(format!("resolve-{}", thread.id)), None, word, Tone::Quiet);
        let (id, is_resolved) = (thread.id.clone(), !thread.is_resolved);
        let resolve = cx.listener(move |this, _: &ClickEvent, _, cx| {
            this.change(Kind::Resolve { thread: id.clone(), is_resolved }, cx);
        });
        Some(parts::live(button, !is_sending, resolve).into_any_element())
    }

    /// Below the last reply: the rest of them, and what the user has to say.
    pub(super) fn reply_tools(
        &mut self,
        conversation: &Conversation,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let thread = &conversation.thread;
        let more = thread.next_comments_cursor.clone().map(|cursor| {
            let is_loading = self.code.awaited_replies.contains(&thread.id);
            let word = match conversation.missing {
                _ if is_loading => "Loading replies...".into(),
                0 => "Load more replies".into(),
                missing => format!("Load {}", parts::counted(missing, "more reply").replace("replys", "replies")),
            };
            let button = parts::button(SharedString::from(format!("more-{}", thread.id)), None, word, Tone::Quiet);
            let id = thread.id.clone();
            parts::live(
                button,
                !is_loading,
                cx.listener(move |this, _, _, cx| {
                    this.code.awaited_replies.insert(id.clone());
                    this.load(Part::Replies { thread: id.clone(), cursor: cursor.clone() });
                    this.remeasure();
                    cx.notify();
                }),
            )
        });
        let field = Field::Reply(thread.id.clone());
        let can_reply = self.detail.as_ref().is_some_and(|detail| detail.can_reply());
        let reply = if self.has_field(&field) {
            self.field_with_buttons(&field, "Reply", "Reply", width, window, cx)
        } else {
            can_reply.then(|| {
                let button = parts::button(
                    SharedString::from(format!("reply-{}", thread.id)),
                    Some(Icon::Reply),
                    "Reply",
                    Tone::Quiet,
                );
                let open = cx.listener(move |this, _: &ClickEvent, window, cx| {
                    this.open_field(field.clone(), "", window, cx);
                });
                div().flex().child(parts::live(button, true, open)).into_any_element()
            })
        };
        (more.is_some() || reply.is_some()).then(|| {
            div().flex().flex_col().gap(px(8.)).children(more.map(|more| div().flex().child(more))).children(reply)
        })
    }

    /// The replies, each below who wrote it.
    pub(super) fn replies(
        &mut self,
        conversation: &Conversation,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let replies = conversation.replies.iter().map(|reply| {
            let text = self.comment_text(reply, width, window, cx);
            let tools = self.comment_tools(reply, None, cx);
            div()
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(div().flex().flex_wrap().items_center().gap(px(8.)).child(self.byline(reply)).child(tools))
                .children(text)
                .into_any_element()
        });
        replies.collect()
    }

    /// What a review decided, next to who wrote it.
    pub(super) fn judged_badge(&self, comment: &Comment) -> Option<Div> {
        let (word, color, _) = judged_look(Judged::of(comment.review_state.as_deref()))?;
        Some(parts::badge(word, color).font_weight(FontWeight::MEDIUM))
    }
}

#[cfg(test)]
mod tests {
    use r3code_core::pull_request::model::Reacted;

    use super::*;

    #[test]
    fn pictures_on_github_need_the_users_access() {
        assert!(is_github_media("https://github.com/user-attachments/assets/1234"));
        assert!(is_github_media("https://private-user-images.githubusercontent.com/1/2.png?jwt=x"));
        assert!(!is_github_media("https://github.com/o/r"));
        assert!(!is_github_media("https://img.shields.io/badge/a-b"));
        assert!(!is_github_media("http://raw.githubusercontent.com/o/r/a.png"));
    }

    #[test]
    fn reactions_show_before_the_host_answers() {
        let heart = |count, viewer_has_reacted| Reaction { content: Reacted::Heart, count, viewer_has_reacted };
        let changed = |mut reactions: Vec<Reaction>, is_added| {
            with_reaction(&mut reactions, Reacted::Heart, is_added);
            reactions
        };
        assert_eq!(changed(Vec::new(), true), [heart(1, true)]);
        assert_eq!(changed(vec![heart(2, false)], true), [heart(3, true)]);
        assert_eq!(changed(vec![heart(3, true)], true), [heart(3, true)], "the host knows of it already");
        assert_eq!(changed(vec![heart(1, true)], false), []);
    }
}
