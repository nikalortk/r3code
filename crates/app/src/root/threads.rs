//! What the user does with the threads in the list.

use std::sync::Arc;

use gpui::{AppContext, ClipboardItem, Context, Pixels, Point, SharedString, Window};
use r3code_core::{
    client::Command,
    edit::{Change, Edit},
    model::{Id, ThreadShell},
    side_chat::parent_of,
    sidebar::{Rest, Visits, fallback},
    time::Ts,
};

use super::{Overlay, Root, drafts::Problem};
use crate::{
    confirm::{Confirm, Confirmed},
    menu::{Choice, Item},
};

impl Root {
    pub(super) fn open_thread_menu(&mut self, id: Id, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(thread) = self.shell.thread(&id) else { return };
        let has_folder = self.shell.folder(&id).is_some();
        let rest = Rest::of(thread, &Visits::default(), Ts::now());
        let groups = choices(thread, rest, has_folder, self.open.as_ref() == Some(&id));
        let choose = move |this: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
            this.choose_for_thread(&id, choice, window, cx);
        };
        self.open_menu(at, groups, choose, window, cx);
    }

    fn choose_for_thread(&mut self, id: &Id, choice: &Choice, window: &mut Window, cx: &mut Context<Self>) {
        // It may be gone since the menu opened.
        let Some(thread) = self.shell.thread(id).cloned() else { return };
        let copied = match choice {
            Choice::Pin | Choice::Unpin => return self.pin(&thread, *choice == Choice::Pin, cx),
            Choice::Rename => {
                // Otherwise Ctrl+C would copy that instead of the title.
                self.deselect(cx);
                return self.sidebar.update(cx, |sidebar, cx| sidebar.rename(&thread, window, cx));
            }
            Choice::Delete => return self.ask_to_delete(&thread, window, cx),
            Choice::CopyThreadLink => self.environment.as_ref().map(|environment| environment.thread_link(id)),
            Choice::CopyThreadId => Some(id.to_string()),
            Choice::CopyBranch => thread.branch.as_ref().map(ToString::to_string),
            Choice::CopyPath => self.shell.folder(id).map(ToString::to_string),
            _ => None,
        };
        if let Some(copied) = copied {
            cx.write_to_clipboard(ClipboardItem::new_string(copied));
        }
    }

    fn pin(&mut self, thread: &ThreadShell, is_pinned: bool, cx: &mut Context<Self>) {
        let change = if is_pinned { Change::pin(&self.shell) } else { Change::Unpin };
        self.edit(thread.id.clone(), change, cx);
    }

    /// Pins the open thread, or unpins it.
    pub(super) fn toggle_pin(&mut self, cx: &mut Context<Self>) {
        if let Some(thread) = self.open.as_ref().and_then(|id| self.shell.thread(id)).cloned() {
            self.pin(&thread, thread.pinned_at.is_none(), cx);
        }
    }

    fn ask_to_delete(&mut self, thread: &ThreadShell, window: &mut Window, cx: &mut Context<Self>) {
        let id = thread.id.clone();
        let question = SharedString::from(format!("Delete thread \"{}\"?", thread.title));
        let note = "This permanently clears conversation history for this thread.".into();
        let confirm = cx.new(|cx| Confirm::new(question, note, window, cx));
        cx.subscribe_in(&confirm, window, Self::dismiss).detach();
        cx.subscribe_in(&confirm, window, move |this, _, _: &Confirmed, window, cx| {
            this.close_overlay(window, cx);
            this.edit(id.clone(), Change::Delete, cx);
        })
        .detach();
        self.show_overlay(Overlay::Confirm(confirm), cx);
    }

    /// Asks the server for a change. The list shows it once the server has made it.
    pub(super) fn edit(&mut self, thread: Id, change: Change, cx: &mut Context<Self>) {
        if self.offline.is_some() {
            // The notice says what is wrong, but may not show yet.
            self.show_notice(true, cx);
            return;
        }
        if change == Change::Delete {
            // By the time it is gone, nobody knows its project any more.
            let next = fallback(&self.shell, &thread, Ts::now());
            self.leaving.insert(thread.clone(), next);
        }
        self.client.send(Command::Edit(Edit::new(thread, change).into()));
    }

    /// The server took a change, or did not.
    pub(super) fn edited(
        &mut self,
        edit: &Edit,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let next = self.leaving.remove(&edit.thread).filter(|_| edit.change == Change::Delete);
        if let Err(reason) = result {
            let is_side_chat = self.shell.thread(&edit.thread).is_some_and(|thread| parent_of(thread).is_some());
            let title = match &edit.change {
                // Nobody asked for that, and the next one who closes it tries again.
                Change::DeleteUnused => return,
                Change::StartSideChat(id) => {
                    self.side_chat_failed(id);
                    "Could not start a side chat"
                }
                Change::Delete if is_side_chat => "Could not delete the side chat",
                Change::Pin { .. } => "Couldn't pin the thread",
                Change::Unpin => "Couldn't unpin the thread",
                Change::Rename(_) => "Couldn't rename the thread",
                Change::Delete => "Couldn't delete the thread",
            };
            // The notice shows at the prompt that it is about, if there is one.
            let about = Some(edit.thread.clone());
            let key = if self.is_side_chat(&about) { about } else { self.open.clone() };
            self.complain(&key, Problem::new(title, reason), cx);
        } else if edit.change == Change::Delete {
            self.leave(&edit.thread, next.flatten(), window, cx);
        }
    }

    /// Forgets a thread that was deleted, and shows another one if it was open.
    fn leave(&mut self, gone: &Id, next: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        self.forget_side_chats(gone);
        self.forget_panels(gone, cx);
        let gone = Some(gone.clone());
        if self.open == gone {
            let next = next.filter(|next| !self.is_gone(next));
            self.history.replace(&gone, &next);
            self.show(next, window, cx);
        }
        for file in self.drafts.remove(&gone).into_iter().flat_map(|draft| draft.files) {
            self.client.send(Command::Discard(file.id));
        }
        self.tell_sidebar(cx);
        if self.is_side_chat(&gone) {
            self.arrange(window, cx);
            self.focus_next(window, cx);
        }
    }
}

/// T3 Code's menu for a thread. Everything that R3 Code can't do yet is there, but can't be chosen.
/// The keys only work for the thread that is open.
fn choices(thread: &Arc<ThreadShell>, rest: Option<Rest>, has_folder: bool, is_open: bool) -> Vec<Vec<Item>> {
    let can = |choice| Item::new(choice, true);
    let later = |choice| Item::new(choice, false);
    let with_key = |item: Item| if is_open { item } else { item.without_key() };
    let pin = if thread.pinned_at.is_some() { Choice::Unpin } else { Choice::Pin };
    let snooze = match rest {
        Some(Rest::Snoozed(_)) => later(Choice::Wake),
        _ => later(Choice::Snooze).with_more(Vec::new()),
    };
    let settle = if thread.is_settled() { Choice::Unsettle } else { Choice::Settle };
    let branch = thread.branch.is_some().then(|| can(Choice::CopyBranch));
    let workspace = branch.into_iter().chain([Item::new(Choice::CopyPath, has_folder)]).collect();
    vec![
        vec![with_key(can(pin)), snooze, with_key(later(settle))],
        vec![can(Choice::Rename), later(Choice::RegenerateTitle), later(Choice::MoveToProject)],
        vec![
            later(Choice::ContinueElsewhere),
            can(Choice::CopyThreadLink),
            can(Choice::CopyOther).with_more(vec![vec![can(Choice::CopyThreadId)], workspace]),
        ],
        vec![later(Choice::Archive), can(Choice::Delete)],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(extra: &str) -> Arc<ThreadShell> {
        let at = "2026-01-01T00:00:00.000Z";
        let raw = format!(r#"{{"id":"t","title":"T","lineage":{{}},"createdAt":"{at}","updatedAt":"{at}"{extra}}}"#);
        Arc::new(serde_json::from_str(&raw).unwrap())
    }

    #[test]
    fn only_what_works_can_be_chosen() {
        let groups = choices(&thread(r#","branch":"main""#), None, true, true);
        let usable: Vec<_> = groups.iter().flatten().filter(|item| item.is_enabled()).map(Item::choice).collect();
        assert_eq!(
            usable,
            [&Choice::Pin, &Choice::Rename, &Choice::CopyThreadLink, &Choice::CopyOther, &Choice::Delete]
        );
        assert_eq!(groups.iter().map(Vec::len).collect::<Vec<_>>(), [3, 3, 3, 2]);
    }

    #[test]
    fn it_offers_the_way_back() {
        let has = |extra: &str, rest, choice| {
            choices(&thread(extra), rest, true, false).iter().flatten().any(|item| *item.choice() == choice)
        };
        assert!(has(r#","pinnedAt":"2026-01-01T00:00:00.000Z""#, None, Choice::Unpin));
        assert!(has(r#","settledOverride":"settled""#, None, Choice::Unsettle));
        assert!(has("", Some(Rest::Snoozed(Ts::now())), Choice::Wake));
    }
}
