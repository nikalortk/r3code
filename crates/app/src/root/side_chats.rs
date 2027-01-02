//! Conversations next to a thread, in tabs of the panel. Each is a thread of its own.

use std::sync::Arc;

use gpui::{
    AnyElement, AppContext, Context, DragMoveEvent, Entity, ExternalPaths, FontWeight, InteractiveElement, IntoElement,
    MouseButton, MouseDownEvent, ParentElement, SharedString, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Client, Command},
    edit::{Change, Edit},
    model::{Id, ThreadShell, new_id},
    side_chat::{self, TITLE, obstacle, of_thread, parent_of},
    terminal::panels::{Page, Side},
    theme::css::Part,
};

use super::{Column, Overlay, Root, drafts::Problem, drop_note, kept};
use crate::{
    assets::Icon,
    composer::{OnPress, Press},
    confirm::{Confirm, Confirmed},
    header,
    images::Images,
    panes::{Act, OnAct, on_click},
    theme::theme,
    thread::{COMPOSER_MARGIN, ThreadView},
    ui,
};

/// The bar above a side chat.
const BAR: f32 = 36.;

pub(super) struct SideChat {
    /// The one that shows in the panel.
    pub open: Option<Id>,
    pub thread: Entity<ThreadView>,
    /// Where its column is in the panel.
    pub column: Column,
    /// Whether files are being dragged over it.
    pub awaits_drop: bool,
    starting: Option<Starting>,
}

/// A side chat that the server was asked for.
struct Starting {
    id: Id,
    parent: Id,
    /// The command that asked for it, and what to ask in there.
    asked: Option<(Arc<str>, Arc<str>)>,
}

impl SideChat {
    pub fn new(client: Client, images: Entity<Images>, cx: &mut Context<Root>) -> Self {
        let thread = cx.new(|cx| ThreadView::new(client, images, header::HEIGHT + BAR, cx));
        Self { open: None, thread, column: Column::default(), awaits_drop: false, starting: None }
    }
}

impl Root {
    pub(super) fn is_side_chat(&self, key: &Option<Id>) -> bool {
        key.is_some() && *key == self.side_chat.open
    }

    /// Where a thread shows: on the page or in the panel.
    pub(super) fn view_of(&self, key: &Option<Id>) -> &Entity<ThreadView> {
        if self.is_side_chat(key) { &self.side_chat.thread } else { &self.thread }
    }

    pub(super) fn column_of(&self, key: &Option<Id>) -> Column {
        if self.is_side_chat(key) { self.side_chat.column } else { self.column }
    }

    /// The thread whose prompt the user is writing.
    pub(super) fn typing_key(&self) -> Option<Id> {
        let is_typing = self.side_chat.open.is_some() && self.typing_in_side_chat() == self.side_chat.open.as_ref();
        if is_typing { self.side_chat.open.clone() } else { self.open.clone() }
    }

    /// Lets the user write to this thread, if it still shows.
    pub(super) fn focus_prompt(&self, key: &Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        match self.drafts.get(key) {
            Some(draft) if self.is_side_chat(key) => {
                draft.editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            }
            _ if *key == self.open => self.focus_editor(window, cx),
            _ => {}
        }
    }

    /// Why the open thread can't have a side chat.
    pub(super) fn side_chat_obstacle(&self) -> Option<&'static str> {
        self.obstacle_of(&self.open)
    }

    fn obstacle_of(&self, key: &Option<Id>) -> Option<&'static str> {
        let thread = key.as_ref().and_then(|id| self.shell.thread(id));
        obstacle(thread.map(|thread| &**thread), self.environment.as_deref())
    }

    /// Asks the server for a side chat of a thread. `question` goes there at once.
    pub(super) fn start_side_chat(&mut self, key: &Option<Id>, question: Option<&str>, cx: &mut Context<Self>) {
        if let Some(reason) = self.obstacle_of(key) {
            self.complain(key, Problem::new("Side chat not started", reason), cx);
            return;
        }
        if self.offline.is_some() {
            // The notice says what is wrong, but may not show yet.
            self.show_notice(true, cx);
            return;
        }
        // One press is enough, however long the server takes.
        let (Some(parent), None) = (key.clone(), &self.side_chat.starting) else { return };
        let id = new_id();
        let asked = question.map(|question| {
            let typed = self.drafts.get(key).map(|draft| draft.editor.read(cx).draft().text().into());
            (typed.unwrap_or_default(), question.into())
        });
        self.side_chat.starting = Some(Starting { id: id.clone(), parent: parent.clone(), asked });
        self.client.send(Command::Edit(Edit::new(parent, Change::StartSideChat(id)).into()));
    }

    pub(super) fn side_chat_failed(&mut self, id: &Id) {
        self.side_chat.starting.take_if(|starting| starting.id == *id);
    }

    /// Shows a side chat that was asked for once the server lists it.
    pub(super) fn follow_side_chats(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_here = |starting: &mut Starting| self.shell.thread(&starting.id).is_some();
        if let Some(starting) = self.side_chat.starting.take_if(is_here) {
            self.finish_side_chat(starting, window, cx);
        }
        self.tell_side_chat(cx);
    }

    fn finish_side_chat(&mut self, starting: Starting, window: &mut Window, cx: &mut Context<Self>) {
        let Starting { id, parent, asked } = starting;
        let (parent, key) = (Some(parent), Some(id.clone()));
        self.ensure_draft(&key, window, cx);
        let chosen = self.drafts.get(&parent).and_then(|draft| draft.model.clone());
        if let Some(draft) = self.drafts.get_mut(&key) {
            draft.model = chosen;
        }
        if let Some((typed, question)) = asked {
            // The command has done what it was for, unless the user wrote something else since.
            if let Some(draft) = self.drafts.get(&parent) {
                draft.editor.clone().update(cx, |editor, cx| {
                    if *editor.draft().text() == *typed {
                        editor.set_text("", window, cx);
                    }
                });
            }
            if let Some(draft) = self.drafts.get(&key).filter(|_| !question.is_empty()) {
                draft.editor.clone().update(cx, |editor, cx| editor.set_text(&question, window, cx));
                self.submit(&key, window, cx);
            }
        }
        if self.open == parent {
            self.open_side_chat(&id, window, cx);
        } else if let Some(parent) = &parent {
            // The user went on to another thread. It is there when they come back.
            self.panels_of(parent).show_side_chat(&id);
        }
    }

    /// Opens a side chat's tab, and lets the user write there.
    pub(super) fn open_side_chat(&mut self, id: &Id, window: &mut Window, cx: &mut Context<Self>) {
        self.panels_mut().show_side_chat(id);
        self.show_page(&Page::SideChat(id.clone()), window, cx);
    }

    /// Follows the panel to another side chat, or to none.
    pub(super) fn arrange_side_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let shown = self.shown_side_chat(window);
        if self.side_chat.open != shown {
            self.client.send(Command::OpenSideChat(shown.clone()));
            self.side_chat.thread.update(cx, |thread, cx| thread.show(shown.clone(), cx));
            self.side_chat.open = shown;
            self.side_chat.awaits_drop = false;
        }
        if self.side_chat.open.is_some() {
            self.ensure_draft(&self.side_chat.open.clone(), window, cx);
            self.tell_side_chat(cx);
        }
    }

    /// Tells the side chat that shows what the list of threads knows about it.
    pub(super) fn tell_side_chat(&self, cx: &mut Context<Self>) {
        let Some(id) = &self.side_chat.open else { return };
        let parent = self.shell.thread(id).and_then(|thread| self.shell.thread(parent_of(thread)?));
        let origin = parent.map(|parent| ui::shared(&parent.title));
        let folder = self.shell.folder(id).cloned();
        self.side_chat.thread.update(cx, |thread, cx| {
            thread.set_folder(folder, cx);
            thread.set_origin(origin, cx);
        });
    }

    /// Takes tabs away. The server drops those side chats in which nothing was ever said.
    pub(super) fn close_side_chats(&mut self, ids: &[Id], window: &mut Window, cx: &mut Context<Self>) {
        let had_keys = ids.iter().any(|id| self.typing_in_side_chat() == Some(id));
        for id in ids {
            self.panels_mut().layout_mut(Side::Panel).close(&Page::SideChat(id.clone()));
            let is_sending = self.drafts.get(&Some(id.clone())).is_some_and(|draft| draft.sending.is_some());
            let is_unused = self.shell.thread(id).is_some_and(|thread| thread.latest_user_message_at.is_none());
            if is_unused && !is_sending {
                self.client.send(Command::Edit(Edit::new(id.clone(), Change::DeleteUnused).into()));
                self.forget_draft(id);
            }
        }
        self.arrange(window, cx);
        if had_keys {
            self.focus_next(window, cx);
        }
    }

    /// Drops what belongs to side chats that are gone, and to those of a thread that is gone.
    pub(super) fn forget_side_chats(&mut self, gone: &Id) {
        let of_gone =
            self.around_of(gone).into_iter().flat_map(|panels| panels.layout(Side::Panel).side_chats().cloned());
        let listed = of_thread(&self.shell, gone).map(|chat| chat.id.clone());
        for chat in of_gone.chain(listed).collect::<Vec<_>>() {
            self.forget_draft(&chat);
        }
        self.close_tab_everywhere(&Page::SideChat(gone.clone()));
    }

    fn forget_draft(&mut self, id: &Id) {
        for file in self.drafts.remove(&Some(id.clone())).into_iter().flat_map(|draft| draft.files) {
            self.client.send(Command::Discard(file.id));
        }
    }

    fn ask_to_delete_side_chat(&mut self, chat: &ThreadShell, window: &mut Window, cx: &mut Context<Self>) {
        let id = chat.id.clone();
        let question = SharedString::from(format!("Delete side chat \"{}\"?", chat.title));
        let note = "This permanently clears its conversation history.".into();
        let confirm = cx.new(|cx| Confirm::new(question, note, window, cx));
        cx.subscribe_in(&confirm, window, Self::dismiss).detach();
        cx.subscribe_in(&confirm, window, move |this, _, _: &Confirmed, window, cx| {
            this.close_overlay(window, cx);
            this.edit(id.clone(), Change::Delete, cx);
        })
        .detach();
        self.show_overlay(Overlay::Confirm(confirm), cx);
    }

    /// What a side chat's tab is called.
    pub(super) fn side_chat_name(&self, id: &Id) -> SharedString {
        self.shell.thread(id).map_or_else(|| TITLE.into(), |thread| ui::shared(&thread.title))
    }

    pub(super) fn side_chat_mark(&self, id: &Id) -> Option<side_chat::Mark> {
        side_chat::Mark::of(self.shell.thread(id)?)
    }

    /// The side chat that the panel shows, with its own prompt.
    pub(super) fn side_chat_pane(&self, on_act: &OnAct, window: &Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.side_chat.open.clone()?;
        let pane = div().id("side-chat").flex().flex_col().size_full().child(self.side_chat_bar(&id, on_act, cx));
        if self.is_gone(&id) {
            let note = div().p(px(12.)).text_size(px(12.)).line_height(px(16.)).text_color(theme().muted);
            return Some(pane.child(note.child("This side chat was deleted.")).into_any_element());
        }
        let key = Some(id);
        self.drafts.get(&key)?;
        let on_press: OnPress = {
            let (root, key) = (cx.weak_entity(), key.clone());
            std::rc::Rc::new(move |press: &Press, window, cx| {
                _ = root.update(cx, |this, cx| this.press(&key, press, window, cx));
            })
        };
        let SideChat { thread, column, awaits_drop, .. } = &self.side_chat;
        let action = thread.read(cx).action();
        let composer = self.composer(&key, action, &on_press, window, cx);
        let chat = div()
            .id("side-chat-page")
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .on_drag_move(cx.listener(|this, drag: &DragMoveEvent<ExternalPaths>, _, cx| {
                let is_over = this.overlay.is_none() && drag.bounds.contains(&drag.event.position);
                if this.side_chat.awaits_drop != is_over {
                    this.side_chat.awaits_drop = is_over;
                    cx.notify();
                }
            }))
            .on_drop(cx.listener(move |this, dropped: &ExternalPaths, _, cx| {
                this.side_chat.awaits_drop = false;
                this.attach_paths(key.clone(), dropped.paths().to_vec(), cx);
            }))
            .child(kept(thread))
            .child(composer.block_mouse_except_scroll().absolute().left(px(column.left)).bottom(px(COMPOSER_MARGIN)))
            .when(*awaits_drop, |page| page.child(drop_note()));
        // The panel would take the keys from a click that lands beside the prompt.
        let keep_keys = cx.listener(|this, _: &MouseDownEvent, window, cx| {
            if !window.default_prevented() {
                this.focus_prompt(&this.side_chat.open.clone(), window, cx);
                window.prevent_default();
            }
        });
        Some(pane.on_mouse_down(MouseButton::Left, keep_keys).child(chat).into_any_element())
    }

    fn side_chat_bar(&self, id: &Id, on_act: &OnAct, cx: &Context<Self>) -> impl IntoElement + use<> {
        let chat = self.shell.thread(id).cloned();
        // An unused one goes with its tab, and nobody could read it then.
        let referred = chat.clone().filter(|chat| chat.latest_user_message_at.is_some());
        let add = div()
            .id("add-to-chat")
            .flex()
            .flex_none()
            .items_center()
            .h(px(24.))
            .px(px(8.))
            .rounded(px(theme().corner(Part::Button, 6.)))
            .font_weight(FontWeight::MEDIUM)
            .child("Add to chat")
            .map(|button| match referred {
                Some(chat) => button
                    .cursor_pointer()
                    .hover(|style| style.bg(theme().accent))
                    .on_click(cx.listener(move |this, _, _, cx| this.refer_to(&this.open.clone(), &chat, cx))),
                None => button.opacity(0.64),
            });
        let button = |id, symbol| ui::icon_button(id, symbol, 24., 14., theme().foreground);
        let delete = button("delete-side-chat", Icon::Trash).map(|button| match chat {
            Some(chat) => button
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, window, cx| this.ask_to_delete_side_chat(&chat, window, cx))),
            None => button.opacity(0.64),
        });
        let close = button("close-side-chat", Icon::X).cursor_pointer();
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(BAR))
            .pl(px(12.))
            .pr(px(4.))
            .gap(px(4.))
            .border_b_1()
            .border_color(theme().border)
            .text_size(px(12.))
            .line_height(px(16.))
            .child(ui::cut_off(self.side_chat_name(id)).flex_1().font_weight(FontWeight::MEDIUM))
            .child(add)
            .child(delete)
            .child(close.on_click(on_click(on_act, Act::Close(Page::SideChat(id.clone())))))
    }
}
