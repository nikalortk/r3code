//! What a tool call, thought or notice says in the timeline's work log.

use std::{borrow::Cow, sync::Arc};

use serde_json::Value;

use super::{
    Icon, command, question, summary,
    t3::{self, upper_first},
};
use crate::{
    markdown,
    model::{Dimensions, DynamicTool, ItemBody, ItemStatus, NotificationKind, TurnItem},
    time::tokens,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    InProgress,
    Completed,
    /// Neither running nor finished, such as a tool the provider set aside.
    Idle,
    Failed,
    Declined,
    Stopped,
}

impl Status {
    fn of(item: &TurnItem) -> Option<Self> {
        if matches!(item.body, ItemBody::Notification(_)) {
            return None;
        }
        Some(match item.status {
            ItemStatus::Pending | ItemStatus::Running | ItemStatus::Waiting => Self::InProgress,
            ItemStatus::Completed => Self::Completed,
            ItemStatus::Failed => Self::Failed,
            ItemStatus::Cancelled | ItemStatus::Interrupted if item.declined => Self::Declined,
            ItemStatus::Cancelled | ItemStatus::Interrupted => Self::Stopped,
            ItemStatus::Idle | ItemStatus::Unknown => Self::Idle,
        })
    }
}

/// What kind of step a call was, for counting it in a group's summary.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Action {
    PullRequest,
    Browser,
    Device,
    CreateThread,
    Read,
    Edit,
    Command,
    FileSearch,
    CodeSearch,
    WebSearch,
    Other,
    Update,
}

impl Action {
    /// Reads and searches end almost as soon as they start.
    pub fn is_lookup(self) -> bool {
        matches!(self, Self::Read | Self::FileSearch | Self::CodeSearch)
    }
}

/// An image the agent opened.
#[derive(Clone, Debug, PartialEq)]
pub struct ViewedImage {
    pub path: Arc<str>,
    pub dimensions: Option<Dimensions>,
    /// The call still runs, so the file may not exist yet.
    pub pending: bool,
}

/// One work-log line.
#[derive(Clone, Debug)]
pub struct Work {
    pub item: Arc<TurnItem>,
    pub status: Option<Status>,
    pub action: Action,
    pub icon: Icon,
    pub label: Arc<str>,
    /// What the line says while it stands for a running group.
    pub live_label: Arc<str>,
    /// What the line says when the step is a group of its own.
    pub lone_label: Arc<str>,
    /// What went wrong, for errors that show their message below.
    pub detail: Option<Arc<str>>,
    /// What the user answered, for questions.
    pub answer: Option<Arc<str>>,
    pub failed: bool,
    pub viewed_image: Option<ViewedImage>,
    /// Edited or read files, to count distinct ones.
    pub files: Vec<Arc<str>>,
    pub t3_tool: Option<&'static t3::Tool>,
}

impl PartialEq for Work {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.item, &other.item)
    }
}

impl Work {
    pub fn new(item: Arc<TurnItem>, workspace_root: Option<&str>) -> Self {
        let status = Status::of(&item);
        let t3_tool = match &item.body {
            ItemBody::DynamicTool(tool) => {
                let name = tool.tool_name.as_deref().or(item.title.as_deref()).unwrap_or_default();
                t3::resolve(name, &tool.input)
            }
            _ => None,
        };
        let failed = failed(&item, status, t3_tool.is_some());
        let mut work = Self {
            status,
            action: Action::Other,
            icon: Icon::Wrench,
            label: "".into(),
            live_label: "".into(),
            lone_label: "".into(),
            detail: None,
            answer: None,
            failed,
            viewed_image: None,
            files: Vec::new(),
            t3_tool,
            item: item.clone(),
        };
        work.action = action(&item, t3_tool);
        work.files = files(&item, work.action);
        work.viewed_image = viewed_image(&item, work.action, status);
        work.icon = icon(&item, work.action, t3_tool);
        work.detail = match &item.body {
            ItemBody::Error(error) => Some(error.failure.message.clone()),
            _ => None,
        };
        work.answer = match &item.body {
            ItemBody::UserInput(input) => {
                Some(question::answers_line(input)).filter(|answer| !answer.is_empty()).map(Into::into)
            }
            _ => None,
        };
        let label: Arc<str> = work.describe(workspace_root).into();
        work.live_label = work.describe_live().map_or_else(|| label.clone(), Into::into);
        work.lone_label = work.describe_lone().map_or_else(|| label.clone(), Into::into);
        work.label = label;
        work
    }

    pub fn is_running(&self) -> bool {
        self.status == Some(Status::InProgress)
    }

    pub fn is_reasoning(&self) -> bool {
        matches!(self.item.body, ItemBody::Reasoning(_))
    }

    /// Whether there is a thought to read.
    pub fn has_thought(&self) -> bool {
        matches!(&self.item.body, ItemBody::Reasoning(reasoning) if !reasoning.text.trim().is_empty())
    }

    /// A step the agent took, unlike a notice about one.
    pub fn is_tool(&self) -> bool {
        matches!(
            self.item.body,
            ItemBody::Reasoning(_)
                | ItemBody::Command(_)
                | ItemBody::FileChange(_)
                | ItemBody::FileSearch(_)
                | ItemBody::WebSearch(_)
                | ItemBody::DynamicTool(_)
                | ItemBody::Subagent(_)
                | ItemBody::ThreadCreated(_)
                | ItemBody::UserInput(_)
                | ItemBody::Approval(_)
        )
    }

    /// Whether a group lists the step. Tools without an outcome only show while `active` work runs.
    pub fn is_listed(&self, active: bool) -> bool {
        if let ItemBody::Reasoning(reasoning) = &self.item.body {
            return !reasoning.text.trim().is_empty() || reasoning.text_omitted;
        }
        let is_running = self.is_running();
        let is_neutral = self.is_tool() && !self.failed && (is_running || self.status == Some(Status::Idle));
        !is_neutral || (active && is_running)
    }

    /// The text of a command line a row can open to.
    pub fn command(&self) -> Option<&crate::model::Command> {
        match &self.item.body {
            ItemBody::Command(command) => Some(command),
            _ => None,
        }
    }

    fn describe(&self, workspace_root: Option<&str>) -> String {
        let item = &*self.item;
        let title = item.title.as_deref().map(str::trim);
        let titled = |fallback: &str| title.unwrap_or(fallback).to_owned();
        match &item.body {
            ItemBody::Notification(notification) => notification.summary.to_string(),
            ItemBody::SystemNotice(notice) => notice.message.to_string(),
            ItemBody::Reasoning(reasoning) => {
                let thought = markdown::preview(&reasoning.text);
                if thought.is_empty() { titled("Thinking") } else { thought }
            }
            ItemBody::Command(command) => {
                if let Some(description) = self.command_description() {
                    return description;
                }
                if !command.input.trim().is_empty() {
                    return command::display_text(&command.input);
                }
                match title.filter(|title| !matches!(*title, "Ran command" | "Run command" | "Command")) {
                    Some(title) => title.to_owned(),
                    None => self.command_state().to_owned(),
                }
            }
            ItemBody::FileChange(change) => {
                let first = self.files.first().map_or("", |file| file);
                let path = workspace_relative(first, workspace_root);
                match self.files.len() {
                    0 => titled("Changed file"),
                    1 => self.describe_edit(change.operation.as_deref(), &path).unwrap_or(path),
                    count => format!("{path} +{} more", count - 1),
                }
            }
            ItemBody::FileSearch(search) => match (&title, &search.pattern) {
                (Some(title), _) => (*title).to_owned(),
                (None, Some(pattern)) => format!("Searched {pattern}"),
                (None, None) => "Searched files".into(),
            },
            ItemBody::WebSearch(search) if !search.patterns.is_empty() => {
                let patterns: Vec<&str> = search.patterns.iter().map(|pattern| &**pattern).collect();
                patterns.join(", ")
            }
            ItemBody::WebSearch(_) => titled("Searched the web"),
            ItemBody::DynamicTool(tool) => self.describe_tool(tool, workspace_root),
            ItemBody::TodoList(list) => {
                let with = |status| list.steps.iter().filter(move |step| step.status == status);
                let done = with(ItemStatus::Completed).count();
                let current = with(ItemStatus::Running).next().or_else(|| with(ItemStatus::Pending).next());
                let progress = format!("Tasks {done}/{}", list.steps.len());
                current.map_or(progress.clone(), |step| format!("{progress} · {}", step.text))
            }
            ItemBody::Compaction(compaction) => match item.status {
                ItemStatus::Failed => "Context compaction failed".into(),
                status if status.is_stopped() => "Context compaction stopped".into(),
                status if status.is_active() => "Compacting context".into(),
                _ => match (compaction.before_token_count, compaction.after_token_count) {
                    (Some(before), Some(after)) => {
                        format!("Context compacted {} → {} tokens", tokens(before), tokens(after))
                    }
                    _ => "Context compacted".into(),
                },
            },
            ItemBody::Error(error) => {
                let limited = error.failure.is_usage_limit();
                let Some(retry) = &error.retry else {
                    return if limited { "Usage limit reached".into() } else { titled("Provider error") };
                };
                let progress = match retry.max_attempts {
                    Some(max) => format!("{}/{max}", retry.attempt),
                    None => retry.attempt.to_string(),
                };
                let retries = if retry.attempt == 1 { "retry" } else { "retries" };
                match item.status {
                    ItemStatus::Running => format!("Retrying provider ({progress})"),
                    ItemStatus::Completed => format!("Provider recovered ({progress} {retries})"),
                    ItemStatus::Failed if limited => format!("Usage limit reached after {progress} {retries}"),
                    ItemStatus::Failed => format!("Provider error after {progress} {retries}"),
                    _ => format!("Provider retry stopped ({progress})"),
                }
            }
            ItemBody::Approval(approval) => {
                let detail = approval.prompt.as_deref().or(approval.request_kind.as_deref()).map(str::trim);
                detail.filter(|detail| !detail.is_empty()).map_or_else(|| titled("Approval requested"), str::to_owned)
            }
            ItemBody::UserInput(input) => match &input.question_answer {
                Some(answer) => {
                    let questions = question::questions_line(answer);
                    if questions.is_empty() { titled("Answered questions") } else { questions }
                }
                None => titled("Input requested"),
            },
            ItemBody::ThreadCreated(_) => "Created thread".into(),
            ItemBody::Other(kind) => upper_first(&titled(&kind.replace('_', " "))),
            _ => titled(""),
        }
    }

    fn describe_live(&self) -> Option<String> {
        let ItemBody::Command(command) = &self.item.body else {
            return None;
        };
        if self.command_description().is_some() || command.input.trim().is_empty() {
            return None;
        }
        let Some(program) = command::program(&command.input) else {
            return Some(self.command_state().to_owned());
        };
        let verb = match self.status {
            Some(Status::InProgress) => "Running",
            Some(Status::Failed) => "Failed",
            Some(Status::Declined) => "Declined",
            Some(Status::Stopped) => "Stopped",
            _ => "Ran",
        };
        Some(format!("{verb} {program}"))
    }

    fn describe_lone(&self) -> Option<String> {
        match &self.item.body {
            ItemBody::Reasoning(reasoning) if reasoning.text.trim().is_empty() => Some("Thought".into()),
            ItemBody::WebSearch(_) => Some(self.item.title.as_deref().unwrap_or("Web search").trim().to_owned()),
            // Without knowing whether the file is new, its path alone would not say what happened.
            ItemBody::FileChange(change) if self.describe_edit(change.operation.as_deref(), "").is_none() => {
                Some(summary::label(&[self]))
            }
            _ => None,
        }
    }

    fn command_state(&self) -> &'static str {
        match self.status {
            Some(Status::InProgress) => "Running command",
            Some(Status::Failed) => "Failed command",
            Some(Status::Declined) => "Declined command",
            Some(Status::Stopped) => "Stopped command",
            _ => "Ran command",
        }
    }

    fn command_description(&self) -> Option<String> {
        let description = self.command()?.description.as_deref()?.trim();
        if description.is_empty() {
            return None;
        }
        let state = match self.status {
            Some(Status::Declined) => "Declined · ",
            Some(Status::Stopped) => "Stopped · ",
            Some(Status::InProgress) => "Running · ",
            _ if self.failed => "Failed · ",
            _ => "",
        };
        Some(format!("{state}{description}"))
    }

    fn describe_edit(&self, operation: Option<&str>, path: &str) -> Option<String> {
        let creates = match operation? {
            "create" | "add" | "added" => true,
            "edit" | "modify" | "modified" | "update" => false,
            _ => return None,
        };
        let text = match (self.status?, creates) {
            (Status::Declined, _) => format!("Declined · {path}"),
            (Status::Stopped, _) => format!("Stopped · {path}"),
            (Status::Failed, true) => format!("Failed to create {path}"),
            (Status::Failed, false) => format!("Failed to edit {path}"),
            (Status::InProgress, true) => format!("Creating {path}"),
            (Status::InProgress, false) => format!("Editing {path}"),
            (Status::Completed, true) => format!("Created {path}"),
            (Status::Completed, false) => format!("Edited {path}"),
            (Status::Idle, _) => return None,
        };
        Some(text)
    }

    fn describe_tool(&self, tool: &DynamicTool, workspace_root: Option<&str>) -> String {
        if let Some(t3_tool) = self.t3_tool {
            let status = if t3::result_failed(&tool.output) { Some(Status::Failed) } else { self.status };
            return t3::sentence(t3_tool, status, &tool.input, &tool.output);
        }
        if matches!(self.action, Action::FileSearch | Action::CodeSearch)
            && let Some(label) = search_label(&tool.input)
        {
            return label;
        }
        if self.action == Action::Read {
            if let Some(first) = self.files.first() {
                let more = match self.files.len() {
                    1 => String::new(),
                    count => format!(" +{} more", count - 1),
                };
                return format!("Read {}{more}", workspace_relative(first, workspace_root));
            }
            if tool.viewed_image_path.is_none() {
                return "Read file".into();
            }
        }
        let title = self.item.title.as_deref().map(str::trim);
        let name = tool.tool_name.as_deref().unwrap_or_default();
        if is_javascript(name) {
            let title = title.filter(|title| !title.eq_ignore_ascii_case("js") && !title.eq_ignore_ascii_case(name));
            return text_at(&tool.input, "title").or(title).unwrap_or("Run JavaScript").to_owned();
        }
        if name == "Skill"
            && let Some(skill) = text_at(&tool.input, "skill")
        {
            return format!("Skill: {skill}");
        }
        let heading = title.or(tool.tool_name.as_deref()).unwrap_or("Tool");
        let heading = heading.strip_suffix(" completed").or(heading.strip_suffix(" complete")).unwrap_or(heading);
        upper_first(heading)
    }
}

fn is_javascript(tool_name: &str) -> bool {
    matches!(tool_name, "js" | "cua_repl.js" | "node_repl.js")
}

fn text_at<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key)?.as_str().map(str::trim).filter(|text| !text.is_empty())
}

/// Puts a path below the workspace as `<workspace>/<path>`. Others stay as they are.
pub fn workspace_relative(path: &str, workspace_root: Option<&str>) -> String {
    let path = path.trim();
    let Some(root) = workspace_root.map(|root| root.trim_end_matches('/')).filter(|root| !root.is_empty()) else {
        return path.to_owned();
    };
    let folder = root.rsplit('/').next().unwrap_or(root);
    if path == root {
        return folder.to_owned();
    }
    if let Some(relative) = path.strip_prefix(root).and_then(|rest| rest.strip_prefix('/')) {
        return format!("{folder}/{relative}");
    }
    if path.starts_with(['/', '~', '\\']) || path.get(1..3) == Some(":\\") {
        return path.to_owned();
    }
    let relative = path.strip_prefix("./").unwrap_or(path);
    if relative.split('/').next() == Some(folder) { relative.to_owned() } else { format!("{folder}/{relative}") }
}

/// "Searched `query` in `folder`" from whichever names a provider gives its arguments.
fn search_label(input: &Value) -> Option<String> {
    let first = |keys: &[&str]| keys.iter().find_map(|key| text_at(input, key));
    let query = first(&["pattern", "query", "searchTerm", "regex", "grep", "needle"]);
    let glob = first(&["glob", "globPattern", "glob_pattern", "include", "filePattern", "file_pattern"]);
    let target = first(&["path", "target_directory", "targetDirectory", "directory", "cwd", "root"])
        .and_then(|path| path.rsplit(['/', '\\']).find(|part| !part.is_empty() && *part != "."));
    match (query, glob, target) {
        (Some(query), glob, target) => match target.or(glob) {
            Some(scope) => Some(format!("Searched {query} in {scope}")),
            None => Some(format!("Searched {query}")),
        },
        (None, Some(glob), Some(target)) => Some(format!("Searched files {glob} in {target}")),
        (None, Some(glob), None) => Some(format!("Searched files {glob}")),
        (None, None, Some(target)) => Some(format!("Searched in {target}")),
        (None, None, None) => None,
    }
}

/// Paths a call names anywhere near the top of its arguments.
fn collect_paths(value: &Value, paths: &mut Vec<Arc<str>>, depth: u8) {
    const KEYS: [&str; 8] =
        ["path", "filePath", "file_path", "relativePath", "filename", "fileName", "newPath", "oldPath"];
    const NESTED: [&str; 7] = ["locations", "item", "input", "result", "rawInput", "data", "changes"];
    if depth > 4 {
        return;
    }
    match value {
        Value::Array(values) => values.iter().for_each(|value| collect_paths(value, paths, depth + 1)),
        Value::Object(fields) => {
            for key in KEYS {
                if let Some(path) = fields.get(key).and_then(Value::as_str)
                    && !path.trim().is_empty()
                    && paths.len() < 8
                    && !paths.iter().any(|known| &**known == path)
                {
                    paths.push(path.into());
                }
            }
            for key in NESTED {
                if let Some(value) = fields.get(key) {
                    collect_paths(value, paths, depth + 1);
                }
            }
        }
        _ => {}
    }
}

fn files(item: &TurnItem, action: Action) -> Vec<Arc<str>> {
    match &item.body {
        ItemBody::FileChange(change) if change.changes.is_empty() => vec![change.file_name.clone()],
        ItemBody::FileChange(change) => change.changes.iter().map(|change| change.path.clone()).collect(),
        ItemBody::DynamicTool(tool) if action == Action::Read => {
            let mut paths = Vec::new();
            collect_paths(&tool.input, &mut paths, 1);
            paths
        }
        _ => Vec::new(),
    }
}

/// `read_file` and `ReadFile` are the same tool. Names with a server in front are not built in.
fn tool_token(name: &str) -> Option<String> {
    let name = name.trim();
    if name.contains("__") || name.contains(['.', '/']) {
        return None;
    }
    Some(name.chars().filter(|c| !matches!(c, '_' | '-') && !c.is_whitespace()).collect::<String>().to_lowercase())
}

fn action(item: &TurnItem, t3_tool: Option<&t3::Tool>) -> Action {
    match t3_tool {
        Some(tool) if matches!(tool.summary, "link-pr" | "unlink-pr" | "list-prs" | "watch-pr" | "unwatch-pr") => {
            return Action::PullRequest;
        }
        Some(tool) if tool.icon == Icon::Browser => return Action::Browser,
        Some(tool) if tool.icon == Icon::Device => return Action::Device,
        _ => {}
    }
    match &item.body {
        ItemBody::ThreadCreated(_) => Action::CreateThread,
        ItemBody::Command(_) => Action::Command,
        ItemBody::FileChange(_) => Action::Edit,
        ItemBody::FileSearch(search) => {
            // Looking for files by name and searching their contents share an item type.
            let by_name = search.pattern.as_ref().zip(item.title.as_ref()).is_some_and(|(pattern, title)| {
                title.strip_prefix("Searched files ").and_then(|rest| rest.strip_prefix(&**pattern)).is_some()
            });
            if by_name { Action::FileSearch } else { Action::CodeSearch }
        }
        ItemBody::WebSearch(_) if item.title.as_deref().is_some_and(is_grep) => Action::CodeSearch,
        ItemBody::WebSearch(_) => Action::WebSearch,
        ItemBody::DynamicTool(tool) => {
            if tool.viewed_image_path.is_some() {
                return Action::Read;
            }
            match tool.tool_name.as_deref().and_then(tool_token).as_deref() {
                Some("find" | "grep" | "glob" | "rg" | "ls") => Action::CodeSearch,
                Some("terminal" | "bash" | "shell") => Action::Command,
                Some("read" | "readfile") => Action::Read,
                _ => Action::Other,
            }
        }
        ItemBody::Reasoning(_) | ItemBody::Subagent(_) | ItemBody::UserInput(_) | ItemBody::Approval(_) => {
            Action::Other
        }
        _ => Action::Update,
    }
}

fn is_grep(title: &str) -> bool {
    title.split(|c: char| !c.is_alphanumeric()).any(|word| word.eq_ignore_ascii_case("grep"))
}

fn viewed_image(item: &TurnItem, action: Action, status: Option<Status>) -> Option<ViewedImage> {
    let ItemBody::DynamicTool(tool) = &item.body else {
        return None;
    };
    if action != Action::Read || status == Some(Status::Failed) {
        return None;
    }
    let path = tool.viewed_image_path.as_ref()?;
    is_image_path(path).then(|| ViewedImage {
        path: path.clone(),
        dimensions: tool.viewed_image_dimensions,
        pending: status == Some(Status::InProgress),
    })
}

pub fn is_image_path(path: &str) -> bool {
    let extension = path.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase());
    matches!(
        extension.as_deref(),
        Some("png" | "jpg" | "jpeg" | "jfif" | "gif" | "webp" | "avif" | "bmp" | "ico" | "svg" | "tif" | "tiff")
    )
}

fn icon(item: &TurnItem, action: Action, t3_tool: Option<&t3::Tool>) -> Icon {
    match &item.body {
        ItemBody::Notification(notification) => {
            if notification.outcome == ItemStatus::Failed {
                return Icon::CircleAlert;
            }
            return match notification.kind() {
                NotificationKind::Subagent | NotificationKind::DelegatedTask => Icon::Bot,
                NotificationKind::Command | NotificationKind::BackgroundCommand => Icon::Terminal,
                NotificationKind::Monitor => Icon::Eye,
                NotificationKind::System => Icon::T3,
                NotificationKind::BackgroundTask | NotificationKind::Unknown => Icon::Zap,
            };
        }
        ItemBody::SystemNotice(notice) if notice.level.as_deref() == Some("info") => return Icon::Zap,
        ItemBody::SystemNotice(_) => return Icon::CircleAlert,
        ItemBody::UserInput(_) | ItemBody::Approval(_) => return Icon::MessageCircle,
        ItemBody::TodoList(_) => return Icon::ListTodo,
        ItemBody::Reasoning(_) => return Icon::Brain,
        ItemBody::DynamicTool(tool) => {
            if tool.tool_name.as_deref().is_some_and(is_javascript) {
                return Icon::Code;
            }
            if let Some(tool) = t3_tool {
                return tool.icon;
            }
        }
        _ => {}
    }
    match action {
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
        Action::Other => match item.body {
            ItemBody::DynamicTool(_) => Icon::Wrench,
            ItemBody::Subagent(_) => Icon::Bot,
            _ => Icon::Zap,
        },
    }
}

fn failed(item: &TurnItem, status: Option<Status>, is_t3_tool: bool) -> bool {
    if matches!(status, Some(Status::Failed | Status::Declined)) {
        return true;
    }
    match &item.body {
        ItemBody::Command(command) => match command.exit_code {
            Some(code) => code != 0,
            None => {
                command.output_indicates_failure
                    || command.output.as_deref().is_some_and(|output| indicates_failure(head(output, 32_768)))
            }
        },
        ItemBody::DynamicTool(tool) => is_t3_tool && t3::result_failed(&tool.output),
        ItemBody::WebSearch(search) => search.patterns.iter().any(|pattern| indicates_failure(pattern)),
        _ => false,
    }
}

fn head(text: &str, limit: usize) -> &str {
    &text[..text.floor_char_boundary(limit)]
}

/// Some providers report a command as completed although its output describes a failure.
fn indicates_failure(text: &str) -> bool {
    let lower: Cow<str> =
        if text.bytes().any(|byte| byte.is_ascii_uppercase()) { text.to_ascii_lowercase().into() } else { text.into() };
    const PHRASES: [&str; 8] = [
        "file not found",
        "no files found",
        "enoent",
        "no such file",
        "commandnotfoundexception",
        "command not found",
        "is not recognized as the name of a cmdlet",
        "a parameter cannot be found that matches parameter name",
    ];
    PHRASES.iter().any(|phrase| memchr::memmem::find(lower.as_bytes(), phrase.as_bytes()).is_some())
        || (lower.contains("cannot find path") && lower.contains("because it does not exist"))
        || exits_with_error(&lower)
}

/// Finds "exit code: 1", "exited with exit code 1" and a line "exited with code 1".
fn exits_with_error(lower: &str) -> bool {
    let nonzero = |rest: &str| {
        let digits = rest.trim_start_matches([' ', '\t', ':']);
        digits.starts_with(|c: char| ('1'..='9').contains(&c)) && digits.len() < rest.len()
    };
    let after = |marker: &str| lower.match_indices(marker).any(|(index, _)| nonzero(&lower[index + marker.len()..]));
    after("exit code")
        || lower.lines().any(|line| {
            let line = line.trim();
            let line = line.strip_prefix("command ").or_else(|| line.strip_prefix("process ")).unwrap_or(line);
            ["exit with code", "exited with code"].iter().any(|marker| {
                line.strip_prefix(marker).is_some_and(|rest| {
                    let digits = rest.trim_start().trim_end_matches('.');
                    nonzero(rest) && digits.bytes().all(|byte| byte.is_ascii_digit())
                })
            })
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn work(extra: &str) -> Work {
        let status = if extra.contains(r#""status":"running""#) { "" } else { r#""status":"completed","# };
        let item = TurnItem::parse(&format!(
            r#"{{"id":"i","runId":"r","ordinal":1,{status}"updatedAt":"2026-01-01T00:00:00.000Z",{extra}}}"#
        ));
        Work::new(Arc::new(item.unwrap()), Some("/home/me/app"))
    }

    fn label(extra: &str) -> String {
        work(extra).label.to_string()
    }

    #[test]
    fn commands() {
        assert_eq!(label(r#""type":"command_execution","input":"bash -lc 'ls -l'""#), "ls -l");
        assert_eq!(label(r#""type":"command_execution","input":"ls","description":"List files""#), "List files");
        let failed = work(r#""type":"command_execution","input":"cd x && make","description":"Build","exitCode":2"#);
        assert_eq!((&*failed.label, failed.failed), ("Failed · Build", true));
        let running = r#""type":"command_execution","input":"cd x && make","status":"running""#;
        assert_eq!(&*work(running).live_label, "Running make");
        assert_eq!(label(r#""type":"command_execution","input":"""#), "Ran command");
        assert!(work(r#""type":"command_execution","input":"x","output":"sh: x: command not found""#).failed);
        assert!(!work(r#""type":"command_execution","input":"x","output":"command not found","exitCode":0"#).failed);
    }

    #[test]
    fn thoughts_read_without_markers() {
        let thought =
            |text: &str| label(&format!(r#""type":"reasoning","text":{}"#, serde_json::to_string(text).unwrap()));
        assert_eq!(thought("**Looking**\n\nIs `a.rs`\nthe one?"), "Looking Is a.rs the one?");
        assert_eq!(thought(" \n"), "Thinking");
    }

    #[test]
    fn files_are_named_from_the_workspace() {
        let edit = |operation: &str| {
            label(&format!(r#""type":"file_change","fileName":"/home/me/app/src/a.rs","operation":"{operation}""#))
        };
        assert_eq!(edit("edit"), "Edited app/src/a.rs");
        assert_eq!(edit("create"), "Created app/src/a.rs");
        assert_eq!(edit("other"), "app/src/a.rs");
        let changes = r#""type":"file_change","fileName":"a","changes":[{"path":"a"},{"path":"b"},{"path":"/etc/c"}]"#;
        assert_eq!(label(changes), "app/a +2 more");
        let read = r#""type":"dynamic_tool","toolName":"Read","input":{"file_path":"/etc/hosts"}"#;
        assert_eq!((work(read).action, &*work(read).label), (Action::Read, "Read /etc/hosts"));
        assert_eq!(workspace_relative("./src/x", Some("/a/b/")), "b/src/x");
        assert_eq!(workspace_relative("/a/bc/x", Some("/a/b")), "/a/bc/x");
    }

    #[test]
    fn searches() {
        let grep = |input: &str| label(&format!(r#""type":"dynamic_tool","toolName":"Grep","input":{input}"#));
        assert_eq!(grep(r#"{"pattern":"foo","path":"/a/src/"}"#), "Searched foo in src");
        assert_eq!(grep(r#"{"glob":"*.rs"}"#), "Searched files *.rs");
        assert_eq!(grep("{}"), "Grep");
        assert_eq!(label(r#""type":"web_search","patterns":["a","b"]"#), "a, b");
        assert_eq!(
            work(r#""type":"file_search","pattern":"*.rs","title":"Searched files *.rs in x""#).action,
            Action::FileSearch
        );
    }

    #[test]
    fn other_tools() {
        assert_eq!(label(r#""type":"dynamic_tool","toolName":"Skill","input":{"skill":"pdf"}"#), "Skill: pdf");
        assert_eq!(label(r#""type":"dynamic_tool","toolName":"toolSearch","input":{}"#), "ToolSearch");
        let t3 = work(
            r#""type":"dynamic_tool","toolName":"mcp__t3-code__html_preview","input":{},"output":{"isError":true}"#,
        );
        assert!(t3.failed && t3.label.starts_with("Failed to"), "{}", t3.label);
        assert_eq!(label(r#""type":"reasoning","text":" a\n b ""#), "a b");
        assert_eq!(label(r#""type":"something_new""#), "Something new");
        let todo = r#""type":"todo_list","steps":[{"text":"a","status":"completed"},{"text":"b","status":"pending"}]"#;
        assert_eq!(label(todo), "Tasks 1/2 · b");
    }

    #[test]
    fn failures_in_output() {
        for text in [
            "x: No such file or directory",
            "Process exited with code 3",
            "error: exit code: 1",
            "exited with exit code 12",
        ] {
            assert!(indicates_failure(text), "{text}");
        }
        for text in ["exit code 0", "the exit code was fine", "exited with code 0", "exited with code 12 was expected"]
        {
            assert!(!indicates_failure(text), "{text}");
        }
    }
}
