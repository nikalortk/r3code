//! Conversations next to a thread, which know what was said there but leave it as it is.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::{
    model::{Environment, Id, ThreadShell},
    shell::Shell,
    sidebar::{Status, Visits},
    time::Ts,
};

/// What one is called until a model has thought of a better title.
pub const TITLE: &str = "Side chat";
/// The server takes no longer names for what a prompt refers to, counted like JavaScript does.
const LONGEST_LABEL: usize = 200;
/// The server takes no longer names for a reference itself.
const LONGEST_REFERENCE: usize = 128;
const COMMANDS: [&str; 2] = ["/side", "/btw"];

/// What a prompt that begins with `/side` or `/btw` asks in a side chat. It may be nothing.
pub fn question(prompt: &str) -> Option<&str> {
    let prompt = prompt.trim();
    let after = |text: &str, command: &str| {
        let is_it = text.get(..command.len()).is_some_and(|start| start.eq_ignore_ascii_case(command));
        let rest = text.get(command.len()..).filter(|_| is_it)?;
        (rest.is_empty() || rest.starts_with(char::is_whitespace)).then_some(text.len() - rest.len())
    };
    let length = COMMANDS.iter().find_map(|command| after(prompt, command))?;
    let mut rest = &prompt[length..];
    // "/btw /btw" is what a second press of the same key leaves behind.
    if prompt[..length].eq_ignore_ascii_case(COMMANDS[1]) {
        while let Some(length) = after(rest.trim_start_matches([' ', '\t']), COMMANDS[1]) {
            rest = &rest.trim_start_matches([' ', '\t'])[length..];
        }
    }
    Some(rest.trim_start())
}

/// Why a thread can't have a side chat. `None` if it can. A new thread is not listed yet.
pub fn obstacle(thread: Option<&ThreadShell>, environment: Option<&Environment>) -> Option<&'static str> {
    let Some(thread) = thread else { return Some("Side chats start after the first message.") };
    if thread.lineage.side_chat == Some(true) {
        Some("Side chats cannot start side chats.")
    } else if thread.lineage.relationship_to_parent.as_deref() == Some("subagent") {
        Some("Subagent threads cannot start side chats.")
    } else if environment.is_none_or(|environment| !environment.capabilities.side_chats) {
        Some("Update T3 Code to use side chats.")
    } else {
        None
    }
}

/// The side chats of a thread, as the server lists them.
pub fn of_thread<'a>(shell: &'a Shell, parent: &'a str) -> impl Iterator<Item = &'a Arc<ThreadShell>> {
    shell.threads.iter().filter(move |thread| parent_of(thread).is_some_and(|known| &**known == parent))
}

/// The thread that a side chat belongs to. `None` for other threads, and for those that are gone.
pub fn parent_of(thread: &ThreadShell) -> Option<&Id> {
    let is_there = thread.archived_at.is_none() && thread.deleted_at.is_none();
    thread.lineage.parent_thread_id.as_ref().filter(|_| is_there && thread.lineage.side_chat == Some(true))
}

/// What the mark on a side chat's tab says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mark {
    Working,
    /// The agent waits for the user.
    Asks,
}

impl Mark {
    pub fn of(thread: &ThreadShell) -> Option<Self> {
        match Status::of(thread, &Visits::default(), Ts::now())? {
            Status::Approval | Status::Input | Status::Action | Status::GuestRequest => Some(Self::Asks),
            Status::SettingUp | Status::Working(_) | Status::Waiting(_) => Some(Self::Working),
            Status::Failed | Status::Limited | Status::Woke | Status::Done => None,
        }
    }
}

/// Another thread that a prompt refers to, for the agent to read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Reference {
    pub environment: Id,
    pub thread: Id,
    pub label: Arc<str>,
}

impl Reference {
    pub fn new(thread: &ThreadShell) -> Self {
        Self { environment: thread.environment.clone(), thread: thread.id.clone(), label: label(&thread.title) }
    }

    fn id(&self) -> String {
        let id = format!("thread_{}", self.thread);
        let is_plain = |letter: char| letter.is_ascii_alphanumeric() || matches!(letter, '-' | '_');
        if id.len() <= LONGEST_REFERENCE && id.chars().all(is_plain) {
            return id;
        }
        // Nothing else can be in the address. The number tells apart what is left.
        let plain: String = id.replace(|letter| !is_plain(letter), "-");
        let number = id
            .bytes()
            .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3));
        format!("{}-{number:016x}", &plain[..plain.len().min(48)])
    }

    /// Stands in the prompt's text.
    pub fn markdown(&self) -> String {
        format!("[{}](t3-context://v1/thread/{})", self.label, self.id())
    }

    /// What the server gets to know about it.
    pub(crate) fn record(&self) -> Value {
        json!({ "version": 1, "kind": "thread", "contextId": self.id(), "label": self.label,
            "environmentId": self.environment, "threadId": self.thread, "title": self.label })
    }
}

/// A title without anything that would end the link that it is the text of.
fn label(title: &str) -> Arc<str> {
    let title = title.replace(['[', ']', '\\'], " ");
    let words = title.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut length = 0;
    let fits = |letter: &char| {
        length += letter.len_utf16();
        length <= LONGEST_LABEL
    };
    let label: String = words.chars().take_while(fits).collect();
    if label.is_empty() { "thread".into() } else { label.trim_end().into() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(extra: &str) -> ThreadShell {
        let at = "2026-01-01T00:00:00.000Z";
        serde_json::from_str(&format!(r#"{{"id":"t","title":"T","createdAt":"{at}","updatedAt":"{at}"{extra}}}"#))
            .unwrap()
    }

    #[test]
    fn commands_ask_in_a_side_chat() {
        for (prompt, asked) in [
            ("/side What is this?", "What is this?"),
            (" /BTW  why\nso ", "why\nso"),
            ("/side", ""),
            ("/btw /btw /btw why", "why"),
            ("/btw /btwx", "/btwx"),
            ("/side /btw", "/btw"),
            ("/side\nNew line", "New line"),
        ] {
            assert_eq!(question(prompt), Some(asked), "{prompt:?}");
        }
        for prompt in ["", "side", "/sides x", "/btwé", "/side/x", "Say /side", "é"] {
            assert_eq!(question(prompt), None, "{prompt:?}");
        }
    }

    #[test]
    fn not_every_thread_can_have_one() {
        let environment = |capabilities: &str| -> Environment {
            serde_json::from_str(&format!(r#"{{"environmentId":"e","capabilities":{capabilities}}}"#)).unwrap()
        };
        let (new, old) = (environment(r#"{"sideChats":true}"#), environment("{}"));
        let plain = thread(r#","lineage":{}"#);
        assert_eq!(obstacle(Some(&plain), Some(&new)), None);
        assert!(obstacle(Some(&plain), Some(&old)).is_some());
        assert!(obstacle(Some(&plain), None).is_some());
        assert!(obstacle(None, Some(&new)).is_some());
        let side_chat = thread(r#","lineage":{"parentThreadId":"p","sideChat":true}"#);
        let subagent = thread(r#","lineage":{"parentThreadId":"p","relationshipToParent":"subagent"}"#);
        assert!(obstacle(Some(&side_chat), Some(&new)).is_some());
        assert!(obstacle(Some(&subagent), Some(&new)).is_some());
        assert_eq!(parent_of(&side_chat).map(|id| &**id), Some("p"));
        assert_eq!(parent_of(&subagent), None);
        let gone = r#","lineage":{"parentThreadId":"p","sideChat":true},"deletedAt":"2026-01-01T00:00:00.000Z""#;
        assert_eq!(parent_of(&thread(gone)), None);
    }

    #[test]
    fn the_mark_says_who_has_to_do_something() {
        assert_eq!(Mark::of(&thread(r#","latestRunId":"r","status":"completed""#)), None);
        assert_eq!(Mark::of(&thread(r#","latestRunId":"r","status":"running""#)), Some(Mark::Working));
        let asks = r#","status":"running","pendingRuntimeRequest":{"kind":"approval"}"#;
        assert_eq!(Mark::of(&thread(asks)), Some(Mark::Asks));
    }

    #[test]
    fn references_are_links_with_a_record() {
        let mut chat = thread(r#","lineage":{}"#);
        (chat.environment, chat.id, chat.title) = ("e".into(), "a-1".into(), " Why [this]\\ \n works ".into());
        let reference = Reference::new(&chat);
        assert_eq!(reference.markdown(), "[Why this works](t3-context://v1/thread/thread_a-1)");
        assert_eq!(
            reference.record(),
            json!({ "version": 1, "kind": "thread", "contextId": "thread_a-1", "label": "Why this works",
                "environmentId": "e", "threadId": "a-1", "title": "Why this works" })
        );
        assert_eq!(&*label("[]"), "thread");
        assert_eq!(label(&"é".repeat(300)).chars().count(), 200);
        assert_eq!(label(&"😀".repeat(300)).chars().count(), 100);
        let odd = |id: &str| Reference { environment: "e".into(), thread: id.into(), label: "x".into() }.id();
        assert!(odd("a/b").starts_with("thread_a-b-"));
        assert_ne!(odd("a/b"), odd("a.b"));
        assert!(odd(&"é".repeat(200)).len() <= LONGEST_REFERENCE);
    }
}
