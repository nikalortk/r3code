//! A pull request as the panel next to a thread shows it: what the host says about it, what the
//! user may do with it, and the requests that do it.

pub mod change;
pub mod conversation;
pub mod diff;
pub mod handoff;
pub mod model;
pub mod review;
pub mod status;

use std::sync::Arc;

use serde::Serialize;

use crate::{
    model::{Id, PullRequest, ThreadShell},
    sidebar::shown_pull_request,
};

/// Names a pull request. Every request about it carries this.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Reference {
    pub project_id: Id,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<Arc<str>>,
    pub repository: Arc<str>,
    pub number: u64,
}

/// The pull request that a thread's panel opens.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub reference: Arc<Reference>,
    pub url: Option<Arc<str>>,
}

impl Target {
    /// The one that the sidebar names, too. Older links don't say where the repository is, and
    /// then there is nothing to ask the server for.
    pub fn of(thread: &ThreadShell) -> Option<Self> {
        Self::new(shown_pull_request(thread)?, thread.project_id.as_ref())
    }

    fn new(link: &PullRequest, project: Option<&Id>) -> Option<Self> {
        let reference = Reference {
            project_id: link.project_id.as_ref().or(project)?.clone(),
            host: link.host.clone(),
            repository: link.repository.clone()?,
            number: link.number,
        };
        Some(Self { reference: reference.into(), url: link.url.clone() })
    }
}

/// What to read about a pull request.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Part {
    /// Everything but the conversation and the changes.
    Detail,
    /// The conversation and the commits.
    Activity,
    /// Only the checks, which change more often than the rest.
    Checks,
    /// Which files the user has read.
    Viewed,
    /// The replies that did not come with a conversation.
    Replies { thread: Arc<str>, cursor: Arc<str> },
}

/// The answer to a [`Part`].
#[derive(Clone, Debug)]
pub enum Content {
    Detail(Arc<model::Detail>),
    Activity(Arc<model::Activity>),
    Checks(Arc<model::Checks>),
    Viewed(Arc<[model::ViewedFile]>),
    Replies { thread: Arc<str>, page: Arc<model::Replies> },
}

impl Part {
    /// The name of the request, and what it says besides the pull request.
    pub(crate) fn request(&self, reference: &Reference) -> (&'static str, serde_json::Value) {
        let (tag, mut payload) = (self.tag(), payload(reference));
        match self {
            // What is shown is also what a merge goes by, so it may not come from a cache.
            Self::Detail => payload["allowStale"] = false.into(),
            Self::Replies { thread, cursor } => {
                payload["threadId"] = (&**thread).into();
                payload["cursor"] = (&**cursor).into();
            }
            Self::Activity | Self::Checks | Self::Viewed => {}
        }
        (tag, payload)
    }

    fn tag(&self) -> &'static str {
        match self {
            Self::Detail => "pullRequests.detail",
            Self::Activity => "pullRequests.activity",
            Self::Checks => "pullRequests.checks",
            Self::Viewed => "pullRequests.filesViewed",
            Self::Replies { .. } => "pullRequests.threadComments",
        }
    }

    pub(crate) fn read(&self, raw: &str) -> serde_json::Result<Content> {
        Ok(match self {
            Self::Detail => Content::Detail(Arc::new(serde_json::from_str(raw)?)),
            Self::Activity => Content::Activity(Arc::new(serde_json::from_str(raw)?)),
            Self::Checks => Content::Checks(Arc::new(serde_json::from_str(raw)?)),
            Self::Viewed => Content::Viewed(serde_json::from_str::<model::ViewedFiles>(raw)?.files.into()),
            Self::Replies { thread, .. } => {
                Content::Replies { thread: thread.clone(), page: Arc::new(serde_json::from_str(raw)?) }
            }
        })
    }
}

/// The reference as JSON, for requests that say more.
pub(crate) fn payload(reference: &Reference) -> serde_json::Value {
    serde_json::to_value(reference).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn thread(links: serde_json::Value) -> ThreadShell {
        let at = "2026-01-01T00:00:00.000Z";
        let mut thread =
            json!({ "id": "t", "title": "T", "projectId": "p", "lineage": {}, "createdAt": at, "updatedAt": at });
        for (key, value) in links.as_object().unwrap() {
            thread[key] = value.clone();
        }
        serde_json::from_str(&thread.to_string()).unwrap()
    }

    #[test]
    fn a_thread_opens_the_pull_request_its_row_names() {
        let link = |number: u64, state: &str| json!({ "host": "github.com", "repository": "acme/app", "number": number, "snapshot": { "state": state } });
        let target = Target::of(&thread(json!({ "pullRequests": [link(1, "merged"), link(2, "open")] }))).unwrap();
        assert_eq!(target.reference.number, 2);
        assert_eq!(
            payload(&target.reference),
            json!({ "projectId": "p", "host": "github.com", "repository": "acme/app", "number": 2 })
        );
        let linked = json!({ "linkedPullRequest": { "projectId": "q", "repository": "acme/app", "number": 3 } });
        assert_eq!(&*Target::of(&thread(linked)).unwrap().reference.project_id, "q");
        assert_eq!(Target::of(&thread(json!({}))), None);
        let nowhere = json!({ "branchPullRequest": { "number": 3 } });
        assert_eq!(Target::of(&thread(nowhere)), None, "no repository to ask about");
    }

    #[test]
    fn replies_are_asked_for_by_page() {
        let reference = Reference { project_id: "p".into(), host: None, repository: "acme/app".into(), number: 1 };
        let part = Part::Replies { thread: "r".into(), cursor: "c".into() };
        let (tag, payload) = part.request(&reference);
        assert_eq!(tag, "pullRequests.threadComments");
        assert_eq!(
            payload,
            json!({ "projectId": "p", "repository": "acme/app", "number": 1, "threadId": "r", "cursor": "c" })
        );
    }
}
