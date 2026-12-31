//! Which replies a finished turn keeps visible besides its last one.

use std::sync::LazyLock;

use regex_lite::Regex;
use rustc_hash::FxHashSet;

/// What happened in a turn, as far as its replies go.
#[derive(Clone, Copy, Debug)]
pub enum Step<'a> {
    Reply {
        entry: usize,
        text: &'a str,
        is_async: bool,
        phase: Option<&'a str>,
    },
    Thought,
    /// A tool by its name, or other work without one.
    Work(Option<&'a str>),
    Subagent,
    /// The agent asked for something and waited.
    Pause,
    Steer,
    Answer,
    /// Work in the background finished, and the agent went on.
    Wake,
}

impl Step<'_> {
    fn is_async_reply(&self) -> bool {
        matches!(self, Self::Reply { is_async: true, .. })
    }

    fn is_tool(&self, names: &[&str]) -> bool {
        let Self::Work(Some(name)) = self else {
            return false;
        };
        let lower = name.to_ascii_lowercase();
        names.iter().any(|known| {
            lower
                .strip_suffix(known)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with([' ', '.', '_', ':', '/', '-']))
        })
    }
}

const QUESTION_TOOLS: [&str; 2] = ["askuserquestion", "ask_question"];
/// What an agent calls to wait or tidy up after it already answered.
const HOUSEKEEPING_TOOLS: [&str; 12] = [
    "watch_pull_request",
    "unwatch_pull_request",
    "link_pull_request",
    "link_pull_requests",
    "link_issue",
    "t3_background_wait",
    "taskstop",
    "manage_task",
    "t3_preview_close",
    "preview_close",
    "device_close",
    "t3_thread_organize",
];
const LONG_ANSWER: usize = 400;

/// Lengths count like JavaScript's, so that both clients keep the same replies.
fn length(text: &str) -> usize {
    if text.is_ascii() { text.len() } else { text.encode_utf16().count() }
}

fn has_structure(text: &str) -> bool {
    text.lines().any(|line| {
        let after_hashes = line.trim_start_matches('#');
        let hashes = line.len() - after_hashes.len();
        let is_heading = (1..=6).contains(&hashes)
            && after_hashes.starts_with(char::is_whitespace)
            && !after_hashes.trim().is_empty();
        let is_table_row = line.starts_with('|') && line.trim_end().ends_with('|') && line.trim_end().len() > 2;
        is_heading || line.starts_with("```") || is_table_row
    })
}

fn list_items(text: &str) -> usize {
    let is_item = |line: &&str| {
        let line = line.trim_start();
        let rest = line.strip_prefix(['-', '*', '+']).or_else(|| {
            let rest = line.trim_start_matches(|c: char| c.is_ascii_digit());
            if rest.len() < line.len() { rest.strip_prefix('.') } else { None }
        });
        rest.is_some_and(|rest| rest.starts_with(char::is_whitespace) && !rest.trim().is_empty())
    };
    text.lines().filter(is_item).count()
}

/// "Let me check the tests": a note about what comes next instead of an answer. English only.
fn is_narration(text: &str) -> bool {
    static START: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:now )?(?:let me|i(?:['’]ll| will| am|['’]m) (?:now |going to )?(?:check|read|look|inspect|run|search|edit",
            r"|update|fix|test|verify|start|open|create|write|build|investigate|fetch|pull|push|commit|wait|watch|review",
            r"|compare|trace|find|grep|scan|query|continue|proceed|try|clean|kill|stop)|i(?:['’]m| am) (?:now |still |currently )?",
            r"(?:checking|reading|looking|inspecting|running|searching|editing|updating|fixing|testing|verifying|starting",
            r"|opening|creating|writing|building|investigating|fetching|pulling|pushing|committing|waiting|watching",
            r"|reviewing|comparing|tracing|finding|grepping|scanning|querying|continuing|proceeding|trying|cleaning",
            r"|killing|stopping))\b",
        ))
        .expect("the pattern is valid")
    });
    static ANSWER: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(concat!(
            r"(?i)^(?:now )?let me\s+(?:just |briefly )?(?:take a (?:moment|second) to )?(?:know",
            r"|be (?:clear|honest|direct|upfront|explicit)|summari[sz]e|explain|clarify|recap|answer|restate|reiterate)\b",
        ))
        .expect("the pattern is valid")
    });
    START.is_match(text) && !ANSWER.is_match(text)
}

fn is_short_narration(text: &str) -> bool {
    length(text) < 320 && !text.contains("\n\n") && !has_structure(text) && list_items(text) == 0 && is_narration(text)
}

/// Long enough to be an answer instead of a note between tool calls.
fn is_substantive(text: &str) -> bool {
    length(text.trim()) >= 120 && !is_short_narration(text.trim())
}

struct Found<'a> {
    entry: usize,
    text: &'a str,
    phase: Option<&'a str>,
}

/// The reply before `index`, past thoughts and whatever `skip` accepts.
fn reply_before<'a>(steps: &[Step<'a>], index: usize, mut skip: impl FnMut(&Step) -> bool) -> Option<Found<'a>> {
    for step in steps[..index].iter().rev() {
        if matches!(step, Step::Thought) || skip(step) {
            continue;
        }
        return match *step {
            Step::Reply { entry, text, phase, .. } => Some(Found { entry, text, phase }),
            _ => None,
        };
    }
    None
}

/// Entries of the replies that stay: notes sent mid-turn, what the user answered or steered after
/// reading, the answer before a wake, and the answer that a short sign-off followed.
pub fn retained(steps: &[Step]) -> FxHashSet<usize> {
    let mut kept = FxHashSet::default();
    for (index, step) in steps.iter().enumerate() {
        let found = match step {
            Step::Reply { entry, is_async: true, .. } => {
                kept.insert(*entry);
                continue;
            }
            Step::Answer => reply_before(steps, index, |step| step.is_async_reply() || step.is_tool(&QUESTION_TOOLS)),
            Step::Steer => {
                let mut crossed_pause = false;
                let found = reply_before(steps, index, |step| {
                    let is_pause = matches!(step, Step::Pause | Step::Answer)
                        || step.is_tool(&QUESTION_TOOLS)
                        || step.is_tool(&["request_secret"]);
                    crossed_pause |= is_pause;
                    is_pause || step.is_async_reply()
                });
                found.filter(|reply| crossed_pause || is_substantive(reply.text))
            }
            Step::Wake => reply_before(steps, index, |step| step.is_async_reply() || matches!(step, Step::Subagent))
                .filter(|reply| is_substantive(reply.text)),
            _ => continue,
        };
        if let Some(reply) = found.filter(|reply| reply.phase != Some("commentary")) {
            kept.insert(reply.entry);
        }
    }
    kept.extend(answer_before_sign_off(steps));
    kept
}

fn answer_before_sign_off(steps: &[Step]) -> Option<usize> {
    let last = steps.iter().rposition(|step| matches!(step, Step::Reply { is_async: false, .. }))?;
    let Step::Reply { text: sign_off, .. } = steps[last] else {
        return None;
    };
    let sign_off = sign_off.trim();
    if length(sign_off) > 260 || has_structure(sign_off) || list_items(sign_off) >= 2 {
        return None;
    }
    let mut housekeeping = 0;
    let mut work = 0;
    let answer = reply_before(steps, last, |step| match step {
        Step::Wake => true,
        Step::Reply { text, is_async, .. } => *is_async || length(text.trim()) < 180,
        step if step.is_tool(&HOUSEKEEPING_TOOLS) => {
            housekeeping += 1;
            housekeeping <= 4
        }
        Step::Work(_) | Step::Subagent => {
            work += 1;
            work <= 1
        }
        _ => false,
    })?;
    let text = answer.text.trim();
    let is_answer = answer.phase.is_none()
        && (work == 0 || length(text) >= LONG_ANSWER)
        && length(text) * 2 >= length(sign_off) * 3
        && !is_short_narration(text);
    is_answer.then_some(answer.entry)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply(entry: usize, text: &str) -> Step<'_> {
        Step::Reply { entry, text, is_async: false, phase: None }
    }

    fn kept(steps: &[Step]) -> Vec<usize> {
        let mut kept: Vec<usize> = retained(steps).into_iter().collect();
        kept.sort_unstable();
        kept
    }

    const NONE: [usize; 0] = [];

    #[test]
    fn a_long_answer_stays_before_its_sign_off() {
        let answer = "The parser drops the last row. ".repeat(20);
        assert_eq!(kept(&[reply(0, &answer), Step::Thought, reply(2, "Done.")]), [0]);
        assert_eq!(
            kept(&[
                reply(0, &answer),
                Step::Work(Some("mcp__t3-code__link_issue")),
                Step::Work(None),
                reply(3, "Done.")
            ]),
            [0]
        );
        assert_eq!(kept(&[reply(0, &answer), Step::Work(None), Step::Work(None), reply(3, "Done.")]), NONE);
        assert_eq!(kept(&[reply(0, "Let me check the tests first."), reply(1, "Done.")]), NONE);
        let list = "- one thing\n- another thing";
        assert_eq!(kept(&[reply(0, &answer), reply(1, list)]), NONE, "a list is an answer itself");
    }

    #[test]
    fn replies_that_the_user_acted_on_stay() {
        let answer = "Both options work, but the second one keeps the old files around, so I would take that one unless you need the space right away.";
        assert_eq!(kept(&[reply(0, answer), Step::Steer, Step::Work(None), Step::Work(None), reply(4, "Done.")]), [0]);
        assert_eq!(kept(&[reply(0, "Working on it."), Step::Steer, reply(2, "Done.")]), NONE);
        assert_eq!(
            kept(&[reply(0, "Which one?"), Step::Work(Some("AskUserQuestion")), Step::Answer, reply(3, "Done.")]),
            [0]
        );
        assert_eq!(kept(&[Step::Reply { entry: 0, text: "x", is_async: true, phase: None }, reply(1, "Done.")]), [0]);
    }

    #[test]
    fn narration() {
        assert!(is_narration("I'll check the tests"));
        assert!(is_narration("Now let me look"));
        assert!(!is_narration("Let me know if that works"));
        assert!(!is_narration("The tests pass"));
    }
}
