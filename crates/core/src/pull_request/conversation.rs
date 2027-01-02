//! Turns what people wrote about a pull request into the lists that the panel shows.

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{
    diff::Place,
    model::{Activity, Actor, Comment, CommentKind, Commit, Detail, Replies, ReviewThread, Verdict},
};
use crate::{model::PullRequestState, time::Ts};

/// Which comments show. Bots and what is settled only do when asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default)]
pub struct Filter {
    pub bots: bool,
    /// Conversations that are resolved, and reviews that were dismissed.
    pub resolved: bool,
}

/// A comment, or a conversation with everything in it.
#[derive(Clone, Debug, PartialEq)]
pub enum Item {
    Comment(Arc<Comment>),
    Thread(Arc<Conversation>),
}

/// A conversation about a line or a file.
#[derive(Clone, Debug, PartialEq)]
pub struct Conversation {
    pub thread: ReviewThread,
    pub root: Comment,
    pub replies: Vec<Comment>,
    /// How many replies did not come along.
    pub missing: usize,
}

impl Item {
    pub fn id(&self) -> &Arc<str> {
        match self {
            Self::Comment(comment) => &comment.id,
            Self::Thread(conversation) => &conversation.thread.id,
        }
    }

    pub fn at(&self) -> Ts {
        self.first().created_at
    }

    fn first(&self) -> &Comment {
        match self {
            Self::Comment(comment) => comment,
            Self::Thread(conversation) => &conversation.root,
        }
    }

    pub fn comments(&self) -> impl Iterator<Item = &Comment> {
        let replies: &[Comment] = match self {
            Self::Comment(_) => &[],
            Self::Thread(conversation) => &conversation.replies,
        };
        std::iter::once(self.first()).chain(replies)
    }

    fn shows(&self, filter: Filter) -> bool {
        let is_settled = matches!(self, Self::Thread(conversation) if conversation.thread.is_resolved);
        // Someone's answer to a bot keeps what the bot said.
        (filter.resolved || !is_settled) && self.comments().any(|comment| shows(comment, filter))
    }
}

impl Conversation {
    /// The line it is about, if the host still knows it.
    pub fn place(&self) -> Option<Place> {
        let thread = &self.thread;
        Some(Place { side: thread.side, line: thread.line? })
    }
}

fn shows(comment: &Comment, filter: Filter) -> bool {
    let verdict = Judged::of(comment.review_state.as_deref());
    (filter.resolved || verdict != Judged::Dismissed)
        && (filter.bots || !comment.is_by_bot() || matches!(verdict, Judged::Approved | Judged::ChangesRequested))
}

/// What a review said, which every host writes another way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Judged {
    Approved,
    ChangesRequested,
    Dismissed,
    Commented,
    Nothing,
}

impl Judged {
    pub fn of(state: Option<&str>) -> Self {
        match &*state.unwrap_or_default().trim().to_lowercase().replace('_', "-") {
            "approved" => Self::Approved,
            "changes-requested" => Self::ChangesRequested,
            "dismissed" => Self::Dismissed,
            "commented" => Self::Commented,
            _ => Self::Nothing,
        }
    }

    /// "approved these changes", after the name of who did.
    pub fn sentence(self) -> Option<&'static str> {
        match self {
            Self::Approved => Some("approved these changes"),
            Self::ChangesRequested => Some("requested changes"),
            Self::Dismissed => Some("had a review dismissed"),
            Self::Commented | Self::Nothing => None,
        }
    }
}

/// The text of a comment, unless it only holds marks that a bot left for itself.
pub fn visible_body(body: &str) -> Option<&str> {
    if without_marks(body).trim().is_empty() {
        return None;
    }
    // Four spaces at the start are an indented code block, so they stay.
    let start = body.len() - body.trim_start().len();
    let line = body[..start].rfind('\n').map_or(0, |end| end + 1);
    Some(body[line..].trim_end())
}

/// Leaves out HTML comments.
pub(super) fn without_marks(body: &str) -> String {
    let mut text = String::with_capacity(body.len());
    let mut rest = body;
    while let Some(start) = rest.find("<!--") {
        let Some(length) = rest[start..].find("-->") else { break };
        text.push_str(&rest[..start]);
        rest = &rest[start + length + 3..];
    }
    text + rest
}

/// Everything people said, the oldest first.
pub fn items(activity: &Activity) -> Vec<Item> {
    let mut claimed = rustc_hash::FxHashSet::default();
    let threads = activity.review_threads.iter().chain(&activity.overview_threads);
    let mut items: Vec<Item> = threads
        .filter_map(|thread| {
            claimed.extend(thread.comments.iter().map(|comment| comment.id.clone()));
            conversation(thread, &activity.comments).map(|conversation| Item::Thread(conversation.into()))
        })
        .collect();
    let loose = activity.comments.iter().filter(|comment| !claimed.contains(&comment.id));
    items.extend(loose.map(|comment| Item::Comment(comment.clone().into())));
    items.sort_by_key(Item::at);
    items
}

fn conversation(thread: &ReviewThread, known: &[Comment]) -> Option<Conversation> {
    // The list of all comments knows more about each, such as what the user may do with it.
    let whole = |comment: &Comment| {
        let known = known.iter().find(|other| other.id == comment.id);
        known.cloned().unwrap_or_else(|| Comment {
            kind: CommentKind::Line,
            path: thread.path.clone(),
            ..comment.clone()
        })
    };
    let mut comments: Vec<Comment> = thread.comments.iter().map(whole).collect();
    comments.sort_by_key(|comment| comment.created_at);
    let missing = thread.comment_count.unwrap_or_default().saturating_sub(comments.len());
    let mut comments = comments.into_iter();
    Some(Conversation { thread: thread.clone(), root: comments.next()?, replies: comments.collect(), missing })
}

/// Those that the filter lets through.
pub fn filtered(items: &[Item], filter: Filter) -> Vec<Item> {
    items.iter().filter(|item| item.shows(filter)).cloned().collect()
}

impl Activity {
    /// Puts replies that were loaded later with their conversation.
    pub fn with_replies(&self, thread: &str, page: &Replies) -> Self {
        let mut all = self.clone();
        let threads = all.review_threads.iter_mut().chain(&mut all.overview_threads);
        for thread in threads.filter(|known| *known.id == *thread) {
            let is_new = |comment: &&Comment| thread.comments.iter().all(|known| known.id != comment.id);
            let new: Vec<Comment> = page.comments.iter().filter(is_new).cloned().collect();
            thread.comments.extend(new);
            thread.next_comments_cursor = page.next_cursor.clone();
            if page.next_cursor.is_none() {
                // The host counts comments that it hides, too.
                thread.comment_count = Some(thread.comments.len());
            }
        }
        all
    }
}

/// Where someone's review stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub actor: Option<Actor>,
    /// `None` for those who were asked and did not answer yet.
    pub verdict: Option<Verdict>,
    /// Whether there are commits that the review did not see.
    pub is_outdated: bool,
}

/// What everyone who reviewed it said last.
pub fn outcomes(activity: &Activity) -> Vec<Outcome> {
    let newest = activity.commits.iter().map(|commit| commit.committed_date).max();
    let mut judged: Vec<(&Comment, Judged)> = Vec::new();
    let mut commented: Vec<&Comment> = Vec::new();
    let is_same = |one: &Comment, other: &Comment| match (&one.author, &other.author) {
        (Some(one), Some(other)) => one.is(&other.login),
        _ => false,
    };
    let mut reviews: Vec<&Comment> =
        activity.comments.iter().filter(|comment| comment.kind == CommentKind::Review).collect();
    reviews.sort_by_key(|review| review.created_at);
    for review in reviews {
        match Judged::of(review.review_state.as_deref()) {
            Judged::Nothing => {}
            Judged::Commented => match commented.iter_mut().find(|known| is_same(known, review)) {
                Some(known) => *known = review,
                None => commented.push(review),
            },
            verdict => match judged.iter_mut().find(|(known, _)| is_same(known, review)) {
                Some(known) => *known = (review, verdict),
                None => judged.push((review, verdict)),
            },
        }
    }
    let mut outcomes: Vec<Outcome> = Vec::new();
    for (review, verdict) in &judged {
        let verdict = match verdict {
            Judged::Approved => Verdict::Approve,
            Judged::ChangesRequested => Verdict::RequestChanges,
            _ => continue,
        };
        let is_outdated = match review.approval_confirmed {
            Some(true) => false,
            Some(false) => continue,
            None => newest.is_some_and(|newest| review.created_at < newest),
        };
        outcomes.push(Outcome { actor: review.author.clone(), verdict: Some(verdict), is_outdated });
    }
    for approver in activity.current_approvers.iter().flatten() {
        let outcome = Outcome { actor: Some(approver.clone()), verdict: Some(Verdict::Approve), is_outdated: false };
        let is_theirs = |known: &Outcome| known.actor.as_ref().is_some_and(|actor| actor.is(&approver.login));
        match outcomes.iter_mut().find(|known| is_theirs(known)) {
            Some(known) => *known = outcome,
            None => outcomes.push(outcome),
        }
    }
    for review in commented {
        let has_verdict = judged.iter().any(|(known, _)| is_same(known, review))
            || outcomes.iter().any(|known| match (&known.actor, &review.author) {
                (Some(one), Some(other)) => one.is(&other.login),
                _ => false,
            });
        if !has_verdict {
            let verdict = Some(Verdict::Comment);
            outcomes.push(Outcome { actor: review.author.clone(), verdict, is_outdated: false });
        }
    }
    outcomes
}

/// Everyone who reviewed it or was asked to.
pub fn reviewers(detail: &Detail, outcomes: &[Outcome]) -> Vec<Outcome> {
    let mut all = outcomes.to_vec();
    for asked in &detail.reviewers {
        if !all.iter().any(|known| known.actor.as_ref().is_some_and(|actor| actor.is(&asked.login))) {
            all.push(Outcome { actor: Some(asked.clone()), verdict: None, is_outdated: false });
        }
    }
    all
}

/// Something that happened to the pull request.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Opened {
        by: Option<Actor>,
        at: Ts,
    },
    Commit(Arc<Commit>),
    /// A review that decided something.
    Review(Arc<Comment>, Judged),
    Thread(Arc<Conversation>),
    /// Comments that nothing else came between.
    Comments(Vec<Arc<Comment>>),
    Merged(Ts),
    Closed(Ts),
}

impl Event {
    pub fn at(&self) -> Ts {
        match self {
            Self::Opened { at, .. } | Self::Merged(at) | Self::Closed(at) => *at,
            Self::Commit(commit) => commit.committed_date,
            Self::Review(comment, _) => comment.created_at,
            Self::Thread(conversation) => conversation.root.created_at,
            Self::Comments(comments) => comments.first().map_or(Ts(0), |comment| comment.created_at),
        }
    }

    /// Tells it from all others.
    pub fn id(&self) -> Arc<str> {
        match self {
            Self::Opened { .. } => "opened".into(),
            Self::Commit(commit) => commit.oid.clone(),
            Self::Review(comment, _) => comment.id.clone(),
            Self::Thread(conversation) => conversation.thread.id.clone(),
            Self::Comments(comments) => comments.first().map_or_else(|| "".into(), |comment| comment.id.clone()),
            Self::Merged(_) => "merged".into(),
            Self::Closed(_) => "closed".into(),
        }
    }
}

/// Everything that happened, in the order it is shown.
pub fn timeline(detail: &Detail, activity: &Activity, newest_first: bool) -> Vec<Event> {
    let mut events = vec![Event::Opened { by: detail.author.clone(), at: detail.created_at }];
    events.extend(activity.commits.iter().map(|commit| Event::Commit(commit.clone().into())));
    events.extend(items(activity).into_iter().map(|item| match item {
        Item::Thread(conversation) => Event::Thread(conversation),
        Item::Comment(comment) => match Judged::of(comment.review_state.as_deref()) {
            Judged::Commented | Judged::Nothing => Event::Comments(vec![comment]),
            judged => Event::Review(comment, judged),
        },
    }));
    match (detail.state, detail.merged_at, detail.closed_at) {
        (_, Some(at), _) => events.push(Event::Merged(at)),
        (PullRequestState::Closed, _, Some(at)) => events.push(Event::Closed(at)),
        _ => {}
    }
    events.sort_by_key(Event::at);
    if newest_first {
        events.reverse();
    }
    let mut grouped: Vec<Event> = Vec::with_capacity(events.len());
    for event in events {
        match (grouped.last_mut(), event) {
            (Some(Event::Comments(group)), Event::Comments(more)) => group.extend(more),
            (_, event) => grouped.push(event),
        }
    }
    grouped
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::super::model::tests::{activity, comment, detail};
    use super::*;

    fn with(mut value: Value, changes: Value) -> Value {
        for (key, change) in changes.as_object().unwrap() {
            value[key] = change.clone();
        }
        value
    }

    fn review(id: &str, login: &str, state: &str, day: u32) -> Value {
        with(comment(id, login, "", day), json!({ "kind": "review", "reviewState": state }))
    }

    fn commit(oid: &str, day: u32) -> Value {
        json!({ "oid": oid, "messageHeadline": "Work", "committedDate": format!("2026-01-{day:02}T00:00:00Z") })
    }

    fn ids(items: &[Item]) -> Vec<&str> {
        items.iter().map(|item| &**item.id()).collect()
    }

    /// One comment before a conversation about a line, and one after it.
    fn talk() -> Activity {
        activity(json!({
            "comments": [
                comment("1", "ada", "First", 1),
                with(comment("2", "linter-bot", "Typo", 2), json!({ "kind": "review-comment", "canEdit": true })),
                comment("4", "ci-bot", "Built", 4),
            ],
            "commentCount": 3, "commentsTruncated": false,
            "reviewThreads": [{
                "id": "t", "path": "a.rs", "line": 3, "side": "right", "isResolved": false, "isOutdated": false,
                "commentCount": 4,
                "comments": [comment("3", "ada", "Fixed", 3), comment("2", "linter-bot", "Typo", 2)],
            }],
            "commits": [commit("c", 2)],
        }))
    }

    #[test]
    fn a_conversation_stands_where_it_began() {
        let items = items(&talk());
        assert_eq!(ids(&items), ["1", "t", "4"]);
        let Item::Thread(conversation) = &items[1] else { panic!("expected a conversation") };
        assert_eq!((&*conversation.root.id, conversation.replies.len(), conversation.missing), ("2", 1, 2));
        assert_eq!(conversation.root.can_edit, Some(true), "from the list of all comments");
        assert_eq!(conversation.replies[0].path.as_deref(), Some("a.rs"));
        assert_eq!(conversation.place(), Some(Place { side: super::super::model::Side::Right, line: 3 }));
    }

    #[test]
    fn bots_only_show_when_someone_answered_them() {
        let all = items(&talk());
        assert_eq!(ids(&filtered(&all, Filter::default())), ["1", "t"]);
        assert_eq!(ids(&filtered(&all, Filter { bots: true, resolved: false })), ["1", "t", "4"]);
        let mut settled = talk();
        settled.review_threads[0].is_resolved = true;
        let all = items(&settled);
        assert_eq!(ids(&filtered(&all, Filter::default())), ["1"]);
        assert_eq!(ids(&filtered(&all, Filter { bots: false, resolved: true })), ["1", "t"]);
        let reviews = activity(json!({ "comments": [
            review("5", "review-bot", "APPROVED", 1), review("6", "ada", "DISMISSED", 2)
        ] }));
        assert_eq!(ids(&filtered(&items(&reviews), Filter::default())), ["5"]);
    }

    #[test]
    fn missing_replies_join_their_conversation() {
        let page = json!({ "comments": [comment("3", "ada", "Fixed", 3), comment("5", "ada", "Done", 5)] });
        let page: Replies = serde_json::from_value(page).unwrap();
        let items = items(&talk().with_replies("t", &page));
        let Item::Thread(conversation) = &items[1] else { panic!("expected a conversation") };
        assert_eq!((conversation.replies.len(), conversation.missing), (2, 0));
    }

    #[test]
    fn only_the_last_verdict_of_everyone_counts() {
        let activity = activity(json!({
            "comments": [
                review("1", "ada", "CHANGES_REQUESTED", 1),
                review("2", "Ada", "approved", 4),
                review("3", "grace", "APPROVED", 2),
                review("4", "grace", "COMMENTED", 5),
                review("5", "alan", "COMMENTED", 5),
                review("6", "edsger", "DISMISSED", 5),
            ],
            "commits": [commit("c", 3)],
        }));
        let outcomes = outcomes(&activity);
        let all: Vec<_> = outcomes
            .iter()
            .map(|outcome| (&*outcome.actor.as_ref().unwrap().login, outcome.verdict.unwrap(), outcome.is_outdated))
            .collect();
        assert_eq!(
            all,
            [("Ada", Verdict::Approve, false), ("grace", Verdict::Approve, true), ("alan", Verdict::Comment, false)]
        );
        let detail = detail(json!({ "reviewers": [{ "login": "ADA" }, { "login": "barbara" }] }));
        let reviewers = reviewers(&detail, &outcomes);
        assert_eq!((reviewers.len(), reviewers[3].verdict), (4, None));
    }

    #[test]
    fn the_host_knows_better_whose_approval_counts() {
        let old = with(review("1", "ada", "APPROVED", 1), json!({ "approvalConfirmed": false }));
        let activity = activity(json!({ "comments": [old], "currentApprovers": [{ "login": "grace" }] }));
        let outcomes = outcomes(&activity);
        assert_eq!(outcomes.len(), 1);
        assert!(outcomes[0].actor.as_ref().unwrap().is("Grace"));
    }

    #[test]
    fn the_timeline_keeps_comments_together() {
        let detail = detail(
            json!({ "state": "merged", "mergedAt": "2026-01-09T00:00:00Z", "closedAt": "2026-01-09T00:00:00Z" }),
        );
        let activity = activity(json!({
            "comments": [
                comment("1", "ada", "a", 2), comment("2", "ada", "b", 3), review("3", "ada", "APPROVED", 5),
                comment("4", "ada", "c", 6),
            ],
            "commits": [commit("c", 4)],
        }));
        let ids = |newest_first| -> Vec<String> {
            timeline(&detail, &activity, newest_first).iter().map(|event| event.id().to_string()).collect()
        };
        assert_eq!(ids(false), ["opened", "1", "c", "3", "4", "merged"]);
        assert_eq!(ids(true), ["merged", "4", "3", "c", "2", "opened"]);
    }

    #[test]
    fn marks_of_bots_are_not_shown() {
        assert_eq!(visible_body("<!-- state: 1 -->\n"), None);
        assert_eq!(visible_body("\n\n    code\n"), Some("    code"));
        assert_eq!(visible_body("<!-- a -->\nHello\n"), Some("<!-- a -->\nHello"));
        assert_eq!(without_marks("a<!-- b -->c<!-- d"), "ac<!-- d");
    }
}
