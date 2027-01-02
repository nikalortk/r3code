//! A prompt on its way to an agent, in a thread that exists or in a new one.

use std::{borrow::Cow, sync::Arc};

use serde::Serialize;
use serde_json::{Value, json};

use crate::{
    attachment::Kind,
    model::{Id, ModelSelection},
    side_chat::Reference,
};

/// The server takes no longer texts, counted like JavaScript does.
pub const LONGEST_TEXT: usize = 120_000;
const LONGEST_TITLE: usize = 50;
/// Agents expect some text, so prompts with nothing but files say this.
const NO_TEXT: &str = "[User attached one or more files without additional text. Respond using the conversation context and the attached files.]";
/// Says where threads come from. The server only knows its own clients.
pub(crate) const SOURCE: &str = "web";

#[derive(Clone, Debug)]
pub struct Prompt {
    /// Names this attempt. The server carries it out once, however often it arrives.
    pub id: Id,
    pub thread: Id,
    pub text: Arc<str>,
    /// Files that were handed over before, by the ids they got then.
    pub attachments: Vec<Id>,
    /// Other threads that the agent can read. They go behind the text.
    pub references: Vec<Reference>,
    pub model: ModelSelection,
    pub target: Target,
}

#[derive(Clone, Debug)]
pub enum Target {
    /// Starts a thread.
    New { project: Id, title: String, workspace: Workspace, runtime_mode: Arc<str> },
    /// `is_steer` hands the prompt to an agent that is at work.
    Thread { is_steer: bool },
}

/// Where the agent of a new thread works.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all_fields = "camelCase")]
pub enum Workspace {
    /// In the project's own folder.
    #[serde(rename = "root")]
    Folder,
    #[serde(rename = "worktree")]
    Worktree {
        #[serde(skip_serializing_if = "Option::is_none")]
        base_ref: Option<Arc<str>>,
        start_from_origin: bool,
    },
}

/// A file the server already has.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Uploaded {
    #[serde(rename = "type")]
    pub kind: Kind,
    pub id: Arc<str>,
    pub name: Arc<str>,
    pub mime_type: &'static str,
    pub size_bytes: usize,
}

/// What the server gets to read.
#[derive(Debug, Serialize)]
#[serde(untagged, rename_all_fields = "camelCase")]
pub enum Payload<'a> {
    Launch {
        command_id: &'a str,
        creation_source: &'a str,
        thread_id: &'a str,
        project_id: &'a str,
        title: &'a str,
        /// The title only stands until a model has thought of a better one.
        generate_title: bool,
        model_selection: &'a ModelSelection,
        runtime_mode: &'a str,
        interaction_mode: &'a str,
        workspace_strategy: &'a Workspace,
        initial_message: Message<'a>,
    },
    Dispatch {
        #[serde(rename = "type")]
        kind: &'a str,
        command_id: &'a str,
        created_by: &'a str,
        creation_source: &'a str,
        thread_id: &'a str,
        #[serde(flatten)]
        message: Message<'a>,
        model_selection: &'a ModelSelection,
        delivery_intent: &'a str,
        dispatch_mode: Mode,
    },
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Message<'a> {
    message_id: &'a str,
    text: Cow<'a, str>,
    attachments: Vec<&'a Uploaded>,
    #[serde(skip_serializing_if = "Option::is_none")]
    context: Option<Value>,
}

#[derive(Debug, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Mode {
    StartImmediately,
}

impl Prompt {
    /// The name of the request that carries this prompt, and what is in it.
    pub fn request<'a>(&'a self, attachments: Vec<&'a Uploaded>) -> (&'static str, Payload<'a>) {
        let text = self.full_text(!attachments.is_empty());
        let context = (!self.references.is_empty()).then(|| {
            let records: Vec<_> = self.references.iter().map(Reference::record).collect();
            json!({ "version": 1, "records": records })
        });
        // Nothing else has this id, and an id may stand for a request and a message at once.
        let message = Message { message_id: &self.id, text, attachments, context };
        match &self.target {
            Target::New { project, title, workspace, runtime_mode } => {
                let payload = Payload::Launch {
                    command_id: &self.id,
                    creation_source: SOURCE,
                    thread_id: &self.thread,
                    project_id: project,
                    title,
                    generate_title: true,
                    model_selection: &self.model,
                    runtime_mode,
                    interaction_mode: "default",
                    workspace_strategy: workspace,
                    initial_message: message,
                };
                ("orchestration.launchThread", payload)
            }
            Target::Thread { is_steer } => {
                let payload = Payload::Dispatch {
                    kind: "message.dispatch",
                    command_id: &self.id,
                    created_by: "user",
                    creation_source: SOURCE,
                    thread_id: &self.thread,
                    message,
                    model_selection: &self.model,
                    delivery_intent: if *is_steer { "steer" } else { "auto" },
                    dispatch_mode: Mode::StartImmediately,
                };
                ("orchestration.dispatchCommand", payload)
            }
        }
    }
}

impl Prompt {
    fn full_text(&self, has_files: bool) -> Cow<'_, str> {
        let text = self.text.trim_end();
        if !self.references.is_empty() {
            let links = self.references.iter().map(Reference::markdown);
            let parts = Some(text.to_owned()).filter(|text| !text.is_empty()).into_iter().chain(links);
            return parts.collect::<Vec<_>>().join(" ").into();
        }
        if text.is_empty() && has_files { NO_TEXT.into() } else { (&*self.text).into() }
    }
}

/// What a new thread is called until a model has thought of a title.
pub fn title<'a>(text: &str, files: impl IntoIterator<Item = (Kind, &'a str)>) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if !text.is_empty() {
        return cut(&text);
    }
    let files: Vec<_> = files.into_iter().collect();
    let images = files.iter().filter(|(kind, _)| *kind == Kind::Image).count();
    match (images, files.first()) {
        (1, _) => "Attached image".to_owned(),
        (2.., _) => "Attached images".to_owned(),
        (0, Some((_, name))) => cut(&format!("File: {name}")),
        (0, None) => "New thread".to_owned(),
    }
}

fn cut(text: &str) -> String {
    match text.char_indices().nth(LONGEST_TITLE) {
        Some((end, _)) => format!("{}...", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn prompt(text: &str, target: Target) -> Prompt {
        let model = ModelSelection { instance_id: "claude".into(), model: "opus".into(), options: Vec::new() };
        Prompt {
            id: "c".into(),
            thread: "t".into(),
            text: text.into(),
            attachments: Vec::new(),
            references: Vec::new(),
            model,
            target,
        }
    }

    #[test]
    fn a_new_thread_comes_with_its_first_prompt() {
        let workspace = Workspace::Worktree { base_ref: Some("main".into()), start_from_origin: true };
        let target =
            Target::New { project: "p".into(), title: "Hello".into(), workspace, runtime_mode: "full-access".into() };
        let prompt = prompt("Hello", target);
        let (tag, payload) = prompt.request(Vec::new());
        assert_eq!(tag, "orchestration.launchThread");
        assert_eq!(
            serde_json::to_value(payload).unwrap(),
            json!({ "commandId": "c", "creationSource": "web", "threadId": "t", "projectId": "p", "title": "Hello",
                "generateTitle": true, "modelSelection": { "instanceId": "claude", "model": "opus" },
                "runtimeMode": "full-access", "interactionMode": "default",
                "workspaceStrategy": { "type": "worktree", "baseRef": "main", "startFromOrigin": true },
                "initialMessage": { "messageId": "c", "text": "Hello", "attachments": [] } })
        );
        assert_eq!(serde_json::to_value(Workspace::Folder).unwrap(), json!({ "type": "root" }));
    }

    #[test]
    fn files_need_no_text() {
        let file = Uploaded {
            kind: Kind::File,
            id: "u".into(),
            name: "notes.md".into(),
            mime_type: "text/markdown",
            size_bytes: 3,
        };
        let prompt = prompt(" ", Target::Thread { is_steer: true });
        let (tag, payload) = prompt.request(vec![&file]);
        assert_eq!(tag, "orchestration.dispatchCommand");
        assert_eq!(
            serde_json::to_value(payload).unwrap(),
            json!({ "type": "message.dispatch", "commandId": "c", "createdBy": "user", "creationSource": "web",
                "threadId": "t", "messageId": "c", "text": NO_TEXT,
                "attachments": [{ "type": "file", "id": "u", "name": "notes.md", "mimeType": "text/markdown", "sizeBytes": 3 }],
                "modelSelection": { "instanceId": "claude", "model": "opus" }, "deliveryIntent": "steer",
                "dispatchMode": { "type": "start_immediately" } })
        );
    }

    #[test]
    fn references_go_behind_the_text() {
        let reference = Reference { environment: "e".into(), thread: "s".into(), label: "Why".into() };
        let sent = |text| {
            let prompt =
                Prompt { references: vec![reference.clone()], ..prompt(text, Target::Thread { is_steer: false }) };
            serde_json::to_value(prompt.request(Vec::new()).1).unwrap()
        };
        let link = "[Why](t3-context://v1/thread/thread_s)";
        assert_eq!(sent("Do it")["text"], format!("Do it {link}"));
        assert_eq!(sent("")["text"], link);
        assert_eq!(sent("")["context"], json!({ "version": 1, "records": [reference.record()] }));
    }

    #[test]
    fn threads_are_named_after_their_prompt() {
        assert_eq!(title("  Sort\n the   list ", []), "Sort the list");
        let long = title(&"word ".repeat(30), []);
        assert!(long.ends_with("word...") && long.len() <= LONGEST_TITLE + 3, "{long}");
        assert_eq!(title(&"é".repeat(60), []), format!("{}...", "é".repeat(50)));
        let (image, file) = ((Kind::Image, "a.png"), (Kind::File, "b.pdf"));
        assert_eq!(title("", [file, image]), "Attached image");
        assert_eq!(title("", [image, image]), "Attached images");
        assert_eq!(title("", [file]), "File: b.pdf");
        assert_eq!(title("", []), "New thread");
    }
}
