//! What people said: texts, reactions, and what can be done with a comment.

use std::{rc::Rc, sync::Arc};

use gpui::{
    AnyElement, ClickEvent, Context, Div, Hsla, InteractiveElement, IntoElement, ParentElement, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Window, div, linear_color_stop, linear_gradient, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Asset, ImageRequest},
    forge::Forge,
    markdown::{Document, images},
    pull_request::{
        Part,
        change::Kind,
        conversation::{Conversation, Judged, visible_body},
        handoff::Finding,
        model::{Comment, CommentKind, Reaction},
    },
    raster::Fit,
};

use super::{
    Popup, PullRequestView, Tab, Wish,
    fields::Field,
    header::repository_url,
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
    viewer::{Gallery, Shown},
};

/// Comments that are longer only show this much at first.
const FOLDED: f32 = 240.;
const FADE: f32 = 40.;
/// Of the icons in the buttons that belong to a comment.
const SMALL: f32 = 12.;
/// The pencil next to a text, and the space before it.
const PENCIL: f32 = 24. + 4.;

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

/// The name of what a review decided, its color and its icon.
pub(super) fn judged_look(judged: Judged) -> Option<(&'static str, Hsla, Icon)> {
    match judged {
        Judged::Approved => Some(("Approved", theme().success, Icon::CircleCheck)),
        Judged::ChangesRequested => Some(("Changes requested", theme().error, Icon::CircleX)),
        Judged::Dismissed => Some(("Review dismissed", theme().muted, Icon::CircleDashed)),
        Judged::Commented | Judged::Nothing => None,
    }
}

/// Whether it may point at something that has to change.
fn is_fixable(comment: &Comment) -> bool {
    matches!(comment.kind, CommentKind::Line | CommentKind::Review)
        && Judged::of(comment.review_state.as_deref()) != Judged::Approved
        && visible_body(&comment.body).is_some()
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
                let document = Rc::new(Document::from_forge(&visible_body(body)?.into(), &self.forge()));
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
        let mut images = |source: &str, _: (f32, f32)| match self.picture(source) {
            Some(asset) => self.images.update(cx, |images, _| images.get(ImageRequest { asset, space })),
            None => Loaded::Missing,
        };
        let setting = Setting::new(width, Type::body());
        let mut layouter = Layouter { window, fonts: &fonts, images: &mut images, setting, leaf: 0 };
        let canvas = Rc::new(layouter.lay_out(&document.blocks));
        self.awaits_images |= canvas.is_waiting;
        self.layouts.insert(&document.blocks, width, arrived, canvas.clone());
        Some(canvas)
    }

    /// What the host makes of the texts.
    fn forge(&self) -> Forge {
        let detail = self.detail.as_deref();
        Forge::new(detail.map_or("", |detail| &detail.provider), detail.and_then(repository_url))
    }

    /// Where to get a picture that a text shows. Files of the repository have no address here.
    fn picture(&self, source: &str) -> Option<Asset> {
        source.contains("://").then(|| Asset::in_text(source, self.folder.as_ref(), Some(&self.reference.repository)))
    }

    /// The text on the page. A click on one of its pictures opens it.
    pub(super) fn readable(&self, body: &Arc<str>, canvas: Rc<Canvas>, cx: &Context<Self>) -> CanvasElement {
        let (view, body) = (cx.weak_entity(), body.clone());
        CanvasElement::new(canvas).on_picture(move |source, window, cx| {
            _ = view.update(cx, |this, cx| this.open_picture(&body, source, window, cx));
        })
    }

    /// Opens a picture together with the others of the same text.
    fn open_picture(&self, body: &Arc<str>, source: &str, window: &Window, cx: &mut Context<Self>) {
        let Some(document) = self.documents.get(body) else { return };
        let space = space((MAX_IMAGE, MAX_IMAGE), Fit::Contain, window);
        let (mut shown, mut index) = (Vec::new(), 0);
        for image in images(&document.blocks) {
            let Some(asset) = self.picture(&image.source) else { continue };
            let request = ImageRequest { asset: asset.clone(), space };
            let Loaded::Ready(preview) = self.images.update(cx, |images, _| images.get(request)) else { continue };
            if *image.source == *source {
                index = shown.len();
            }
            let name = if image.alt.trim().is_empty() { "image".into() } else { SharedString::new(image.alt.trim()) };
            let size = image.size.get().map(|size| (size.width, size.height));
            shown.push(Shown { asset, name, size, preview: Some(preview), file: None });
        }
        if !shown.is_empty() {
            cx.emit(Wish::Gallery(Gallery { shown, index, save: None }));
        }
    }

    /// The field that another text for a comment is written in.
    fn comment_field(
        &mut self,
        comment: &Comment,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let field = Field::Comment(comment.id.clone());
        self.field_with_buttons(&field, "Edit comment", "Save", width, window, cx)
    }

    /// The text of a comment, or the field to change it.
    pub(super) fn whole_text(
        &mut self,
        comment: &Comment,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        self.comment_field(comment, width, window, cx).or_else(|| {
            let canvas = self.text(&comment.body, width, window, cx)?;
            Some(self.readable(&comment.body, canvas, cx).into_any_element())
        })
    }

    /// The pencil that changes a comment, if the user may.
    pub(super) fn comment_pencil(&self, comment: &Comment, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let field = Field::Comment(comment.id.clone());
        let can_edit = self.detail.as_ref().is_some_and(|detail| detail.can_edit_comment(comment));
        (can_edit && !self.has_field(&field))
            .then(|| self.pencil(format!("edit-{}", comment.id), "Edit comment", field, comment.body.clone(), cx))
    }

    /// The text with the pencil next to it. With `folds`, long ones only show their beginning.
    pub(super) fn comment_text(
        &mut self,
        comment: &Comment,
        folds: bool,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if let Some(field) = self.comment_field(comment, width, window, cx) {
            return Some(field);
        }
        let pencil = self.comment_pencil(comment, cx);
        let canvas = self.text(&comment.body, if pencil.is_some() { width - PENCIL } else { width }, window, cx)?;
        let is_long = folds && canvas.height > FOLDED;
        let is_open = self.unfolded.contains(&comment.id);
        let text = div().relative().child(self.readable(&comment.body, canvas, cx)).when(is_long && !is_open, |text| {
            let back = theme().background;
            let (below, above) = (linear_color_stop(back, 0.), linear_color_stop(fade(back, 0.), 1.));
            let end = div().absolute().bottom_0().left_0().right_0().h(px(FADE)).bg(linear_gradient(0., below, above));
            text.h(px(FOLDED)).overflow_hidden().child(end)
        });
        let more = is_long.then(|| {
            let id = comment.id.clone();
            let word = if is_open { "Show less" } else { "Show full comment" };
            let button = parts::button(SharedString::from(format!("unfold-{id}")), None, word, Tone::Quiet);
            let unfold = cx.listener(move |this, _: &ClickEvent, _, cx| {
                if !this.unfolded.remove(&id) {
                    this.unfolded.insert(id.clone());
                }
                this.remeasure();
                cx.notify();
            });
            div().flex().mt(px(8.)).child(parts::live(button, true, unfold))
        });
        let text = div().flex_1().min_w_0().child(text).children(more);
        Some(match pencil {
            Some(pencil) => with_pencil(format!("text-{}", comment.id), text, pencil).into_any_element(),
            None => text.into_any_element(),
        })
    }

    /// Opens a field with what is there. It only shows while the pointer is near.
    pub(super) fn pencil(
        &self,
        id: impl Into<SharedString>,
        tip: &'static str,
        field: Field,
        text: Arc<str>,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let pencil = ui::icon_button(id.into(), Icon::Pencil, 24., SMALL, theme().muted)
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.open_field(field.clone(), &text, window, cx)));
        ui::tipped(pencil, tip)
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
                .map(|pill| match viewer_has_reacted {
                    true => pill
                        .border_color(fade(theme().primary, 0.6))
                        .bg(fade(theme().primary, 0.1))
                        .text_color(theme().foreground),
                    false => pill.bg(theme().well),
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

    /// A small button that belongs to a comment or a conversation.
    fn tool(
        &self,
        id: String,
        symbol: Option<Icon>,
        word: &'static str,
        is_enabled: bool,
        act: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let button = parts::small_button(SharedString::from(id), symbol, word, Tone::Ghost, SMALL);
        parts::live(button, is_enabled, cx.listener(move |this, _: &ClickEvent, window, cx| act(this, window, cx)))
    }

    /// Asks the agent to do what a comment says.
    pub(super) fn fix_button(
        &self,
        comment: &Comment,
        conversation: Option<&Arc<Conversation>>,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        if !is_fixable(comment) {
            return None;
        }
        let (remark, conversation) = (comment.clone(), conversation.cloned());
        let fix = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| match &conversation {
            Some(conversation) => this.fix(&Finding::Thread(conversation), cx),
            None => this.fix(&Finding::Comment(&remark), cx),
        };
        Some(self.tool(format!("fix-{}", comment.id), Some(Icon::Hammer), "Fix", true, fix, cx))
    }

    /// Puts what was said into the prompt, for the user to write about.
    pub(super) fn chat_button(
        &self,
        comment: &Comment,
        conversation: Option<&Arc<Conversation>>,
        is_small: bool,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let mut said = conversation.map_or(std::slice::from_ref(comment), |talk| &talk.replies).iter().chain([comment]);
        if !said.any(|comment| visible_body(&comment.body).is_some()) {
            return None;
        }
        let (remark, conversation) = (comment.clone(), conversation.cloned());
        let add = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| match &conversation {
            Some(conversation) => this.mention(&Finding::Thread(conversation), cx),
            None => this.mention(&Finding::Comment(&remark), cx),
        };
        let id = format!("chat-{}", comment.id);
        if is_small {
            let button = ui::icon_button(SharedString::from(id), Icon::MessageSquarePlus, 24., SMALL, theme().muted)
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| add(this, window, cx)));
            return Some(ui::tipped(button, "Add to chat"));
        }
        Some(self.tool(id, Some(Icon::MessageSquarePlus), "Add to chat", true, add, cx))
    }

    pub(super) fn resolve_button(&self, conversation: &Conversation, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let thread = &conversation.thread;
        let can_resolve = self.detail.as_ref().is_some_and(|detail| detail.can_resolve());
        if !(can_resolve && thread.can_resolve.unwrap_or(true)) {
            return None;
        }
        let is_sending = self.is_changing(|kind| matches!(kind, Kind::Resolve { thread: of, .. } if *of == thread.id));
        let word = if thread.is_resolved { "Unresolve" } else { "Resolve" };
        let (id, is_resolved) = (thread.id.clone(), !thread.is_resolved);
        let resolve = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            this.change(Kind::Resolve { thread: id.clone(), is_resolved }, cx);
        };
        Some(self.tool(format!("resolve-{}", thread.id), None, word, !is_sending, resolve, cx))
    }

    /// When it was written. A click opens it on the host.
    pub(super) fn time(&self, comment: &Comment, size: f32, cx: &mut Context<Self>) -> Stateful<Div> {
        let host = self.detail.as_ref().map_or("the host", |detail| detail.host_name());
        let (full, ago) = (self.clock.full(comment.created_at), parts::ago(comment.created_at));
        let edited = comment.edited_at.map(|at| format!(" · Edited {}", self.clock.full(at))).unwrap_or_default();
        let time = div()
            .id(SharedString::from(format!("time-{}", comment.id)))
            .flex_none()
            .text_size(px(size))
            .text_color(theme().muted)
            .child(ago);
        let Some(url) = comment.url.clone() else { return ui::tipped(time, format!("{full}{edited}")) };
        let link = time
            .cursor_pointer()
            .hover(|style| style.text_color(theme().foreground).underline())
            .on_click(cx.listener(move |_, _, _, cx| cx.open_url(&url)));
        ui::tipped(link, format!("{full}{edited} · Open comment on {host}"))
    }

    /// What a review decided, next to who wrote it.
    pub(super) fn judged_badge(&self, comment: &Comment) -> Option<Div> {
        let judged = Judged::of(comment.review_state.as_deref());
        if judged == Judged::Approved && comment.approval_confirmed == Some(false) {
            return Some(parts::badge(None, "Previously approved", None));
        }
        if judged == Judged::Commented {
            return Some(parts::muted("Commented").flex_none());
        }
        let (word, color, symbol) = judged_look(judged)?;
        Some(parts::badge(Some(symbol), word, (judged != Judged::Dismissed).then_some(color)))
    }

    /// "src/main.rs:12", which leads to the changes there, and whether that line is still there.
    pub(super) fn place_of(&self, conversation: &Conversation, cx: &mut Context<Self>) -> Option<Div> {
        let thread = &conversation.thread;
        let path = thread.path.as_ref()?;
        let place = match thread.line {
            Some(line) => format!("{path}:{line}"),
            None => path.to_string(),
        };
        let id = thread.id.clone();
        let link = div()
            .id(SharedString::from(format!("place-{id}")))
            .min_w_0()
            .truncate()
            .font_family(Fonts::get(cx).code.clone())
            .cursor_pointer()
            .hover(|style| style.text_color(theme().foreground).underline())
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.show_talk(id.clone(), cx);
            }))
            .child(SharedString::from(place.clone()));
        let row = div().flex().min_w_0().items_center().gap(px(8.)).text_color(theme().muted);
        Some(
            row.child(ui::tipped(link, place))
                .when(thread.is_outdated, |row| row.child(div().flex_none().child("Outdated"))),
        )
    }

    /// Goes to a conversation in the changes.
    fn show_talk(&mut self, thread: Arc<str>, cx: &mut Context<Self>) {
        if self.code.commit().is_some() {
            self.code.choose(None);
            self.load_diff(cx);
        }
        self.code.seek(thread, &self.items);
        self.show_tab(Tab::Code, cx);
        self.rebuild_code(cx);
    }

    /// Says that there are replies which did not come along, and where to read them.
    pub(super) fn more_replies(&self, conversation: &Conversation) -> Option<Div> {
        let thread = &conversation.thread;
        if thread.next_comments_cursor.is_none() && conversation.missing == 0 {
            return None;
        }
        let text = match conversation.missing {
            0 => "More replies".into(),
            1 => SharedString::from("1 more reply"),
            count => format!("{count} more replies").into(),
        };
        let open = conversation.root.url.clone().map(|url| {
            div()
                .id(SharedString::from(format!("replies-{}", thread.id)))
                .cursor_pointer()
                .hover(|style| style.text_color(theme().foreground).underline())
                .on_click(move |_, _, cx| cx.open_url(&url))
                .child("View on host")
        });
        Some(div().flex().gap(px(8.)).py(px(4.)).text_color(theme().muted).child(text).children(open))
    }

    /// Loads the replies that did not come along.
    pub(super) fn load_more_replies(&self, conversation: &Conversation, cx: &mut Context<Self>) -> Option<Div> {
        let (id, cursor) = (conversation.thread.id.clone(), conversation.thread.next_comments_cursor.clone()?);
        let is_loading = self.code.awaited_replies.contains(&id);
        let word = if is_loading { "Loading..." } else { "Load more comments" };
        let load = move |this: &mut Self, _: &mut Window, cx: &mut Context<Self>| {
            this.code.awaited_replies.insert(id.clone());
            this.load(Part::Replies { thread: id.clone(), cursor: cursor.clone() });
            this.remeasure();
            cx.notify();
        };
        let button = self.tool(format!("more-{}", conversation.thread.id), None, word, !is_loading, load, cx);
        Some(div().flex().child(button))
    }

    /// What the user has to say in a conversation, or the button for that.
    pub(super) fn reply(
        &mut self,
        conversation: &Conversation,
        width: f32,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let field = Field::Reply(conversation.thread.id.clone());
        if self.has_field(&field) {
            return self.field_with_buttons(&field, "Reply", "Reply", width, window, cx);
        }
        if !self.detail.as_ref().is_some_and(|detail| detail.can_reply()) {
            return None;
        }
        let open = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            this.open_field(field.clone(), "", window, cx);
        };
        let button = self.tool(format!("reply-{}", conversation.thread.id), None, "Reply", true, open, cx);
        Some(div().flex().child(button).into_any_element())
    }
}

/// A text with the pencil that changes it, which only shows while the pointer is near.
pub(super) fn with_pencil(group: impl Into<SharedString>, text: Div, pencil: Stateful<Div>) -> Div {
    let group = group.into();
    let pencil = pencil.invisible().group_hover(group.clone(), |style| style.visible());
    div().group(group).flex().items_start().gap(px(4.)).child(text).child(pencil)
}

#[cfg(test)]
mod tests {
    use r3code_core::pull_request::model::Reacted;

    use super::*;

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
