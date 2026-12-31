//! What a step shows once it is opened.

use std::sync::Arc;

use serde::de::IgnoredAny;
use serde_json::Value;

use super::{
    question::{self, Answered},
    work::{Action, Work, workspace_relative},
};
use crate::markdown::expand_tabs;
use crate::model::{
    Command, DynamicTool, FileChange, FileSearch, ItemBody, ItemStatus, TurnItem, UserInputRequest, WebSearch,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Detail {
    pub command: Option<CommandLine>,
    pub parts: Vec<Part>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct CommandLine {
    pub input: Arc<str>,
    /// Set when the command failed.
    pub exit_code: Option<i64>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Part {
    /// Set in the font for code.
    Text { text: Arc<str>, tone: Tone },
    /// A value with colours like code.
    Json(Arc<str>),
    /// One of the things a tool was called with.
    Argument { name: String, value: String },
    /// A file the agent read.
    File(File),
    /// How many lines an edit added and removed.
    Changes { additions: u64, deletions: u64 },
    /// A web page that a search found.
    Link { title: Arc<str>, url: Option<Arc<str>>, snippet: Option<Arc<str>> },
    /// What the agent asked, and what the user chose.
    Answer(Answered),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Bright,
    Muted,
    Error,
}

#[derive(Clone, Debug, PartialEq)]
pub struct File {
    pub path: Arc<str>,
    pub text: Arc<str>,
    /// The number of the first line, when it is only a part of the file.
    pub first_line: Option<u64>,
}

impl Work {
    /// Whether there is more to a step than its line says.
    pub fn has_detail(&self) -> bool {
        self.viewed_image.is_some() || has_detail(&self.item)
    }

    /// Whether the label says all there is. Opening the step then only shows the whole label.
    pub fn is_only_label(&self) -> bool {
        let label = self.label.trim();
        let is_label = |text: Option<&Arc<str>>| text.is_some_and(|text| text.trim() == label);
        !label.is_empty()
            && match &self.item.body {
                ItemBody::SystemNotice(_) => true,
                ItemBody::Notification(notification) => {
                    is_label(notification.detail.as_ref())
                        || (notification.about_command().is_some() && !has_detail(&self.item))
                }
                ItemBody::Approval(approval) => is_label(approval.prompt.as_ref()),
                ItemBody::FileSearch(search) => search.results.is_empty() && is_label(search.pattern.as_ref()),
                ItemBody::WebSearch(search) => search.results.is_empty() && search.patterns.join("\n").trim() == label,
                _ => false,
            }
    }
}

fn has_detail(item: &TurnItem) -> bool {
    let has_text = |text: Option<&Arc<str>>| text.is_some_and(|text| !text.trim().is_empty());
    match &item.body {
        ItemBody::Reasoning(reasoning) => has_text(Some(&reasoning.text)) || reasoning.text_omitted,
        ItemBody::Command(command) => {
            has_text(Some(&command.input))
                || command.output_omitted
                || has_text(command.output.as_ref())
                || command.exit_code.is_some_and(|code| code != 0)
        }
        ItemBody::FileChange(_) => true,
        ItemBody::FileSearch(search) => !search.results.is_empty() || has_text(search.pattern.as_ref()),
        ItemBody::WebSearch(search) => !search.results.is_empty() || !search.patterns.is_empty(),
        ItemBody::DynamicTool(tool) => {
            tool.output_omitted || !matches!(&tool.input, Value::Null) && !is_empty(&tool.input)
        }
        ItemBody::Approval(approval) => has_text(approval.prompt.as_ref()),
        ItemBody::UserInput(input) => input.question_answer.is_some() || !input.questions.is_empty(),
        ItemBody::Notification(notification) => has_text(notification.detail.as_ref()),
        ItemBody::SystemNotice(notice) => has_text(Some(&notice.message)),
        ItemBody::Error(error) => has_text(Some(&error.failure.message)),
        ItemBody::ProposedPlan(plan) => has_text(Some(&plan.markdown)),
        ItemBody::TodoList(list) => !list.steps.is_empty(),
        _ => false,
    }
}

fn is_empty(value: &Value) -> bool {
    match value {
        Value::Null => true,
        Value::Object(fields) => fields.is_empty(),
        Value::Array(values) => values.is_empty(),
        Value::String(text) => text.trim().is_empty(),
        _ => false,
    }
}

/// Whether the timeline came without a part of the step, which then has to be asked for.
pub fn is_partial(item: &TurnItem) -> bool {
    match &item.body {
        ItemBody::Reasoning(reasoning) => reasoning.text_omitted,
        ItemBody::Command(command) => command.output_omitted,
        ItemBody::DynamicTool(tool) => tool.output_omitted || is_summary(&tool.input),
        _ => false,
    }
}

/// Stands in for a value that was too long.
fn is_summary(value: &Value) -> bool {
    value.get("truncated").and_then(Value::as_bool) == Some(true) && value.get("summary").is_some_and(Value::is_string)
}

/// `item` is the whole step, `work` how the timeline has it.
pub fn detail(work: &Work, item: &TurnItem, folder: Option<&str>) -> Detail {
    let text = |text: &str, tone| Part::Text { text: text.trim_end().into(), tone };
    let parts = match &item.body {
        ItemBody::Command(command) => {
            return Detail { command: Some(command_line(command)), parts: output(command).into_iter().collect() };
        }
        ItemBody::FileChange(change) => file_change(work, item, change, folder),
        ItemBody::FileSearch(search) => file_search(item, search, folder),
        ItemBody::WebSearch(search) => web_search(search),
        ItemBody::DynamicTool(tool) => dynamic_tool(work.action, item, tool, folder),
        ItemBody::Approval(approval) => approval.prompt.iter().map(|prompt| text(prompt, Tone::Muted)).collect(),
        ItemBody::UserInput(input) => user_input(input),
        ItemBody::Notification(notification) => {
            vec![text(notification.detail.as_ref().unwrap_or(&notification.summary), Tone::Muted)]
        }
        ItemBody::SystemNotice(notice) => vec![text(&notice.message, Tone::Muted)],
        ItemBody::Error(error) => vec![text(&error.failure.message, Tone::Muted)],
        ItemBody::TodoList(list) => {
            let steps: Vec<String> = list
                .steps
                .iter()
                .map(|step| {
                    let mark = match step.status {
                        ItemStatus::Completed => '✓',
                        ItemStatus::Running => '◉',
                        _ => '○',
                    };
                    format!("{mark} {}", step.text)
                })
                .collect();
            vec![text(&steps.join("\n"), Tone::Muted)]
        }
        _ => Vec::new(),
    };
    Detail { command: None, parts }
}

fn command_line(command: &Command) -> CommandLine {
    CommandLine { input: command.input.trim().into(), exit_code: command.exit_code.filter(|code| *code != 0) }
}

fn output(command: &Command) -> Option<Part> {
    let output = command.output.as_ref().filter(|output| !output.trim().is_empty())?;
    Some(output_text(output))
}

/// Drops the codes that colour text in a terminal, and what a later part of a line overwrites.
fn plain(output: &str) -> String {
    let mut text = String::with_capacity(output.len());
    let mut rest = output.trim_end();
    while let Some(at) = rest.find(['\u{1b}', '\r', '\u{8}', '\u{7}']) {
        text.push_str(&rest[..at]);
        let code = rest.as_bytes()[at];
        rest = &rest[at + 1..];
        match code {
            0x1b => rest = after_escape(rest),
            b'\r' if !rest.starts_with('\n') && !rest.is_empty() => {
                text.truncate(text.rfind('\n').map_or(0, |end| end + 1));
            }
            0x8 if !text.ends_with('\n') => _ = text.pop(),
            _ => {}
        }
    }
    text.push_str(rest);
    text
}

/// What follows an escape sequence whose first character is already gone.
fn after_escape(rest: &str) -> &str {
    let bytes = rest.as_bytes();
    let end = match bytes.first() {
        Some(b'[') => bytes.iter().skip(1).position(|byte| (0x40..=0x7e).contains(byte)).map(|at| at + 2),
        Some(b']') => {
            let end = bytes.iter().position(|byte| matches!(byte, 0x7 | 0x1b));
            end.map(|at| if bytes[at] == 0x1b { at + 2 } else { at + 1 })
        }
        Some(byte) if byte.is_ascii() => Some(1),
        _ => Some(0),
    };
    rest.get(end.unwrap_or(rest.len()).min(rest.len())..).unwrap_or_default()
}

fn file_change(work: &Work, item: &TurnItem, change: &FileChange, folder: Option<&str>) -> Vec<Part> {
    let mut parts = Vec::new();
    let bright = |text: String| Part::Text { text: text.into(), tone: Tone::Bright };
    if change.changes.len() > 1 {
        let lines: Vec<String> = change
            .changes
            .iter()
            .map(|file| {
                let path = workspace_relative(&file.path, folder);
                let operation = file.operation.as_deref().unwrap_or("update");
                match &file.old_path {
                    Some(old) => format!("{operation} {} → {path}", workspace_relative(old, folder)),
                    None => format!("{operation} {path}"),
                }
            })
            .collect();
        parts.push(bright(lines.join("\n")));
    } else {
        let path = change.changes.first().map_or(&change.file_name, |file| &file.path);
        let path = workspace_relative(path, folder);
        let has_counts = change.additions.is_some() || change.deletions.is_some();
        if !path.is_empty() && !(has_counts && names(&work.label, &path)) {
            parts.push(bright(path));
        }
    }
    if change.additions.is_some() || change.deletions.is_some() {
        let (additions, deletions) = (change.additions.unwrap_or_default(), change.deletions.unwrap_or_default());
        parts.push(Part::Changes { additions, deletions });
    }
    if item.status == ItemStatus::Failed
        && let Some(diff) = change.diff_str.as_ref().filter(|diff| !diff.trim().is_empty())
    {
        parts.push(Part::Text { text: diff.clone(), tone: Tone::Muted });
    }
    parts
}

/// Whether a label ends in the path, or in the last parts of it.
fn names(label: &str, path: &str) -> bool {
    let label = label.trim();
    let mut tail = path;
    loop {
        if label.split(' ').any(|word| word == tail) {
            return true;
        }
        match tail.split_once('/') {
            Some((_, rest)) if !rest.is_empty() => tail = rest,
            _ => return false,
        }
    }
}

fn file_search(item: &TurnItem, search: &FileSearch, folder: Option<&str>) -> Vec<Part> {
    let field = |result: &Value, name: &str| result.get(name).and_then(Value::as_str).map(str::to_owned);
    let mut parts: Vec<Part> = search
        .pattern
        .iter()
        .filter(|pattern| !pattern.trim().is_empty())
        .map(|pattern| Part::Text { text: pattern.clone(), tone: Tone::Bright })
        .collect();
    if item.status == ItemStatus::Failed
        && let [failure] = search.results.as_slice()
        && failure.get("line").is_none()
        && let Some(message) = field(failure, "preview").filter(|preview| !preview.trim().is_empty())
    {
        parts.push(Part::Text { text: message.trim().into(), tone: Tone::Error });
        return parts;
    }
    let mut text = String::new();
    let mut current = None;
    let is_plain =
        search.results.iter().all(|result| result.get("line").is_none() && field(result, "preview").is_none());
    for result in &search.results {
        let name = field(result, "fileName").unwrap_or_default();
        if current.as_ref() != Some(&name) {
            if !text.is_empty() {
                text.push_str(if is_plain { "\n" } else { "\n\n" });
            }
            text.push_str(&workspace_relative(&name, folder));
            current = Some(name);
        }
        let preview = field(result, "preview").unwrap_or_default();
        match result.get("line").and_then(Value::as_u64) {
            Some(line) => text.push_str(&format!("\n{line}: {}", preview.trim_end())),
            None if !preview.trim().is_empty() => text.push_str(&format!("\n{}", preview.trim_end())),
            None => {}
        }
    }
    if !text.is_empty() {
        parts.push(Part::Text { text: text.into(), tone: Tone::Muted });
    }
    parts
}

fn web_search(search: &WebSearch) -> Vec<Part> {
    let mut parts = Vec::new();
    if !search.patterns.is_empty() {
        parts.push(Part::Text { text: search.patterns.join("\n").into(), tone: Tone::Bright });
    }
    parts.extend(search.results.iter().map(|result| {
        let url = result.url.clone().filter(|url| url.starts_with("https://") || url.starts_with("http://"));
        let title = result.title.clone().or_else(|| result.url.clone()).unwrap_or_else(|| "Search result".into());
        Part::Link { title, url, snippet: result.snippet.clone() }
    }));
    parts
}

fn user_input(input: &UserInputRequest) -> Vec<Part> {
    if input.question_answer.is_some() {
        return question::answered(input).into_iter().map(Part::Answer).collect();
    }
    let questions: Vec<String> = input
        .questions
        .iter()
        .map(|question| {
            let mut text = question.question.as_deref().unwrap_or_default().to_owned();
            for option in &question.options {
                text.push_str("\n• ");
                text.push_str(&option.label);
            }
            text
        })
        .collect();
    vec![Part::Text { text: questions.join("\n\n").into(), tone: Tone::Muted }]
}

fn dynamic_tool(action: Action, item: &TurnItem, tool: &DynamicTool, folder: Option<&str>) -> Vec<Part> {
    if action == Action::Read && item.status == ItemStatus::Completed {
        if let Some(mut file) = read_file(tool) {
            file.path = workspace_relative(&file.path, folder).into();
            return vec![Part::File(file)];
        }
        return tool_value(&tool.output).into_iter().collect();
    }
    let mut parts = Vec::new();
    match &tool.input {
        Value::Object(fields) if !is_summary(&tool.input) => {
            parts.extend(fields.iter().map(|(name, value)| Part::Argument {
                name: name.clone(),
                value: match value {
                    Value::String(text) if !text.is_empty() => text.clone(),
                    other => other.to_string(),
                },
            }))
        }
        input => parts.extend(tool_value(input)),
    }
    parts.extend(tool_value(&tool.output));
    parts
}

/// The file that a tool returned, in the forms that Claude and most others use.
fn read_file(tool: &DynamicTool) -> Option<File> {
    let positive = |value: Option<&Value>| value.and_then(Value::as_u64).filter(|line| *line > 0);
    let input = |names: &[&str]| names.iter().find_map(|name| positive(tool.input.get(name)));
    if let Some(file) = tool.output.get("file") {
        let text = file.get("content")?.as_str()?;
        let first = positive(file.get("startLine"));
        let count = positive(file.get("numLines")).unwrap_or_default();
        let is_part =
            first.is_some_and(|line| line > 1) || positive(file.get("totalLines")).is_some_and(|total| count < total);
        return Some(File {
            path: file.get("filePath")?.as_str()?.into(),
            text: text.into(),
            first_line: first.filter(|_| is_part),
        });
    }
    let path =
        ["file_path", "filePath", "path", "absolute_path"].iter().find_map(|name| tool.input.get(name)?.as_str())?;
    let text = text_of(&tool.output, 0)?;
    let start = input(&["offset", "startLine", "start_line", "line"]);
    let is_part =
        start.is_some_and(|line| line > 1) || input(&["limit", "endLine", "end_line", "line_count"]).is_some();
    let (text, first) = match without_numbers(&text) {
        Some((text, first)) => (text, first),
        None => (text, start.unwrap_or(1)),
    };
    Some(File {
        path: path.into(),
        text: text.trim_end_matches('\n').into(),
        first_line: (is_part || first > 1).then_some(first),
    })
}

/// Takes the numbers off lines like "    12\tlet x = 1;", if all of them count up.
fn without_numbers(text: &str) -> Option<(String, u64)> {
    let mut first = None;
    let mut plain = String::with_capacity(text.len());
    for (index, line) in text.trim_end_matches('\n').split('\n').enumerate() {
        let (number, line) = line.split_once('\t').or_else(|| line.split_once('→'))?;
        let number: u64 = number.trim().parse().ok()?;
        if number != *first.get_or_insert(number) + index as u64 {
            return None;
        }
        if index > 0 {
            plain.push('\n');
        }
        plain.push_str(line);
    }
    Some((plain, first?))
}

/// What a tool was given or returned. JSON is set out in lines.
fn tool_value(value: &Value) -> Option<Part> {
    if is_empty(value) {
        return None;
    }
    let Some(text) = text_of(value, 0) else { return Some(Part::Json(pretty(&value.to_string()).into())) };
    match pretty_text(&text) {
        Some(json) => Some(Part::Json(json.into())),
        None => (!text.trim().is_empty()).then(|| output_text(&text)),
    }
}

fn output_text(text: &str) -> Part {
    Part::Text { text: expand_tabs(&plain(text)).into(), tone: Tone::Muted }
}

/// Reads the ways in which tools wrap text. `None` if there is anything else in the value.
fn text_of(value: &Value, depth: usize) -> Option<String> {
    const MAX_DEPTH: usize = 4;
    if depth > MAX_DEPTH {
        return None;
    }
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Array(values) => {
            let parts: Option<Vec<String>> = values.iter().map(|value| text_of(value, depth + 1)).collect();
            Some(parts?.into_iter().filter(|part| !part.is_empty()).collect::<Vec<_>>().join("\n"))
        }
        Value::Object(fields) => {
            let text = |name: &str| fields.get(name).and_then(Value::as_str).map(str::to_owned);
            match fields.get("type").and_then(Value::as_str) {
                Some("text") if fields.get("text").is_some_and(Value::is_string) => return text("text"),
                Some("content") if fields.get("content").is_some_and(Value::is_object) => {
                    return text_of(&fields["content"], depth + 1);
                }
                Some("image") => return Some("[image]".to_owned()),
                Some("resource_link") if fields.contains_key("uri") => return text("uri"),
                Some("resource") => {
                    let resource = fields.get("resource")?;
                    return resource.get("text").or_else(|| resource.get("uri"))?.as_str().map(str::to_owned);
                }
                _ => {}
            }
            let mut names = fields.keys().filter(|name| !matches!(name.as_str(), "isError" | "is_error" | "_meta"));
            match (names.next().map(String::as_str), names.next().map(String::as_str), names.next()) {
                (Some("content"), None, None) => text_of(&fields["content"], depth + 1),
                (Some("content"), Some("structuredContent"), None)
                | (Some("structuredContent"), Some("content"), None) => {
                    let text = text_of(&fields["content"], depth + 1)?;
                    let structured = &fields["structuredContent"];
                    Some(if text.trim().is_empty() && !is_empty(structured) { structured.to_string() } else { text })
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Sets out text that is JSON, or that has a JSON value on each line.
fn pretty_text(text: &str) -> Option<String> {
    let is_json = |text: &str| text.starts_with(['{', '[']) && serde_json::from_str::<IgnoredAny>(text).is_ok();
    let trimmed = text.trim();
    if is_json(trimmed) {
        return Some(pretty(trimmed));
    }
    let lines = || trimmed.lines().map(str::trim).filter(|line| !line.is_empty());
    (trimmed.starts_with(['{', '[']) && lines().all(is_json))
        .then(|| lines().map(pretty).collect::<Vec<_>>().join("\n\n"))
}

/// Puts line breaks and spaces into JSON. Numbers and strings stay exactly as they are.
fn pretty(json: &str) -> String {
    fn break_line(text: &mut String, depth: usize) {
        text.push('\n');
        text.extend(std::iter::repeat_n("  ", depth));
    }
    let mut text = String::with_capacity(json.len() * 2);
    let mut depth = 0;
    let mut characters = json.char_indices().peekable();
    while let Some((start, character)) = characters.next() {
        match character {
            '"' => {
                while let Some((_, character)) = characters.next() {
                    match character {
                        '\\' => _ = characters.next(),
                        '"' => break,
                        _ => {}
                    }
                }
                let end = characters.peek().map_or(json.len(), |(end, _)| *end);
                text.push_str(&json[start..end]);
            }
            '{' | '[' => {
                text.push(character);
                while characters.next_if(|(_, next)| next.is_ascii_whitespace()).is_some() {}
                if let Some((_, end)) = characters.next_if(|(_, next)| matches!(next, '}' | ']')) {
                    text.push(end);
                } else {
                    depth += 1;
                    break_line(&mut text, depth);
                }
            }
            '}' | ']' => {
                depth = depth.saturating_sub(1);
                break_line(&mut text, depth);
                text.push(character);
            }
            ',' => {
                text.push(',');
                break_line(&mut text, depth);
            }
            ':' => text.push_str(": "),
            character if character.is_ascii_whitespace() => {}
            character => text.push(character),
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn work(item: &Value) -> (Work, Arc<TurnItem>) {
        let mut raw = json!({ "id": "1", "threadId": "t", "ordinal": 1, "status": "completed", "updatedAt": "2026-01-02T03:04:05.000Z" });
        raw.as_object_mut().unwrap().extend(item.as_object().unwrap().clone());
        let item = Arc::new(TurnItem::parse(&raw.to_string()).unwrap());
        (Work::new(item.clone(), Some("/code/app")), item)
    }

    fn parts(item: &Value) -> Vec<Part> {
        let (work, item) = work(item);
        assert!(work.has_detail());
        detail(&work, &item, Some("/code/app")).parts
    }

    fn text(text: &str, tone: Tone) -> Part {
        Part::Text { text: text.into(), tone }
    }

    #[test]
    fn json_is_set_out_without_a_change_to_its_values() {
        assert_eq!(
            pretty(r#"{"a":1.50,"b":[],"c":{"d":"x,\"}y"}, "e":[1,2]}"#),
            "{\n  \"a\": 1.50,\n  \"b\": [],\n  \"c\": {\n    \"d\": \"x,\\\"}y\"\n  },\n  \"e\": [\n    1,\n    2\n  ]\n}"
        );
        assert_eq!(pretty_text("{\"a\":1}\n{\"b\":2}").unwrap(), "{\n  \"a\": 1\n}\n\n{\n  \"b\": 2\n}");
        assert_eq!(pretty_text("{not json}"), None);
    }

    #[test]
    fn commands_show_what_they_printed() {
        let (work, item) = work(
            &json!({ "type": "command_execution", "input": " ls\n", "exitCode": 2, "output": "\u{1b}[31mred\u{1b}[0m\r\n10%\r100%\n" }),
        );
        let detail = detail(&work, &item, None);
        assert_eq!(detail.command, Some(CommandLine { input: "ls".into(), exit_code: Some(2) }));
        assert_eq!(detail.parts, [text("red\n100%", Tone::Muted)]);
    }

    #[test]
    fn some_labels_say_it_all() {
        let is_only_label = |item: &Value| work(item).0.is_only_label();
        assert!(is_only_label(&json!({ "type": "system_notice", "message": "The model is busy." })));
        let about = |summary: &str, detail: &str| json!({ "type": "notification", "outcome": "completed", "summary": summary, "detail": detail, "source": { "kind": "command" } });
        assert!(is_only_label(&about(r#"Command "ls" finished"#, "")));
        assert!(!is_only_label(&about(r#"Command "ls" finished"#, "It listed 3 files.")));
        assert!(!is_only_label(&json!({ "type": "command_execution", "input": "ls" })));
    }

    #[test]
    fn files_lose_their_line_numbers() {
        let read = |input: Value, output: Value| {
            let item = json!({ "type": "dynamic_tool", "toolName": "Read", "input": input, "output": output });
            match parts(&item).as_slice() {
                [Part::File(file)] => file.clone(),
                other => panic!("{other:?}"),
            }
        };
        let file = File { path: "app/src/a.rs".into(), text: "one\n\ttwo".into(), first_line: None };
        assert_eq!(read(json!({ "file_path": "/code/app/src/a.rs" }), json!("     1\tone\n     2\t\ttwo\n")), file);
        let part = File { first_line: Some(7), ..file.clone() };
        assert_eq!(
            read(
                json!({ "file_path": "/code/app/src/a.rs", "offset": 7 }),
                json!([{ "type": "text", "text": "7\tone\n8\t\ttwo" }])
            ),
            part
        );
        let output = json!({ "type": "text", "file": { "filePath": "/code/app/src/a.rs", "content": "one\n\ttwo", "numLines": 2, "startLine": 1, "totalLines": 2 } });
        assert_eq!(read(json!({ "file_path": "/code/app/src/a.rs" }), output), file);
    }

    #[test]
    fn tools_show_what_they_got_and_returned() {
        let item = json!({
            "type": "dynamic_tool",
            "toolName": "lookup",
            "input": { "query": "cats", "limit": 3 },
            "output": { "content": [{ "type": "text", "text": "{\"found\":true}" }] },
        });
        let argument = |name: &str, value: &str| Part::Argument { name: name.into(), value: value.into() };
        assert_eq!(
            parts(&item),
            [argument("query", "cats"), argument("limit", "3"), Part::Json("{\n  \"found\": true\n}".into())]
        );
    }

    #[test]
    fn edits_name_files_that_the_line_does_not() {
        let one = json!({ "type": "file_change", "fileName": "/code/app/src/a.rs", "additions": 3, "deletions": 1 });
        assert_eq!(parts(&one), [Part::Changes { additions: 3, deletions: 1 }]);
        let two = json!({ "type": "file_change", "fileName": "2 files", "changes": [{ "path": "/code/app/a" }, { "path": "/code/app/b", "operation": "add" }] });
        assert_eq!(parts(&two), [text("update app/a\nadd app/b", Tone::Bright)]);
    }

    #[test]
    fn escape_codes_end_where_they_should() {
        assert_eq!(plain("\u{1b}]0;title\u{7}a\u{1b}[1;32mb\u{1b}[Kc"), "abc");
        assert_eq!(plain("a\u{1b}"), "a");
        assert_eq!(plain("a\u{1b}[31"), "a");
        assert_eq!(plain("abc\u{8}\u{8}d"), "ad");
    }
}
