//! A change to a thread itself, such as another title, or a side chat that leaves it.

use std::sync::Arc;

use serde::Serialize;

use crate::{
    model::{Id, new_id},
    prompt::SOURCE,
    shell::Shell,
    side_chat,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Edit {
    /// Names this attempt. The server carries it out once, however often it arrives.
    id: Id,
    pub thread: Id,
    pub change: Change,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Change {
    /// The key decides the place among the pinned threads.
    Pin {
        order_key: Option<String>,
    },
    Unpin,
    Rename(Arc<str>),
    Delete,
    /// Deletes a side chat, but only if nothing was ever said in it.
    DeleteUnused,
    /// Starts a side chat with this id, which knows what was said in the thread so far.
    StartSideChat(Id),
}

/// What the server gets to read.
#[derive(Debug, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Payload<'a> {
    Change {
        #[serde(rename = "type")]
        kind: &'a str,
        command_id: &'a str,
        thread_id: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        order_key: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        title: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        only_if_unused: Option<bool>,
    },
    Fork {
        #[serde(rename = "type")]
        kind: &'a str,
        command_id: &'a str,
        created_by: &'a str,
        creation_source: &'a str,
        source_thread_id: &'a str,
        target_thread_id: &'a str,
        source_point: Point,
        side_chat: bool,
        title: &'a str,
    },
}

/// Up to where a fork knows its source.
#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Point {
    /// The end of the last turn that is over.
    LatestStable,
}

impl Edit {
    pub fn new(thread: Id, change: Change) -> Self {
        Self { id: new_id(), thread, change }
    }

    /// The name of the request that carries this edit, and what is in it.
    pub fn request(&self) -> (&'static str, Payload<'_>) {
        let (command_id, thread_id) = (&*self.id, &*self.thread);
        let change = |kind, order_key, title, only_if_unused| Payload::Change {
            kind,
            command_id,
            thread_id,
            order_key,
            title,
            only_if_unused,
        };
        let payload = match &self.change {
            Change::Pin { order_key } => change("thread.pin", order_key.as_deref(), None, None),
            Change::Unpin => change("thread.unpin", None, None, None),
            Change::Rename(title) => change("thread.metadata.update", None, Some(title), None),
            Change::Delete => change("thread.delete", None, None, None),
            Change::DeleteUnused => change("thread.delete", None, None, Some(true)),
            Change::StartSideChat(side_chat) => Payload::Fork {
                kind: "thread.fork",
                command_id,
                created_by: "user",
                creation_source: SOURCE,
                source_thread_id: thread_id,
                target_thread_id: side_chat,
                source_point: Point::LatestStable,
                side_chat: true,
                title: side_chat::TITLE,
            },
        };
        ("orchestration.dispatchCommand", payload)
    }
}

impl Change {
    /// Pins a thread above those that are pinned already.
    pub fn pin(shell: &Shell) -> Self {
        let pinned = shell.threads.iter().filter(|thread| thread.pinned_at.is_some());
        let first = pinned.filter_map(|thread| thread.pin_order_key.as_deref()).min();
        Self::Pin { order_key: key_before(first.unwrap_or_default()) }
    }
}

/// A key that sorts before this one, as T3 Code makes them: letters that are read like the digits of
/// a fraction. An empty one stands for the end of the list. `None` if the key is none of T3 Code's.
fn key_before(key: &str) -> Option<String> {
    // Keys with this in front come before all others.
    let digits = key.strip_prefix('0').unwrap_or(key);
    let is_valid = digits.bytes().all(|digit| digit.is_ascii_lowercase()) && !digits.ends_with('a');
    if !is_valid || digits.is_empty() && !key.is_empty() {
        return None;
    }
    // What comes before the first digit above zero stays.
    let rest = digits.trim_start_matches('a');
    let same = &key[..key.len() - rest.len()];
    let middle = match rest.as_bytes() {
        [] => "n".to_owned(),
        [b'b'] => "an".to_owned(),
        [b'b', ..] => "b".to_owned(),
        [digit, ..] => char::from(b'a' + (digit - b'a').div_ceil(2)).to_string(),
    };
    Some(format!("{same}{middle}"))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::shell::ShellState;

    fn payload(change: Change) -> serde_json::Value {
        let edit = Edit { id: "c".into(), thread: "t".into(), change };
        let (tag, payload) = edit.request();
        assert_eq!(tag, "orchestration.dispatchCommand");
        serde_json::to_value(payload).unwrap()
    }

    #[test]
    fn edits_are_commands() {
        let command = |kind: &str| json!({ "type": kind, "commandId": "c", "threadId": "t" });
        assert_eq!(payload(Change::Pin { order_key: None }), command("thread.pin"));
        assert_eq!(payload(Change::Unpin), command("thread.unpin"));
        assert_eq!(payload(Change::Delete), command("thread.delete"));
        assert_eq!(payload(Change::DeleteUnused)["onlyIfUnused"], true);
        assert_eq!(
            payload(Change::StartSideChat("s".into())),
            json!({ "type": "thread.fork", "commandId": "c", "createdBy": "user", "creationSource": "web",
                "sourceThreadId": "t", "targetThreadId": "s", "sourcePoint": { "type": "latest_stable" },
                "sideChat": true, "title": "Side chat" })
        );
        assert_eq!(
            payload(Change::Rename("New".into())),
            json!({ "type": "thread.metadata.update", "commandId": "c", "threadId": "t", "title": "New" })
        );
        assert_eq!(payload(Change::Pin { order_key: Some("n".into()) })["orderKey"], "n");
    }

    #[test]
    fn a_new_pin_goes_above_the_others() {
        // What T3 Code's `pinOrderKeyBetween(null, key)` returns.
        for (key, before) in
            [("", "n"), ("n", "h"), ("h", "e"), ("c", "b"), ("b", "an"), ("bx", "b"), ("an", "ah"), ("aab", "aaan")]
        {
            assert_eq!(key_before(key).as_deref(), Some(before), "before {key:?}");
        }
        assert_eq!(key_before("0n").as_deref(), Some("0h"));
        for key in ["0", "a", "na", "N", "n1"] {
            assert_eq!(key_before(key), None, "before {key:?}");
        }
        let mut key = String::new();
        for _ in 0..50 {
            let before = key_before(&key).unwrap();
            assert!(key.is_empty() || before < key, "{before} before {key}");
            key = before;
        }
    }

    #[test]
    fn only_pinned_threads_count() {
        let at = "2026-01-01T00:00:00.000Z";
        let thread = |id: &str, pinned_at: Option<&str>, key: Option<&str>| {
            json!({ "id": id, "title": id, "lineage": {}, "createdAt": at, "updatedAt": at,
                "pinnedAt": pinned_at, "pinOrderKey": key })
        };
        let threads = [
            thread("a", Some(at), Some("t")),
            thread("b", Some(at), Some("n")),
            thread("c", Some(at), None),
            thread("d", None, Some("b")),
        ];
        let mut state = ShellState::default();
        state.replace(&json!({ "snapshotSequence": 1, "threads": threads }).to_string());
        assert_eq!(state.shell().threads.len(), 4);
        assert_eq!(Change::pin(state.shell()), Change::Pin { order_key: Some("h".into()) });
    }
}
