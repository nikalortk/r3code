//! What the user does to a pull request, and the requests that do it.

use std::{borrow::Cow, sync::Arc};

use serde_json::{Value, json};

use super::{
    Reference,
    diff::Line,
    model::{Action, CommentKind, MergeMethod, Reacted, ReviewerKind, Side, UpdateMethod, Verdict},
    payload,
};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Change {
    pub reference: Arc<Reference>,
    pub kind: Kind,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Run {
        action: Action,
        merge_method: Option<MergeMethod>,
        update_method: Option<UpdateMethod>,
        /// The commit the user saw. With newer ones the host refuses.
        head: Option<Arc<str>>,
    },
    Title(Arc<str>),
    Description(Arc<str>),
    Comment(Arc<str>),
    /// Another text for a comment that is there.
    Rewrite {
        comment: Arc<str>,
        kind: CommentKind,
        body: Arc<str>,
    },
    Reply {
        thread: Arc<str>,
        body: Arc<str>,
    },
    Resolve {
        thread: Arc<str>,
        is_resolved: bool,
    },
    React {
        /// A comment, or the pull request itself.
        subject: Option<Arc<str>>,
        reaction: Reacted,
        is_added: bool,
    },
    Review {
        verdict: Verdict,
        body: Arc<str>,
        comments: Vec<LineComment>,
        head: Option<Arc<str>>,
    },
    Viewed {
        path: Arc<str>,
        is_viewed: bool,
    },
    /// Asks people for a review, or takes that back.
    Reviewers {
        people: Vec<Asked>,
        is_requested: bool,
    },
    /// Puts labels on, or takes them off.
    Labels {
        names: Vec<Arc<str>>,
        is_applied: bool,
    },
}

/// Someone who is asked for a review.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Asked {
    pub id: Arc<str>,
    pub kind: ReviewerKind,
    pub login: Arc<str>,
}

/// The most labels or people that one request may change.
pub const MOST_AT_ONCE: usize = 25;

/// A comment about a line, which waits for the review it belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct LineComment {
    pub path: Arc<str>,
    /// What the file was called before, if that changed.
    pub old_path: Option<Arc<str>>,
    pub line: Line,
    pub body: Arc<str>,
}

impl LineComment {
    fn payload(&self) -> Value {
        let Line { old, new } = self.line;
        let position = match (old, new) {
            (Some(old), Some(new)) => {
                json!({ "kind": "context", "oldLine": old, "newLine": new, "side": Side::Right })
            }
            (Some(old), None) => json!({ "kind": "deleted", "oldLine": old }),
            (None, new) => json!({ "kind": "added", "newLine": new }),
        };
        let mut payload = json!({ "path": self.path, "position": position, "body": self.body });
        if let Some(old_path) = &self.old_path {
            payload["oldPath"] = (&**old_path).into();
        }
        payload
    }
}

impl Change {
    /// The name of the request, and what is in it.
    pub(crate) fn request(&self) -> (&'static str, Value) {
        let (tag, more) = self.kind.request();
        let mut payload = payload(&self.reference);
        if let (Some(payload), Value::Object(more)) = (payload.as_object_mut(), more) {
            payload.extend(more.into_iter().filter(|(_, value)| !value.is_null()));
        }
        (tag, payload)
    }
}

impl Kind {
    pub fn run(action: Action) -> Self {
        Self::Run { action, merge_method: None, update_method: None, head: None }
    }

    fn request(&self) -> (&'static str, Value) {
        match self {
            Self::Run { action, merge_method, update_method, head } => (
                "pullRequests.runAction",
                json!({ "action": action, "mergeMethod": merge_method, "updateMethod": update_method,
                    "expectedHeadSha": head }),
            ),
            Self::Title(title) => ("pullRequests.update", json!({ "title": title })),
            Self::Description(body) => ("pullRequests.update", json!({ "body": body })),
            Self::Comment(body) => ("pullRequests.comment", json!({ "body": body })),
            Self::Rewrite { comment, kind, body } => {
                ("pullRequests.updateComment", json!({ "commentId": comment, "kind": kind, "body": body }))
            }
            Self::Reply { thread, body } => ("pullRequests.replyToThread", json!({ "threadId": thread, "body": body })),
            Self::Resolve { thread, is_resolved } => {
                ("pullRequests.setThreadResolution", json!({ "threadId": thread, "resolved": is_resolved }))
            }
            Self::React { subject, reaction, is_added } => {
                ("pullRequests.setReaction", json!({ "subjectId": subject, "content": reaction, "reacted": is_added }))
            }
            Self::Review { verdict, body, comments, head } => {
                let comments: Vec<Value> = comments.iter().map(LineComment::payload).collect();
                (
                    "pullRequests.submitReview",
                    json!({ "verdict": verdict, "body": body, "comments": comments, "expectedHeadSha": head }),
                )
            }
            Self::Viewed { path, is_viewed } => {
                ("pullRequests.setFilesViewed", json!({ "files": [{ "path": path, "viewed": is_viewed }] }))
            }
            Self::Reviewers { people, is_requested } => {
                let people: Vec<Value> =
                    people.iter().map(|person| json!({ "id": person.id, "kind": person.kind })).collect();
                ("pullRequests.requestReviewers", json!({ "reviewers": people, "requested": is_requested }))
            }
            Self::Labels { names, is_applied } => {
                ("pullRequests.setLabels", json!({ "labels": names, "applied": is_applied }))
            }
        }
    }

    /// What to say when the host did not take it, and what may help.
    pub fn failure(&self) -> (Cow<'static, str>, &'static str) {
        const AGAIN: &str = "Check your connection and your access to the repository, then try again.";
        let title = match self {
            Self::Run { action, .. } => match action {
                Action::Merge => "Could not merge this pull request",
                Action::Ready => "Could not mark this pull request as ready",
                Action::Draft => "Could not convert this pull request to a draft",
                Action::Close => "Could not close this pull request",
                Action::Reopen => "Could not reopen this pull request",
                Action::EnableAutoMerge => "Could not enable auto-merge",
                Action::DisableAutoMerge => "Could not disable auto-merge",
                Action::UpdateBranch => "Could not update the branch",
                Action::Revert => "Could not revert this pull request",
                Action::DeleteBranch => "Could not delete the branch",
                Action::ApproveWorkflows => "Could not approve the workflows",
                Action::Unknown => "Could not change this pull request",
            },
            Self::Title(_) => "Could not change the title",
            Self::Description(_) => "Could not change the description",
            Self::Comment(_) => "Could not post the comment",
            Self::Rewrite { .. } => "Could not change the comment",
            Self::Reply { .. } => "Could not post the reply",
            Self::Resolve { is_resolved: true, .. } => "Could not resolve the conversation",
            Self::Resolve { .. } => "Could not reopen the conversation",
            Self::React { .. } => "Could not change the reaction",
            Self::Review { .. } => "Could not submit the review",
            Self::Viewed { .. } => "Could not change whether the file is viewed",
            Self::Reviewers { people, is_requested } => {
                let who = listed(people.iter().map(|person| &person.login));
                let title = if *is_requested {
                    format!("Could not ask {who} for a review")
                } else {
                    format!("Could not take back the review request to {who}")
                };
                return (title.into(), AGAIN);
            }
            Self::Labels { names, is_applied } => {
                let which = listed(names);
                let title = if *is_applied {
                    format!("Could not put {which} on")
                } else {
                    format!("Could not take {which} off")
                };
                return (title.into(), AGAIN);
            }
        };
        let hint = match self {
            Self::Run { action: Action::Merge, .. } => {
                "Check that the branch can be merged and that you have access to merge it, then try again."
            }
            _ => AGAIN,
        };
        (title.into(), hint)
    }

    /// Whether it changes who is asked or which labels there are.
    pub fn is_choice(&self) -> bool {
        matches!(self, Self::Reviewers { .. } | Self::Labels { .. })
    }

    /// Whether the conversation is different afterwards, rather than the pull request itself.
    pub fn is_talk(&self) -> bool {
        matches!(
            self,
            Self::Comment(_) | Self::Rewrite { .. } | Self::Reply { .. } | Self::Resolve { .. } | Self::React { .. }
        )
    }
}

/// "a", "a and b" or "a, b and c".
fn listed<'a>(names: impl IntoIterator<Item = &'a Arc<str>>) -> String {
    let names: Vec<&str> = names.into_iter().map(|name| &**name).collect();
    match &names[..] {
        [] => String::new(),
        [one] => (*one).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(kind: Kind) -> (&'static str, Value) {
        let reference = Reference { project_id: "p".into(), host: None, repository: "acme/app".into(), number: 7 };
        let (tag, mut payload) = Change { reference: reference.into(), kind }.request();
        let payload = payload.as_object_mut().unwrap();
        for (key, value) in [("projectId", json!("p")), ("repository", json!("acme/app")), ("number", json!(7))] {
            assert_eq!(payload.remove(key), Some(value), "every request names the pull request");
        }
        (tag, Value::Object(payload.clone()))
    }

    #[test]
    fn a_merge_only_applies_to_what_the_user_saw() {
        let merge = Kind::Run {
            action: Action::Merge,
            merge_method: Some(MergeMethod::Squash),
            update_method: None,
            head: Some("abc".into()),
        };
        assert_eq!(
            request(merge),
            ("pullRequests.runAction", json!({ "action": "merge", "mergeMethod": "squash", "expectedHeadSha": "abc" }))
        );
        assert_eq!(request(Kind::run(Action::Close)).1, json!({ "action": "close" }));
    }

    #[test]
    fn a_review_carries_its_line_comments() {
        let comment = |old, new, old_path: Option<&str>| LineComment {
            path: "a.rs".into(),
            old_path: old_path.map(Into::into),
            line: Line { old, new },
            body: "Why?".into(),
        };
        let comments =
            vec![comment(None, Some(4), None), comment(Some(3), None, Some("b.rs")), comment(Some(1), Some(2), None)];
        let review = Kind::Review { verdict: Verdict::RequestChanges, body: "".into(), comments, head: None };
        assert_eq!(
            request(review),
            (
                "pullRequests.submitReview",
                json!({ "verdict": "request-changes", "body": "", "comments": [
                    { "path": "a.rs", "position": { "kind": "added", "newLine": 4 }, "body": "Why?" },
                    { "path": "a.rs", "position": { "kind": "deleted", "oldLine": 3 }, "body": "Why?", "oldPath": "b.rs" },
                    { "path": "a.rs", "position": { "kind": "context", "oldLine": 1, "newLine": 2, "side": "right" },
                        "body": "Why?" },
                ] })
            )
        );
    }

    #[test]
    fn changes_say_what_they_are_about() {
        let rewrite = Kind::Rewrite { comment: "c".into(), kind: CommentKind::Line, body: "b".into() };
        assert_eq!(request(rewrite).1, json!({ "commentId": "c", "kind": "review-comment", "body": "b" }));
        let react = Kind::React { subject: None, reaction: Reacted::Heart, is_added: true };
        assert_eq!(request(react), ("pullRequests.setReaction", json!({ "content": "heart", "reacted": true })));
        let viewed = Kind::Viewed { path: "a".into(), is_viewed: true };
        assert_eq!(request(viewed).1, json!({ "files": [{ "path": "a", "viewed": true }] }));
        let asked = Asked { id: "7".into(), kind: ReviewerKind::User, login: "grace".into() };
        let ask = Kind::Reviewers { people: vec![asked], is_requested: true };
        assert_eq!(ask.failure().0, "Could not ask grace for a review");
        assert_eq!(request(ask).1, json!({ "reviewers": [{ "id": "7", "kind": "user" }], "requested": true }));
        let label = Kind::Labels { names: vec!["bug".into(), "ui".into()], is_applied: false };
        assert_eq!(label.failure().0, "Could not take bug and ui off");
        assert_eq!(request(label), ("pullRequests.setLabels", json!({ "labels": ["bug", "ui"], "applied": false })));
        assert_eq!(request(Kind::Description("".into())).1, json!({ "body": "" }), "an empty one is a change, too");
    }
}
