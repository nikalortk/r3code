//! One line for a run of steps: "Read 3 files, ran 2 commands, and searched code 1 time".

use rustc_hash::FxHashSet;
use serde_json::Value;

use super::{
    Icon,
    t3::{self, lower_first},
    work::{Action, Status, Work},
};
use crate::model::ItemBody;

/// What counts as one kind of step.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Action(Action),
    /// A [`t3::Tool::summary`].
    T3(&'static str),
}

impl Kind {
    fn of(work: &Work) -> Self {
        work.t3_tool.map_or(Self::Action(work.action), |tool| Self::T3(tool.summary))
    }

    /// Only two kinds are named. What changes something matters more than what looks around.
    fn priority(self) -> u8 {
        match self {
            Self::Action(Action::Command | Action::Edit) => 0,
            Self::Action(Action::Other | Action::Update) | Self::T3("tool-search") => 2,
            Self::T3(
                "delegate" | "task-cancel" | "thread-create" | "thread-send" | "thread-interrupt" | "workflow-stop"
                | "background-wait" | "schedule-create" | "schedule-update" | "schedule-delete" | "schedule-run"
                | "thread-configure" | "thread-fork" | "thread-merge" | "thread-organize" | "thread-update"
                | "queue-edit" | "queue-cancel" | "queue-reorder" | "queue-steer" | "question-respond"
                | "worktree-handoff" | "project-create" | "project-update" | "project-delete" | "project-clone"
                | "environment-update" | "theme-set" | "widget-set" | "widget-delete" | "mcp-server-update"
                | "mcp-server-remove" | "attachment-prepare" | "attachment-discard" | "attachment-send",
            ) => 0,
            _ => 1,
        }
    }
}

/// Leaves out what reports on other steps, unless there is nothing else.
fn steps<'a>(works: &[&'a Work]) -> Vec<&'a Work> {
    let tools: Vec<&Work> = works.iter().copied().filter(|work| !work.is_reasoning()).collect();
    let is_step = |work: &&&Work| !matches!(work.item.body, ItemBody::Approval(_) | ItemBody::Notification(_));
    if tools.iter().any(|work| is_step(&work)) { tools.iter().filter(is_step).copied().collect() } else { tools }
}

pub fn label(works: &[&Work]) -> String {
    let steps = steps(works);
    if steps.is_empty() {
        return if works.len() == 1 { "Thought".into() } else { format!("Thought (×{})", works.len()) };
    }
    let mut kinds: Vec<(Kind, Vec<&Work>)> = Vec::new();
    for work in &steps {
        let kind = Kind::of(work);
        match kinds.iter_mut().find(|(known, _)| *known == kind) {
            Some((_, works)) => works.push(work),
            None => kinds.push((kind, vec![work])),
        }
    }
    let mut order: Vec<usize> = (0..kinds.len()).collect();
    order.sort_by_key(|index| (kinds[*index].0.priority(), *index));
    order.truncate(2);
    order.sort_unstable();
    let mut labels: Vec<String> = order
        .iter()
        .map(|index| match &kinds[*index] {
            (Kind::Action(action), works) => describe(*action, works),
            (Kind::T3(summary), works) => {
                let calls: Vec<t3::Call> = works.iter().map(|work| call(work)).collect();
                t3::summarize(summary, &calls).0
            }
        })
        .collect();
    let named: usize = order.iter().map(|index| kinds[*index].1.len()).sum();
    match steps.len() - named {
        0 => {}
        1 => labels.push("performed 1 other action".into()),
        count => labels.push(format!("performed {count} other actions")),
    }
    for label in labels.iter_mut().skip(1) {
        *label = lower_first(label);
    }
    match labels.as_slice() {
        [first, second] => format!("{first} and {second}"),
        [first, second, third] => format!("{first}, {second}, and {third}"),
        _ => labels.concat(),
    }
}

fn call(work: &Work) -> t3::Call<'_> {
    let (input, output) = match &work.item.body {
        ItemBody::DynamicTool(tool) => (&tool.input, &tool.output),
        _ => (&Value::Null, &Value::Null),
    };
    t3::Call { input, output, status: work.status }
}

/// Counts files once, however often the agent went back to them.
fn count(action: Action, works: &[&Work]) -> usize {
    if !matches!(action, Action::Edit | Action::Read) {
        return works.len();
    }
    let files: FxHashSet<&str> = works.iter().flat_map(|work| &work.files).map(|file| &**file).collect();
    files.len() + works.iter().filter(|work| work.files.is_empty()).count()
}

fn describe(action: Action, works: &[&Work]) -> String {
    // A command that fails did run, but a failed edit changed nothing.
    let happened = |work: &&&Work| match work.status {
        Some(Status::Declined) => false,
        Some(Status::Failed) => action == Action::Command && !work.item.never_ran,
        _ => true,
    };
    let (works, tried) = match action {
        Action::Edit | Action::Command => {
            let happened: Vec<&Work> = works.iter().filter(happened).copied().collect();
            if happened.is_empty() { (works.to_vec(), true) } else { (happened, false) }
        }
        _ => (works.to_vec(), false),
    };
    let count = count(action, &works);
    let plural = if count == 1 { "" } else { "s" };
    match action {
        Action::Command if tried => format!("Tried to run {count} command{plural}"),
        Action::Command => format!("Ran {count} command{plural}"),
        Action::Edit if tried => format!("Tried to change {count} file{plural}"),
        Action::Edit => format!("Changed {count} file{plural}"),
        Action::Read => format!("Read {count} file{plural}"),
        Action::CreateThread => format!("Created {count} thread{plural}"),
        Action::WebSearch => format!("Searched the web {count} time{plural}"),
        Action::CodeSearch => format!("Searched code {count} time{plural}"),
        Action::FileSearch => "Searched files".into(),
        Action::Browser => format!("Used browser {count} time{plural}"),
        Action::Device => format!("Used device controls {count} time{plural}"),
        Action::Update => format!("Received {count} update{plural}"),
        Action::PullRequest | Action::Other => format!("Used {count} tool{plural}"),
    }
}

pub fn icon(works: &[&Work]) -> Icon {
    let steps = steps(works);
    let Some(first) = steps.first() else {
        return Icon::Brain;
    };
    if steps.iter().all(|work| work.icon == Icon::PullRequest) {
        return Icon::PullRequest;
    }
    if steps.iter().any(|work| work.action != first.action) {
        return Icon::Hammer;
    }
    match first.action {
        Action::PullRequest => Icon::PullRequest,
        Action::Browser => Icon::Browser,
        Action::Device => Icon::Device,
        Action::CreateThread => Icon::T3,
        Action::Read => Icon::Eye,
        Action::Edit => Icon::SquarePen,
        Action::Command => Icon::Terminal,
        Action::FileSearch | Action::CodeSearch => Icon::Search,
        Action::WebSearch => Icon::Globe,
        Action::Update => Icon::Hammer,
        Action::Other => {
            let fallback = |work: &Work| match work.item.body {
                ItemBody::DynamicTool(_) => Icon::Hammer,
                ItemBody::Subagent(_) => Icon::Bot,
                _ if work.is_tool() => Icon::Zap,
                _ => Icon::Wrench,
            };
            let icon = fallback(first);
            if steps.iter().all(|work| fallback(work) == icon) { icon } else { Icon::Hammer }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::model::TurnItem;

    fn works(bodies: &[&str]) -> Vec<Work> {
        bodies
            .iter()
            .map(|body| {
                let status = if body.contains("\"status\"") { "" } else { r#""status":"completed","# };
                let item = format!(r#"{{"id":"i","ordinal":1,{status}"updatedAt":"2026-01-01T00:00:00.000Z",{body}}}"#);
                Work::new(Arc::new(TurnItem::parse(&item).unwrap()), None)
            })
            .collect()
    }

    fn summary(bodies: &[&str]) -> (String, Icon) {
        let works = works(bodies);
        let works: Vec<&Work> = works.iter().collect();
        (label(&works), icon(&works))
    }

    const COMMAND: &str = r#""type":"command_execution","input":"ls""#;
    const THOUGHT: &str = r#""type":"reasoning","text":"hm""#;
    const READ: &str = r#""type":"dynamic_tool","toolName":"Read","input":{"file_path":"/a"}"#;
    const EDIT: &str = r#""type":"file_change","fileName":"a.rs","operation":"edit""#;
    const SEARCH: &str = r#""type":"web_search","patterns":["x"]"#;

    #[test]
    fn counts_steps_and_files() {
        assert_eq!(summary(&[COMMAND, COMMAND, THOUGHT]), ("Ran 2 commands".into(), Icon::Terminal));
        assert_eq!(summary(&[READ, READ, COMMAND]), ("Read 1 file and ran 1 command".into(), Icon::Hammer));
        assert_eq!(summary(&[THOUGHT, THOUGHT]), ("Thought (×2)".into(), Icon::Brain));
        assert_eq!(
            summary(&[SEARCH, READ, EDIT, COMMAND, SEARCH]).0,
            "Changed 1 file, ran 1 command, and performed 3 other actions"
        );
    }

    #[test]
    fn steps_that_did_not_happen() {
        let failed = r#""type":"file_change","fileName":"a.rs","operation":"edit","status":"failed""#;
        assert_eq!(summary(&[failed]).0, "Tried to change 1 file");
        assert_eq!(summary(&[failed, EDIT, COMMAND]).0, "Changed 1 file and ran 1 command");
        let failed_command = r#""type":"command_execution","input":"x","status":"failed""#;
        assert_eq!(summary(&[failed_command, COMMAND]).0, "Ran 2 commands");
    }

    #[test]
    fn t3_tools_have_their_own_words() {
        let link = r#""type":"dynamic_tool","toolName":"mcp__t3-code__link_pull_request","input":{}"#;
        assert_eq!(summary(&[link, link]).1, Icon::PullRequest);
        assert_eq!(summary(&[link, COMMAND]).0, "Linked 1 pull request and ran 1 command");
        assert_eq!(
            summary(&[r#""type":"dynamic_tool","toolName":"ToolSearch","input":{}"#]),
            ("Used 1 tool".into(), Icon::Hammer)
        );
    }
}
