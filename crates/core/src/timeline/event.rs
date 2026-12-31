//! Rows about the thread itself, rather than about the work in it.

use crate::{
    model::{Handoff, ItemBody, ItemStatus, TurnItem},
    models::model_name,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Event {
    pub icon: Icon,
    pub label: String,
    /// Stands behind the label, but further back.
    pub detail: Option<String>,
    pub failed: bool,
    /// The agent waits for an answer, which only T3 Code can give.
    pub is_question: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Icon {
    Stop,
    Fork,
    Handoff,
    T3,
    Key,
    Link,
    Check,
    Lock,
}

impl Event {
    /// `inherited` items belong to the thread that this one was forked from.
    pub fn of(item: &TurnItem, inherited: bool) -> Self {
        let event =
            |icon, label: &str| Self { icon, label: label.to_owned(), detail: None, failed: false, is_question: false };
        match &item.body {
            ItemBody::InterruptResult(result) => Self {
                detail: Some(result.message.to_string()).filter(|reason| !reason.trim().is_empty()),
                ..event(Icon::Stop, "Run interrupted")
            },
            ItemBody::Fork(fork) => match &fork.source {
                Some(source) if &*source.kind != "run" => event(Icon::Fork, "Conversation fork"),
                _ => event(Icon::Fork, "Forked from conversation"),
            },
            ItemBody::Handoff(handoff) => Self {
                detail: Some(models(handoff)).filter(|models| !models.is_empty()),
                failed: item.status == ItemStatus::Failed,
                ..event(Icon::Handoff, "Context handoff")
            },
            ItemBody::ThreadCreated(_) => match &item.title {
                Some(title) => event(Icon::T3, &format!("Created thread · {title}")),
                None => event(Icon::T3, "Created thread"),
            },
            ItemBody::Secret(secret) => {
                let (icon, outcome) = match secret.secret_status.as_deref() {
                    Some("pending") if inherited => (Icon::Lock, "Waiting for an answer in the original thread"),
                    Some("pending") => {
                        let detail = Some(secret.reason.to_string()).filter(|reason| !reason.is_empty());
                        return Self { detail, is_question: true, ..event(Icon::Key, &secret.label) };
                    }
                    Some("saved") => (Icon::Check, "Saved securely and kept private"),
                    Some("declined") => (Icon::Lock, "Declined"),
                    _ => (Icon::Lock, "Request ended"),
                };
                event(icon, &format!("{} · {outcome}", secret.label))
            }
            ItemBody::LinkRequest => event(Icon::Link, "Link another computer"),
            ItemBody::HandoffRequest => event(Icon::Handoff, "Move this thread"),
            ItemBody::FeedbackRequest => event(Icon::T3, "Send feedback"),
            _ => event(Icon::T3, item.title.as_deref().unwrap_or("Event")),
        }
    }
}

/// "Opus 5.6 → GPT-6"
fn models(handoff: &Handoff) -> String {
    let from: Vec<String> = if handoff.from_model_selections.is_empty() {
        handoff.from_provider_instance_ids.iter().map(ToString::to_string).collect()
    } else {
        handoff.from_model_selections.iter().map(|selection| model_name(&selection.model)).collect()
    };
    let to = handoff
        .to_model
        .as_deref()
        .map(model_name)
        .or_else(|| handoff.to_provider_instance_id.as_ref().map(ToString::to_string));
    match to {
        Some(to) if from.is_empty() => to,
        Some(to) => format!("{} → {to}", from.join(", ")),
        None => from.join(", "),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(fields: &str) -> Event {
        let base = r#""id":"i","runId":null,"ordinal":3,"status":"completed","updatedAt":"2026-12-31T11:07:54.123Z""#;
        Event::of(&TurnItem::parse(&format!("{{{base},{fields}}}")).unwrap(), false)
    }

    #[test]
    fn events_say_what_happened() {
        assert_eq!(
            event(r#""type":"fork","source":{"type":"node","nodeId":"n"},"targetThreadId":"t""#).label,
            "Conversation fork"
        );
        assert_eq!(
            event(r#""type":"thread_created","title":"Fix it","targetThreadId":"t""#).label,
            "Created thread · Fix it"
        );
        assert_eq!(
            event(r#""type":"secret_request","label":"Token","secretStatus":"saved""#).label,
            "Token · Saved securely and kept private"
        );
        let handoff = event(
            r#""type":"handoff","fromModelSelections":[{"instanceId":"claude","model":"claude-opus-5-6"}],"toModel":"claude-haiku-5-5""#,
        );
        assert_eq!(handoff.detail.as_deref(), Some("Opus 5.6 → Haiku 5.5"));
    }
}
