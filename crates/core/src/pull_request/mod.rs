//! A pull request as the panel next to a thread shows it: what the host says about it, what the
//! user may do with it, and the requests that do it.

pub mod change;
pub mod conversation;
pub mod diff;
pub mod handoff;
pub mod kind;
pub mod model;
pub mod review;
pub mod status;
pub mod tree;

use std::sync::Arc;

use serde::Serialize;

use crate::{
    model::{Id, Project, PullRequest, ThreadShell},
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
    /// The one that the sidebar names, too.
    pub fn of(thread: &ThreadShell) -> Option<Self> {
        Self::new(shown_pull_request(thread)?, thread.project_id.as_ref())
    }

    /// The pull request that a link leads to, if one of the projects can read it. `project` is
    /// where the link stands. That one comes first.
    pub fn in_link(url: &str, projects: &[Arc<Project>], project: Option<&Id>) -> Option<Self> {
        let address = Address::parse(url)?;
        let host = address.host.to_lowercase();
        let key = format!("{host}/{}", address.repository.to_lowercase());
        let keys = |project: &Project| {
            let identity = project.repository_identity.as_ref();
            let own = identity.and_then(|identity| identity.canonical_key.as_ref());
            let origin = identity.and_then(|identity| identity.origin.as_ref()).map(|origin| &origin.canonical_key);
            [own, origin].map(|key| key.map(|key| key.to_lowercase()))
        };
        let mut candidates: Vec<&Arc<Project>> = projects.iter().collect();
        candidates.sort_by_key(|candidate| Some(&candidate.id) != project);
        let is_its = |candidate: &&&Arc<Project>| keys(candidate).iter().flatten().any(|known| *known == key);
        // Any other project on the same host can read it, too.
        let is_near = |candidate: &&&Arc<Project>| {
            let mut keys = keys(candidate).into_iter().flatten();
            keys.any(|known| known.split_once('/').is_some_and(|(known, _)| known == host))
        };
        let found = candidates.iter().find(is_its).or_else(|| candidates.iter().find(is_near))?;
        let reference = Reference {
            project_id: found.id.clone(),
            host: Some(host.into()),
            repository: address.repository.into(),
            number: address.number,
        };
        Some(Self { reference: reference.into(), url: Some(url.into()) })
    }

    /// Whether a link leads to this pull request.
    pub fn is_at(&self, url: &str) -> bool {
        Address::parse(url).is_some_and(|address| {
            let host = self.reference.host.as_deref();
            address.number == self.reference.number
                && address.repository.eq_ignore_ascii_case(&self.reference.repository)
                && host.is_none_or(|host| host.eq_ignore_ascii_case(address.host))
        })
    }

    fn new(link: &PullRequest, project: Option<&Id>) -> Option<Self> {
        // Older links only say where the repository is in their address.
        let address = link.url.as_deref().and_then(Address::parse);
        let reference = Reference {
            project_id: link.project_id.as_ref().or(project)?.clone(),
            host: link.host.clone().or_else(|| address.as_ref().map(|address| address.host.into())),
            repository: link.repository.clone().or_else(|| address.map(|address| address.repository.into()))?,
            number: link.number,
        };
        Some(Self { reference: reference.into(), url: link.url.clone() })
    }
}

/// What the web address of a pull request says.
#[derive(Debug, PartialEq, Eq)]
struct Address<'a> {
    host: &'a str,
    repository: &'a str,
    number: u64,
}

impl<'a> Address<'a> {
    /// Every host has its own word between the repository and the number.
    fn parse(url: &'a str) -> Option<Self> {
        let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
        let (host, path) = rest.split_once('/')?;
        ["/pull/", "/-/merge_requests/", "/pulls/", "/pull-requests/"].iter().find_map(|word| {
            let (repository, rest) = path.split_once(word)?;
            let end = rest.find(|letter: char| !letter.is_ascii_digit()).unwrap_or(rest.len());
            let is_whole = rest[end..].is_empty() || rest[end..].starts_with(['/', '#', '?']);
            let has_owner = repository.contains('/') && !repository.contains(['?', '#']);
            let number = rest[..end].parse().ok().filter(|_| is_whole && has_owner)?;
            Some(Self { host, repository, number })
        })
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
    /// Who can be asked for a review. With a query, the host searches everyone.
    Reviewers { query: Option<Arc<str>> },
    /// The labels that the repository has.
    Labels,
    /// What was made for it. The text of a web page only comes when it is asked for by its
    /// number and when it changed last.
    Artifacts { page: u32, head: Option<Arc<str>>, html: Option<(u64, Arc<str>)> },
    /// How many of the changed lines are code, tests and so on.
    Breakdown,
}

/// The answer to a [`Part`].
#[derive(Clone, Debug)]
pub enum Content {
    Detail(Arc<model::Detail>),
    Activity(Arc<model::Activity>),
    Checks(Arc<model::Checks>),
    Viewed(Arc<[model::ViewedFile]>),
    Replies {
        thread: Arc<str>,
        page: Arc<model::Replies>,
    },
    Reviewers {
        query: Option<Arc<str>>,
        list: Arc<model::Candidates<model::ReviewerCandidate>>,
    },
    Labels(Arc<model::Candidates<model::LabelCandidate>>),
    Artifacts {
        page: u32,
        html: Option<u64>,
        list: Arc<model::Artifacts>,
    },
    /// `None` where the host does not count by file.
    Breakdown(Option<model::Breakdown>),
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
            Self::Reviewers { query: Some(query) } => payload["query"] = (&**query).into(),
            Self::Artifacts { page, head, html } => {
                payload["page"] = (*page).into();
                if let Some(head) = head {
                    payload["headSha"] = (&**head).into();
                }
                if let Some((number, updated_at)) = html {
                    payload["html"] = serde_json::json!({ "number": number, "updatedAt": updated_at });
                }
            }
            Self::Activity
            | Self::Checks
            | Self::Viewed
            | Self::Reviewers { query: None }
            | Self::Labels
            | Self::Breakdown => {}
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
            Self::Reviewers { .. } => "pullRequests.reviewerCandidates",
            Self::Labels => "pullRequests.labelCandidates",
            Self::Artifacts { .. } => "pullRequests.artifacts",
            Self::Breakdown => "pullRequests.changeBreakdown",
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
            Self::Reviewers { query } => {
                Content::Reviewers { query: query.clone(), list: Arc::new(serde_json::from_str(raw)?) }
            }
            Self::Labels => Content::Labels(Arc::new(serde_json::from_str(raw)?)),
            Self::Artifacts { page, html, .. } => Content::Artifacts {
                page: *page,
                html: html.as_ref().map(|(number, _)| *number),
                list: Arc::new(serde_json::from_str(raw)?),
            },
            Self::Breakdown => Content::Breakdown(serde_json::from_str(raw)?),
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
        let old = json!({ "branchPullRequest": { "number": 3, "url": "https://github.com/acme/app/pull/3" } });
        let old = Target::of(&thread(old)).unwrap();
        assert_eq!(&*old.reference.repository, "acme/app");
        assert!(old.is_at("https://github.com/Acme/app/pull/3/files"));
        assert!(!old.is_at("https://github.com/acme/app/pull/4") && !old.is_at("https://git.example/acme/app/pull/3"));
    }

    #[test]
    fn addresses_say_which_pull_request_they_lead_to() {
        let parse = |url| Address::parse(url).map(|address| (address.host, address.repository, address.number));
        assert_eq!(parse("https://github.com/acme/app/pull/12"), Some(("github.com", "acme/app", 12)));
        assert_eq!(parse("https://github.com/acme/app/pull/12/files#r1"), Some(("github.com", "acme/app", 12)));
        assert_eq!(parse("https://git.example/a/b/c/-/merge_requests/4"), Some(("git.example", "a/b/c", 4)));
        assert_eq!(parse("https://github.com/acme/app/issues/12"), None);
        assert_eq!(parse("https://github.com/acme/app/pull/new"), None);
        assert_eq!(parse("https://github.com/acme/app/pull/12x"), None);
        assert_eq!(parse("src/pull/12"), None);
    }

    #[test]
    fn a_link_opens_through_the_project_that_can_read_it() {
        let project = |id: &str, key: &str| -> Arc<Project> {
            let project = json!({ "id": id, "title": id, "repositoryIdentity": { "canonicalKey": key } });
            Arc::new(serde_json::from_str(&project.to_string()).unwrap())
        };
        let projects = [project("a", "github.com/acme/app"), project("b", "github.com/acme/web")];
        let reads = |url: &str, from: Option<&str>| {
            let target = Target::in_link(url, &projects, from.map(Id::from).as_ref())?;
            Some(target.reference.project_id.to_string())
        };
        assert_eq!(reads("https://github.com/acme/web/pull/1", Some("a")).as_deref(), Some("b"), "its own project");
        assert_eq!(reads("https://github.com/Acme/App/pull/1", None).as_deref(), Some("a"));
        assert_eq!(reads("https://github.com/else/where/pull/1", Some("b")).as_deref(), Some("b"), "the same host");
        assert_eq!(reads("https://gitlab.com/a/b/-/merge_requests/1", None), None);
    }

    #[test]
    fn lists_to_choose_from_are_read() {
        let part = Part::Reviewers { query: Some("gr".into()) };
        let reference = Reference { project_id: "p".into(), host: None, repository: "acme/app".into(), number: 1 };
        assert_eq!(part.request(&reference).1["query"], "gr");
        let raw = json!({ "candidates": [{ "login": "grace", "name": "Grace", "avatarUrl": null, "id": "7",
            "kind": "team", "isRequested": true }], "truncated": true });
        let Content::Reviewers { list, .. } = part.read(&raw.to_string()).unwrap() else { panic!("not reviewers") };
        assert!(list.is_truncated && list.candidates[0].is_requested);
        assert_eq!(list.candidates[0].kind, model::ReviewerKind::Team);
        let Content::Breakdown(None) = Part::Breakdown.read("null").unwrap() else { panic!("a breakdown") };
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
