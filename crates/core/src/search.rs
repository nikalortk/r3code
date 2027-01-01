//! Finds threads by what they are called, where they are, and what was written in them.
//!
//! The server reads the messages. Everything else is known here, so it is found with every key.

use std::{
    cmp::{Ordering, Reverse},
    ops::Range,
    sync::{Arc, LazyLock},
};

use regex_lite::Regex;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::Deserialize;

use crate::{
    groups::Listed,
    model::{Author, Id, PullRequest, ThreadShell, nullable},
    sidebar::Sidebar,
    time::Ts,
};

mod text;

use text::{Folded, Token, WHOLE_WORD, Words, is_long};

/// More results than anyone reads, such as for the name of a large project.
const MOST_TITLES: usize = 50;
/// A thread with many pull requests would match almost any word.
const SEARCHED_PULL_REQUEST_TITLES: usize = 3;
/// Parts of ids and links count from this length on.
const LEAST_REFERENCE: usize = 8;
/// The server reads no longer queries, counted like JavaScript does.
const LONGEST_QUERY: usize = 200;
/// Whole words that are together, just as they were typed.
const PHRASE: f64 = 1.25;
/// At least the beginnings of words.
const WORD_STARTS: f64 = 0.8;
/// A title that is the whole query.
const WHOLE_NAME: f64 = 1.5;
/// Use counts half as much after this time.
const HALF_LIFE: f64 = 14. * 24. * 60. * 60. * 1000.;
/// Use only reorders what matches about equally well.
const MOST_USE: f64 = 2.5;

/// What the server should find in messages.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MessageQuery {
    pub text: Arc<str>,
    /// Looks only in these projects, if there are any.
    pub projects: Option<Vec<Id>>,
}

impl MessageQuery {
    /// `None` if the query is too short to find anything but noise.
    pub fn new(typed: &str, projects: Option<Vec<Id>>) -> Option<Self> {
        let typed = typed.trim();
        if !Words::new(typed).tokens.iter().any(|token| is_long(&token.letters)) {
            return None;
        }
        let mut length = 0;
        let text: String = typed.chars().take_while(|c| (length += c.len_utf16(), length <= LONGEST_QUERY).1).collect();
        Some(Self { text: text.trim_end().into(), projects })
    }
}

/// The best message of a thread, as the server found it.
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MessageMatch {
    pub thread_id: Id,
    #[serde(default, rename = "source")]
    pub author: Author,
    #[serde(default, deserialize_with = "nullable")]
    pub snippet: Arc<str>,
    #[serde(default)]
    pub message_created_at: Option<Ts>,
    /// How well it matches. Older servers don't say.
    #[serde(default)]
    pub quality: Option<f64>,
    /// How many messages of the thread match.
    #[serde(default)]
    pub hits: Option<u32>,
}

impl MessageMatch {
    fn quality(&self) -> f64 {
        self.quality.unwrap_or(WHOLE_WORD)
    }

    fn tier(&self) -> u8 {
        u8::from(self.quality() >= PHRASE) + u8::from(self.quality() >= WORD_STARTS)
    }
}

/// What the server found for a query, the best first. It keeps its order while it shows.
#[derive(Debug, Default)]
pub struct Messages {
    query: Arc<str>,
    matches: Vec<MessageMatch>,
    /// Says more than the name of a project, so it goes above threads that only have that.
    lead: Option<Id>,
}

impl Messages {
    /// `open` is the thread that the user already has. With `is_settled`, the user already chooses
    /// among the results, so none of them goes above others.
    pub fn new(
        query: Arc<str>,
        mut matches: Vec<MessageMatch>,
        index: &Index,
        open: Option<&Id>,
        is_settled: bool,
        now: Ts,
    ) -> Self {
        matches.retain(|found| index.subject(&found.thread_id).is_some());
        let weight = |found: &MessageMatch| {
            let hits = 1. + f64::from(1 + found.hits.unwrap_or(1)).log2();
            let by_user = if found.author == Author::User { 1.35 } else { 1. };
            index.subject(&found.thread_id).map_or(0., |subject| hits * subject.usage(now).min(MOST_USE) * by_user)
        };
        matches.sort_by(|a, b| {
            b.tier()
                .cmp(&a.tier())
                .then_with(|| b.quality().total_cmp(&a.quality()))
                .then_with(|| weight(b).total_cmp(&weight(a)))
                .then_with(|| b.message_created_at.cmp(&a.message_created_at))
        });
        let typed = Query::new(&query);
        let can_lead = |found: &&MessageMatch| {
            found.quality() >= WORD_STARTS
                && open != Some(&found.thread_id)
                && index.subject(&found.thread_id).is_some_and(|subject| subject.rank(&typed, false, now).is_none())
        };
        let lead = matches.iter().find(can_lead).filter(|_| !is_settled).map(|found| found.thread_id.clone());
        Self { query, matches, lead }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    /// Whether these results can stand in until there are some for what is typed now.
    pub fn resemble(&self, typed: &str) -> bool {
        let (before, now) = (Words::new(&self.query).text(), Words::new(typed).text());
        !before.is_empty() && !now.is_empty() && (before.starts_with(&now) || now.starts_with(&before))
    }
}

/// A part of a message that says why a thread was found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Excerpt {
    pub author: Author,
    pub text: Arc<str>,
    /// Where the words of the query are.
    pub marks: Vec<Range<usize>>,
}

/// A thread that fits the query.
#[derive(Clone, Debug)]
pub struct Found {
    pub thread: Arc<ThreadShell>,
    /// The pull request that the query names.
    pub pull_request: Option<PullRequest>,
    /// Only if nothing else about the thread fits.
    pub excerpt: Option<Excerpt>,
}

/// The listed threads, read so that every key only has to compare letters.
#[derive(Debug, Default)]
pub struct Index {
    /// Ties stay in this order, which is the sidebar's.
    subjects: Vec<Subject>,
    places: FxHashMap<Id, usize>,
}

impl Index {
    /// Only reads threads that changed since `before`.
    pub fn new(listed: &Listed, sections: &Sidebar, before: Self) -> Self {
        let mut before: FxHashMap<Id, Subject> =
            before.subjects.into_iter().map(|subject| (subject.thread.id.clone(), subject)).collect();
        let Sidebar { cards, working, snoozed, settled } = sections;
        let has_environments = listed.sources.len() > 1;
        let threads = cards.iter().chain(working).chain(snoozed).chain(settled);
        let subjects: Vec<_> = threads
            .map(|thread| {
                let project = thread.project_id.as_ref().and_then(|project| listed.all.project(project));
                let group = project.and_then(|project| Some((listed.group_of(project)?, project)));
                let project = match group {
                    Some((group, project)) => (!group.is_scratch()).then(|| group.name_of(project)),
                    None => project.map(|project| project.title.clone()),
                };
                let environment = listed.source(&thread.environment).filter(|_| has_environments);
                let environment = environment.map(|source| source.environment.label.clone());
                let known = before.remove(&thread.id).filter(|subject| {
                    Arc::ptr_eq(&subject.thread, thread)
                        && subject.project == project
                        && subject.environment == environment
                });
                known.unwrap_or_else(|| Subject::new(thread.clone(), project, environment))
            })
            .collect();
        let places = subjects.iter().enumerate().map(|(place, subject)| (subject.thread.id.clone(), place)).collect();
        Self { subjects, places }
    }

    fn subject(&self, thread: &str) -> Option<&Subject> {
        self.places.get(thread).map(|place| &self.subjects[*place])
    }

    /// The threads that fit, the best first. Those whose messages fit come last, except for the
    /// one that leads.
    pub fn search(&self, typed: &str, messages: Option<&Messages>, now: Ts) -> Vec<Found> {
        let query = Query::new(typed);
        if query.text.is_empty() {
            return Vec::new();
        }
        let rank = |has_typos| -> Vec<(&Subject, Rank)> {
            let ranked = self.subjects.iter().map(|subject| (subject, subject.rank(&query, has_typos, now)));
            ranked.filter_map(|(subject, rank)| Some((subject, rank?))).collect()
        };
        let mut ranked = rank(false);
        // Words that only resemble the typed ones would be noise next to the right ones.
        if !ranked.iter().any(|(_, rank)| rank.is_strong) {
            ranked = rank(true);
        }
        ranked.sort_by(|(_, a), (_, b)| b.cmp_with(a));
        ranked.truncate(MOST_TITLES);

        let listed: FxHashSet<&Id> = ranked.iter().map(|(subject, _)| &subject.thread.id).collect();
        let mut rows: Vec<_> = ranked
            .iter()
            .map(|(subject, _)| Found {
                thread: subject.thread.clone(),
                pull_request: subject.named_pull_request(&query).cloned(),
                excerpt: None,
            })
            .collect();
        let Some(messages) = messages else { return rows };
        let excerpt = |found: &MessageMatch| Excerpt {
            author: found.author,
            marks: text::marks(&found.snippet, &messages.query),
            text: found.snippet.clone(),
        };
        for found in messages.matches.iter().filter(|found| !listed.contains(&found.thread_id)) {
            let Some(subject) = self.subject(&found.thread_id) else { continue };
            rows.push(Found { thread: subject.thread.clone(), pull_request: None, excerpt: Some(excerpt(found)) });
        }
        // Until the results are for what is typed now, it could be another one a moment later.
        if let Some(lead) = messages.lead.as_ref().filter(|_| *messages.query == *typed.trim())
            && let Some(to) = ranked.iter().position(|(subject, rank)| rank.is_place && subject.thread.id != *lead)
            && let Some(from) = rows.iter().position(|row| row.thread.id == *lead)
            && from > to
        {
            let mut row = rows.remove(from);
            row.excerpt = messages.matches.iter().find(|found| found.thread_id == *lead).map(excerpt);
            rows.insert(to, row);
        }
        rows
    }
}

/// Text that a thread can be found by.
#[derive(Debug)]
struct Field {
    part: Part,
    weight: f64,
    text: Folded,
}

/// What a text is about. What a query looks for must be in one of these, besides where the thread is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    Title,
    /// Its number, and its title.
    PullRequest(usize),
    Branch,
    Project,
    Environment,
}

impl Part {
    /// Where a thread is says nothing about the thread itself.
    fn is_place(self) -> bool {
        matches!(self, Self::Project | Self::Environment)
    }
}

/// A pull request or an issue that a thread is linked to.
#[derive(Debug)]
struct Item {
    /// `None` for an issue.
    pull_request: Option<PullRequest>,
    /// Its number, or a key such as "eng-12".
    key: String,
    /// Other names of it, such as its link. They are in lower case.
    references: Vec<String>,
}

#[derive(Debug)]
struct Subject {
    thread: Arc<ThreadShell>,
    project: Option<Arc<str>>,
    environment: Option<Arc<str>>,
    /// The title comes first.
    fields: Vec<Field>,
    items: Vec<Item>,
}

/// How well a thread fits.
#[derive(Clone, Copy, Debug)]
struct Rank {
    /// From 0.3, which is inside of a word, to 1.5, which is the whole title.
    quality: f64,
    usage: f64,
    /// The query names a pull request or an issue of the thread.
    is_linked: bool,
    /// All that was typed are whole words.
    is_whole: bool,
    /// All that was typed begins a word.
    is_strong: bool,
    /// Only the name of the project or the environment fits.
    is_place: bool,
    is_settled: bool,
}

impl Rank {
    fn class(&self) -> u8 {
        match self.quality {
            quality if quality >= WHOLE_NAME => 3,
            quality if quality >= 0.7 => 2,
            quality if quality >= 0.4 => 1,
            _ => 0,
        }
    }

    fn cmp_with(&self, other: &Self) -> Ordering {
        let score = |rank: &Self| rank.quality * rank.usage.min(MOST_USE);
        let coarse = |rank: &Self| (rank.is_linked, rank.class(), rank.is_whole);
        coarse(self)
            .cmp(&coarse(other))
            .then_with(|| score(self).total_cmp(&score(other)))
            .then_with(|| other.is_settled.cmp(&self.is_settled))
            .then_with(|| self.usage.total_cmp(&other.usage))
    }
}

impl Subject {
    fn new(thread: Arc<ThreadShell>, project: Option<Arc<str>>, environment: Option<Arc<str>>) -> Self {
        let mut fields = Vec::new();
        let mut add = |part, weight, text: &str| {
            if !text.is_empty() {
                fields.push(Field { part, weight, text: Folded::new(text) });
            }
        };
        add(Part::Title, 1., &thread.title);
        let mut items = Vec::new();
        for (index, Link { pull_request, title, other_url }) in links(&thread).into_iter().enumerate() {
            add(Part::PullRequest(index), 1., &format!("#{}", pull_request.number));
            add(Part::PullRequest(index), 0.5, title);
            let repository = pull_request.repository.as_ref();
            let name = repository.map(|repository| format!("{repository}#{}", pull_request.number));
            let urls = pull_request.url.iter().chain(other_url).map(|url| url.to_lowercase());
            items.push(Item {
                key: pull_request.number.to_string(),
                references: name.map(|name| name.to_lowercase()).into_iter().chain(urls).collect(),
                pull_request: Some(pull_request.clone()),
            });
        }
        for issue in thread.issues.iter().flatten() {
            let name = issue.display_key.starts_with('#').then(|| format!("{}{}", issue.scope, issue.display_key));
            let references = name.iter().map(String::as_str).chain([&*issue.url]).map(str::to_lowercase).collect();
            let key = issue.display_key.trim_start_matches('#').to_lowercase();
            items.push(Item { pull_request: None, key, references });
        }
        add(Part::Branch, 0.6, thread.branch.as_deref().map(without_prefix).unwrap_or_default());
        add(Part::Project, 0.25, project.as_deref().unwrap_or_default());
        add(Part::Environment, 0.25, environment.as_deref().unwrap_or_default());
        Self { thread, project, environment, fields, items }
    }

    /// How much the user had to do with the thread lately: 1 for nothing at all.
    fn usage(&self, now: Ts) -> f64 {
        let thread = &self.thread;
        let decay = |at: f64| (-(now.0 as f64 - at).max(0.) / HALF_LIFE).exp2();
        // Something else started the thread, and the user never looked.
        if thread.latest_user_message_at.is_some()
            && thread.latest_user_authored_message_at.is_none()
            && thread.opens.is_none()
        {
            return 0.65;
        }
        let active = thread.latest_user_authored_message_at.unwrap_or(thread.created_at);
        let opens = thread.opens.as_ref();
        let opens = opens.map_or(0., |opens| opens.score * decay(opens.scored_at.unwrap_or(opens.opened_at)));
        let pinned = if thread.pinned_at.is_some() { 0.15 } else { 0. };
        let settled = if thread.is_settled() { 0.15 } else { 0. };
        1. + decay(active.0 as f64) + 0.5 * (1. + opens.max(0.)).log2() + pinned - settled
    }

    fn named_pull_request(&self, query: &Query) -> Option<&PullRequest> {
        let name = query.name.as_ref()?;
        self.items.iter().filter(|item| name.is(item)).find_map(|item| item.pull_request.as_ref())
    }

    fn rank(&self, query: &Query, has_typos: bool, now: Ts) -> Option<Rank> {
        let is_linked = query.name.as_ref().is_some_and(|name| self.items.iter().any(|item| name.is(item)));
        let (quality, is_whole, is_strong, is_place) = if is_linked {
            (WHOLE_NAME, true, true, false)
        } else if let Some(fit) = self.fit(&query.words, has_typos) {
            (fit.quality, fit.is_whole, fit.is_strong, fit.is_place)
        } else if query.refers_to(self) {
            (0.6, false, true, false)
        } else {
            return None;
        };
        let (usage, is_settled) = (self.usage(now), self.thread.is_settled());
        Some(Rank { quality, usage, is_linked, is_whole, is_strong, is_place, is_settled })
    }

    fn fit(&self, words: &Words, has_typos: bool) -> Option<Fit> {
        if words.is_exact { self.fit_exactly(words) } else { self.fit_words(words, has_typos) }
    }

    /// Every word has to be somewhere.
    fn fit_words(&self, words: &Words, has_typos: bool) -> Option<Fit> {
        if words.tokens.is_empty() {
            return None;
        }
        let (mut total, mut count) = (0., 0.);
        let mut fit = Fit { quality: 0., is_whole: true, is_strong: true, is_place: true };
        let mut is_in_title = false;
        for token in &words.tokens {
            let mut best = 0_f64;
            let (mut is_start, mut is_about_thread) = (false, false);
            for field in &self.fields {
                if is_start && best >= field.weight {
                    continue;
                }
                let is_title = field.part == Part::Title;
                let score = token.score(&field.text, is_title, has_typos);
                if score == 0. {
                    continue;
                }
                is_in_title |= is_title;
                if !field.part.is_place() {
                    is_about_thread = true;
                    is_start |= score >= 0.7;
                }
                best = best.max(score * field.weight);
            }
            let is_optional = words.is_optional(token);
            if best == 0. {
                if is_optional {
                    continue;
                }
                return None;
            }
            total += best;
            count += 1.;
            fit.is_strong &= is_start;
            if !is_optional {
                fit.is_place &= !is_about_thread;
                fit.is_whole &= !token.is_filler && token.letters.len() >= 3 && best >= WHOLE_WORD;
            }
        }
        if !is_in_title && words.tokens.len() > 1 && !self.is_explained(words, has_typos) {
            return None;
        }
        fit.quality = total / count;
        if let Some(title) = self.title() {
            let text = words.text();
            if title.is(&text) {
                fit.quality += WHOLE_NAME - WHOLE_WORD;
            } else if words.tokens.len() > 1 && title.has(&text) {
                fit.quality += PHRASE - WHOLE_WORD;
            }
        }
        Some(fit)
    }

    /// The words have to be together, just as they were typed.
    fn fit_exactly(&self, words: &Words) -> Option<Fit> {
        let holds = |field: &&Field| words.find_in(&field.text, 0).is_some();
        let mut best = 0_f64;
        let mut is_place = true;
        for field in self.fields.iter().filter(holds) {
            best = best.max(field.weight);
            is_place &= field.part.is_place();
        }
        if best == 0. {
            return None;
        }
        let title = self.title().and_then(|title| Some((words.find_in(title, 0)?, title.len())));
        let bonus = match title {
            Some((range, length)) if range == (0..length) => WHOLE_NAME - WHOLE_WORD,
            Some(_) if words.tokens.len() > 1 => PHRASE - WHOLE_WORD,
            _ => 0.,
        };
        Some(Fit { quality: best + bonus, is_whole: best >= WHOLE_WORD, is_strong: true, is_place })
    }

    fn title(&self) -> Option<&Folded> {
        self.fields.first().filter(|field| field.part == Part::Title).map(|field| &field.text)
    }

    /// Whether one thing about the thread has all the words, except those that say where it is. Words
    /// that are spread over several pull requests are there by accident.
    fn is_explained(&self, words: &Words, has_typos: bool) -> bool {
        let fits = |part: Part, token: &Token| {
            let mut fields = self.fields.iter().filter(|field| field.part == part);
            fields.any(|field| token.score(&field.text, false, has_typos) > 0.)
        };
        let has_all = |tokens: &[&Token]| {
            let mut parts = self.fields.iter().map(|field| field.part).filter(|part| *part != Part::Title);
            parts.any(|part| tokens.iter().all(|token| fits(part, token)))
        };
        let tokens: Vec<_> = words.tokens.iter().filter(|token| !words.is_optional(token)).collect();
        let is_elsewhere = |token: &&Token| !fits(Part::Project, token) && !fits(Part::Environment, token);
        let rest: Vec<_> = tokens.iter().copied().filter(is_elsewhere).collect();
        has_all(&tokens) || rest.len() < tokens.len() && has_all(&rest)
    }
}

/// How well a thread fits the words of a query.
struct Fit {
    quality: f64,
    is_whole: bool,
    is_strong: bool,
    is_place: bool,
}

/// A pull request of a thread.
struct Link<'a> {
    pull_request: &'a PullRequest,
    /// Empty if the thread can't be found by it.
    title: &'a str,
    /// Another link to the same one.
    other_url: Option<&'a Arc<str>>,
}

/// The newest come first. The one of the branch comes before them, unless it is one of them.
fn links(thread: &ThreadShell) -> Vec<Link<'_>> {
    let plain = |pull_request| Link { pull_request, title: "", other_url: None };
    let branch = thread.branch_pull_request.as_ref();
    let linked = thread.pull_requests.as_deref().unwrap_or_default();
    if linked.is_empty() {
        return branch.into_iter().chain(&thread.linked_pull_request).map(plain).collect();
    }
    let is_same = |branch: &PullRequest, other: &PullRequest| {
        let repository = |of: &PullRequest| of.repository.as_deref().map(str::to_lowercase);
        branch.number == other.number && repository(branch) == repository(other)
    };
    let mut shown: Vec<_> = linked.iter().filter(|pull_request| !pull_request.is_dismissed()).enumerate().collect();
    shown.sort_by_key(|(index, pull_request)| Reverse((pull_request.updated_at(), *index)));
    let shown = shown.into_iter().enumerate().map(|(index, (_, pull_request))| {
        let snapshot = pull_request.snapshot.as_ref().filter(|_| index < SEARCHED_PULL_REQUEST_TITLES);
        let title = snapshot.map_or("", |snapshot| &snapshot.title);
        let other_url = branch.filter(|branch| is_same(branch, pull_request)).and_then(|branch| branch.url.as_ref());
        Link { pull_request, title, other_url }
    });
    let first = branch.filter(|branch| !linked.iter().any(|linked| is_same(branch, linked)));
    first.map(plain).into_iter().chain(shown).collect()
}

/// The app itself puts most branches under "t3/", which says nothing.
fn without_prefix(branch: &str) -> &str {
    let inside = branch.strip_prefix("t3/").or_else(|| branch.strip_prefix("t3code/"));
    let flat = || branch.strip_prefix("t3-").filter(|id| id.len() == 8 && is_hex(id));
    inside.filter(|rest| !rest.is_empty() && !rest.starts_with(char::is_whitespace)).or_else(flat).unwrap_or(branch)
}

fn is_hex(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// What the user looks for.
#[derive(Debug)]
struct Query {
    /// All of it, without quotes around it.
    text: String,
    /// What to look for in texts.
    words: Words,
    /// Set if the query is the name of a pull request or an issue.
    name: Option<Name>,
}

impl Query {
    fn new(typed: &str) -> Self {
        let mut words = Words::new(typed);
        let text = words.text();
        // Texts have neither "pr" in front of numbers, nor the prefix of branches.
        let kinds = ["pull request", "pull", "pr"].iter().find_map(|kind| text.strip_prefix(kind));
        let number = kinds
            .map(str::trim_start)
            .filter(|rest| rest.strip_prefix('#').unwrap_or(rest).starts_with(|c: char| c.is_ascii_digit()));
        let rest = number.unwrap_or(&text);
        let rest = rest.strip_prefix('#').map_or(rest, str::trim_start);
        let is_flat = |word: &&str| word.strip_prefix("t3-").is_some_and(|id| id.len() <= 8 && is_hex(id));
        let parts = without_prefix(rest).split(' ');
        let parts: Vec<_> = parts.map(|word| if is_flat(&word) { &word[3..] } else { word }).collect();
        words.set(&parts.join(" "));
        Self { name: Name::new(&text), words, text }
    }

    /// Whether the query is a part of a link to the thread, or of its id.
    fn refers_to(&self, subject: &Subject) -> bool {
        let text = &*self.text;
        if text.chars().count() < LEAST_REFERENCE {
            return false;
        }
        let has_digit = text.contains(|c: char| c.is_ascii_digit());
        // ".../pull/2288" is not pull request 22889.
        let ends = |rest: &str| !rest.starts_with(|c: char| c.is_ascii_digit());
        let fits = |reference: &str| {
            if !has_digit {
                return reference.starts_with(text);
            }
            let inside = reference.find(text).is_some_and(|at| ends(&reference[at + text.len()..]));
            // A link may go on, such as ".../pull/22889/files".
            inside || !reference.is_empty() && text.strip_prefix(reference).is_some_and(ends)
        };
        let mut pull_requests = subject.items.iter().filter(|item| item.pull_request.is_some());
        fits(&subject.thread.id.to_lowercase())
            || pull_requests.any(|item| item.references.iter().any(|reference| fits(reference)))
    }
}

/// What a query calls a pull request or an issue.
#[derive(Debug, PartialEq, Eq)]
enum Name {
    Number {
        number: String,
        /// Set if the query says which of the two it is.
        is_issue: Option<bool>,
    },
    /// Such as "eng-12", which only issues have.
    Key(String),
    /// Such as "owner/repository#12".
    Scoped(String),
    Link(String),
}

impl Name {
    fn new(query: &str) -> Option<Self> {
        static NUMBER: LazyLock<Regex> =
            LazyLock::new(|| regex(r"^(?:(pr|pull request|pull|issue)\s*)?#?\s*([0-9]+)$"));
        static KEY: LazyLock<Regex> = LazyLock::new(|| regex(r"^[a-z][a-z0-9_]*-[0-9]+$"));
        static SCOPED: LazyLock<Regex> = LazyLock::new(|| regex(r"^[\w.-]+(?:/[\w.-]+)+#[0-9]+$"));
        static LINK: LazyLock<Regex> = LazyLock::new(|| regex(r"^(?:https?://[^\s/]+|[^\s/]+\.[^\s/]+)/\S+$"));
        if let Some(number) = NUMBER.captures(query) {
            let is_issue = number.get(1).map(|kind| kind.as_str() == "issue");
            return Some(Self::Number { number: number[2].to_owned(), is_issue });
        }
        let is_link = LINK.is_match(query);
        if KEY.is_match(query) {
            Some(Self::Key(query.to_owned()))
        } else if SCOPED.is_match(query) && !(is_link && ITEM.is_match(query)) {
            Some(Self::Scoped(query.to_owned()))
        } else {
            is_link.then(|| Self::Link(shortest_link(query).to_owned()))
        }
    }

    fn is(&self, item: &Item) -> bool {
        let is_item_issue = item.pull_request.is_none();
        match self {
            Self::Number { number, is_issue } => {
                *number == item.key && is_issue.is_none_or(|is_issue| is_issue == is_item_issue)
            }
            Self::Key(key) => is_item_issue && *key == item.key,
            Self::Scoped(name) => item.references.contains(name),
            Self::Link(link) => item.references.iter().any(|reference| shortest_link(reference) == link),
        }
    }
}

/// Everything up to the last pull request or issue in a link.
static ITEM: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"^(.*/(?:pulls?|pull-requests|issues?|merge_requests)/(?:[0-9]+|[a-z][a-z0-9_]*-[0-9]+))(?:[/?#].*)?$")
});

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("it is valid")
}

/// A link without its scheme and without what comes after the pull request or issue.
fn shortest_link(link: &str) -> &str {
    let link = link.strip_prefix("https://").or_else(|| link.strip_prefix("http://")).unwrap_or(link);
    let link = link.split(['?', '#']).next().unwrap_or(link).trim_end_matches('/');
    ITEM.captures(link).and_then(|item| item.get(1)).map_or(link, |item| item.as_str())
}

#[cfg(test)]
mod tests;
