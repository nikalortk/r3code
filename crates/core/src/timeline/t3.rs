//! Reads calls of T3 Code's own tools, which name what they did instead of a tool name.

use rustc_hash::FxHashSet;
use serde_json::Value;

use super::{
    Icon,
    t3_table::{PHRASES, TOOLS},
    work::Status,
};

/// How one T3 tool's calls read.
#[derive(Debug, PartialEq)]
pub struct Tool {
    pub name: &'static str,
    /// "Link", "Linking" and "Linked".
    pub verbs: [&'static str; 3],
    pub object: &'static str,
    /// Which [`Phrases`] sum up several calls.
    pub summary: &'static str,
    pub icon: Icon,
}

/// How several calls read together, for one thing and for more.
pub struct Phrases {
    pub summary: &'static str,
    pub count: Count,
    pub done: [&'static str; 2],
    pub tried: [&'static str; 2],
}

/// What the number in a phrase counts.
pub enum Count {
    Calls,
    /// Different values of this field, in the result or else in the arguments.
    Distinct(&'static str),
    /// The number a batch reports in this field. A call about a single pull request counts once.
    PullRequests(&'static str),
}

/// One call, as the summaries need it.
#[derive(Clone, Copy)]
pub struct Call<'a> {
    pub input: &'a Value,
    pub output: &'a Value,
    pub status: Option<Status>,
}

fn table_tool(name: &str) -> Option<&'static Tool> {
    TOOLS.binary_search_by(|tool| tool.name.cmp(name)).ok().map(|index| &TOOLS[index])
}

fn is_server(name: &str) -> bool {
    ["t3-code", "t3_code", "t3code", "t3-code-direct", "t3_code_direct"]
        .iter()
        .any(|server| server.eq_ignore_ascii_case(name))
}

/// Providers spell a tool as `mcp__t3-code__name`, `t3-code.name` or plain `name`.
fn tool_name(label: &str) -> &str {
    let label = label.trim();
    let label = ["completed", "complete"]
        .iter()
        .find_map(|word| label.strip_suffix(word).filter(|rest| rest.ends_with(char::is_whitespace)))
        .map_or(label, str::trim_end);
    if let Some((server, tool)) = label.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
        return if is_server(server) { tool } else { "" };
    }
    let server_end = label.find(['.', ':', '/', '·', ' ']);
    if let Some(end) = server_end
        && is_server(&label[..end])
    {
        return label[end..].trim_start_matches(['.', ':', '/', '·', ' ']);
    }
    ["t3-code__", "t3_code__", "t3code__", "t3-code_", "t3_code_", "t3code_", "t3-code-", "t3_code-"]
        .iter()
        .find_map(|prefix| label.strip_prefix(prefix))
        .unwrap_or(label)
}

/// Finds the T3 tool a call used. Tools with an `action` argument read as that action.
pub fn resolve(name: &str, input: &Value) -> Option<&'static Tool> {
    let tool = table_tool(tool_name(name))?;
    let field = |key: &str| input.get(key).or_else(|| input.get("args")?.get(key));
    match tool.name {
        "pull_request_list" if field("query").and_then(Value::as_str).is_some_and(|query| !query.trim().is_empty()) => {
            const SEARCH: Tool = Tool {
                name: "pull_request_list",
                verbs: ["Search", "Searching", "Searched"],
                object: "pull requests",
                summary: "search-repo-prs",
                icon: Icon::PullRequest,
            };
            return Some(&SEARCH);
        }
        "t3_mcp_server_update" if input.get("server").is_some_and(Value::is_null) => {
            const REMOVE: Tool = Tool {
                name: "t3_mcp_server_update",
                verbs: ["Remove", "Removing", "Removed"],
                object: "an MCP server",
                summary: "mcp-server-remove",
                icon: Icon::T3,
            };
            return Some(&REMOVE);
        }
        "t3_thread_configure" if input.is_object() && field("modelSelection").is_none() => {
            return table_tool("t3_thread_configuration").or(Some(tool));
        }
        "schedule_task" if field("scheduledTaskId").is_some_and(|id| !id.is_null()) => {
            return table_tool("update_scheduled_task").or(Some(tool));
        }
        _ => {}
    }
    let action = input.get("action").and_then(Value::as_str);
    let of_action = action.and_then(|action| match tool.name {
        "preview_act" => table_tool(&format!("preview_{action}")),
        "t3_queue" => table_tool(&format!("t3_queue_{action}")),
        "t3_pending_request" => table_tool(&format!("t3_pending_request_{action}")),
        "t3_thread_transfer" => table_tool(match action {
            "fork" => "t3_thread_fork",
            "merge_back" => "t3_thread_merge_back",
            _ => "t3_thread_transfers",
        }),
        _ => None,
    });
    Some(of_action.unwrap_or(tool))
}

/// A tool's result, unwrapped from the envelopes providers put around it.
fn read_result(value: &Value, depth: u8) -> (Option<std::borrow::Cow<'_, Value>>, bool) {
    use std::borrow::Cow;
    let owned =
        |(data, failed): (Option<Cow<'_, Value>>, bool)| (data.map(|data| Cow::Owned(data.into_owned())), failed);
    match value {
        _ if depth > 4 => (None, false),
        Value::String(text) => match serde_json::from_str::<Value>(text) {
            Ok(parsed) => owned(read_result(&parsed, depth + 1)),
            Err(_) => (None, false),
        },
        Value::Array(blocks) => blocks.iter().fold((None, false), |(data, failed), block| {
            let text = block.get("text").or_else(|| block.get("content")?.get("text")).unwrap_or(&Value::Null);
            let (found, block_failed) = read_result(text.get("text").unwrap_or(text), depth + 1);
            (data.or(found), failed || block_failed)
        }),
        Value::Object(fields) => {
            let is_true = |key: &str| fields.get(key).and_then(Value::as_bool) == Some(true);
            let tag = fields.get("_tag").and_then(Value::as_str).unwrap_or_default();
            let failed = is_true("isError")
                || is_true("is_error")
                || tag.ends_with("Error")
                || tag.ends_with("Failure")
                || fields.get("error").is_some_and(|error| !error.is_null());
            match fields.get("structuredContent").or_else(|| fields.get("content")) {
                Some(content) => {
                    let (data, content_failed) = read_result(content, depth + 1);
                    (data, failed || content_failed)
                }
                None => (Some(Cow::Borrowed(value)), failed),
            }
        }
        _ => (None, false),
    }
}

/// MCP errors can come back as data of a call the provider calls completed.
pub fn result_failed(output: &Value) -> bool {
    read_result(output, 0).1
}

/// The fields of a result that is an object.
pub fn result_data(output: &Value) -> Option<std::borrow::Cow<'_, Value>> {
    let (data, failed) = read_result(output, 0);
    data.filter(|_| !failed)
}

/// "Linked a pull request", or "Linked PR #12" when the call names it.
pub fn sentence(tool: &Tool, status: Option<Status>, input: &Value, output: &Value) -> String {
    if status == Some(Status::Completed)
        && let Some(outcome) = unexpected_outcome(tool, input, output)
    {
        return outcome;
    }
    let number = input.get("number").and_then(Value::as_u64).or_else(|| {
        let url = input.get("url")?.as_str()?;
        url.split_once("/pull/")?.1.split(|c: char| !c.is_ascii_digit()).next()?.parse().ok()
    });
    let names_one = matches!(tool.summary, "link-pr" | "unlink-pr" | "watch-pr" | "unwatch-pr");
    let object = match number.filter(|number| names_one && *number > 0) {
        Some(number) => format!("PR #{number}"),
        None => tool.object.to_owned(),
    };
    let [base, running, completed] = tool.verbs;
    match status {
        Some(Status::Completed) => format!("{completed} {object}"),
        Some(Status::Failed) => format!("Failed to {} {object}", lower_first(base)),
        Some(Status::Declined) => format!("Declined to {} {object}", lower_first(base)),
        Some(Status::Stopped) => format!("Stopped {} {object}", lower_first(running)),
        _ => format!("{running} {object}"),
    }
}

/// A past tense is wrong when the call reports something else, such as a pull request that
/// already existed.
fn unexpected_outcome(tool: &Tool, input: &Value, output: &Value) -> Option<String> {
    let (data, _) = read_result(output, 0);
    let is_false = |key: &str| data.as_ref().and_then(|data| data.get(key)).and_then(Value::as_bool) == Some(false);
    let contradicted = match tool.summary {
        "watch-pr" => is_false("watching"),
        "create-pr" => is_false("created"),
        "merge-pr" => match data.as_ref().and_then(|data| data.get("state")).and_then(Value::as_str) {
            Some(state) => state != "merged",
            None => input.get("auto").and_then(Value::as_bool) == Some(true),
        },
        _ => false,
    };
    contradicted.then(|| summarize(tool.summary, &[Call { input, output, status: Some(Status::Completed) }]).0)
}

fn phrase([one, many]: [&str; 2], count: usize) -> String {
    (if count == 1 { one } else { many }).replace("{}", &count.to_string())
}

/// Sums up calls that share a [`Tool::summary`], and says whether any failed.
pub fn summarize(summary: &str, calls: &[Call]) -> (String, bool) {
    let results: Vec<_> = calls
        .iter()
        .map(|call| {
            let (output, failed) = read_result(call.output, 0);
            let status = if failed { Some(Status::Failed) } else { call.status };
            (read_result(call.input, 0).0, output, status)
        })
        .collect();
    let any_failed = results.iter().any(|(_, _, status)| matches!(status, Some(Status::Failed | Status::Declined)));
    let done = results.iter().any(|(_, _, status)| *status == Some(Status::Completed));
    let selected: Vec<_> =
        results.iter().filter(|(_, _, status)| !done || *status == Some(Status::Completed)).collect();
    let Ok(index) = PHRASES.binary_search_by(|phrases| phrases.summary.cmp(summary)) else {
        return (format!("Used {} tools", calls.len()), any_failed);
    };
    let phrases = &PHRASES[index];
    let contradicted = |matches: &dyn Fn(&Value, Option<&Value>) -> bool| {
        selected
            .iter()
            .filter(|(input, output, _)| output.as_deref().is_some_and(|output| matches(output, input.as_deref())))
            .count()
    };
    // Calls that worked, but did not do what their name says.
    let special = match summary {
        "watch-pr" => {
            let count = contradicted(&|output, _| output.get("watching") == Some(&Value::Bool(false)));
            (count, ["Did not watch {} pull request", "Did not watch {} pull requests"])
        }
        "create-pr" => {
            let count = contradicted(&|output, _| output.get("created") == Some(&Value::Bool(false)));
            (count, ["Found {} open pull request", "Found {} open pull requests"])
        }
        "merge-pr" => {
            let count = contradicted(&|output, input| match output.get("state").and_then(Value::as_str) {
                Some(state) => state != "merged",
                None => input.and_then(|input| input.get("auto")) == Some(&Value::Bool(true)),
            });
            (count, ["Queued {} pull request to merge", "Queued {} pull requests to merge"])
        }
        _ => (0, ["", ""]),
    };
    if done && special.0 > 0 {
        let rest = selected.len() - special.0;
        let label = phrase(special.1, special.0);
        let label = if rest == 0 { label } else { format!("{}, {}", phrase(phrases.done, rest), lower_first(&label)) };
        return (label, any_failed);
    }
    let count = match phrases.count {
        Count::Calls => selected.len(),
        Count::Distinct(key) => {
            let mut unnamed = 0;
            let mut names = FxHashSet::default();
            for (input, output, _) in &selected {
                let name = |value: &Option<std::borrow::Cow<'_, Value>>| {
                    value.as_ref()?.get(key)?.as_str().filter(|name| !name.trim().is_empty()).map(str::to_owned)
                };
                match name(output).or_else(|| name(input)) {
                    Some(name) => _ = names.insert(name),
                    None => unnamed += 1,
                }
            }
            names.len() + unnamed
        }
        Count::PullRequests(key) => selected
            .iter()
            .map(|(_, output, _)| output.as_ref().and_then(|output| output.get(key)?.as_u64()).unwrap_or(1) as usize)
            .sum(),
    };
    (phrase(if done { phrases.done } else { phrases.tried }, count), any_failed)
}

pub fn lower_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_lowercase().chain(chars).collect()).unwrap_or_default()
}

pub fn upper_first(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn tables_are_sorted_and_complete() {
        assert!(TOOLS.is_sorted_by(|a, b| a.name < b.name));
        assert!(PHRASES.is_sorted_by(|a, b| a.summary < b.summary));
        for tool in TOOLS {
            assert!(PHRASES.iter().any(|phrases| phrases.summary == tool.summary), "{}", tool.name);
        }
    }

    #[test]
    fn finds_tools_by_every_spelling() {
        let name = |label: &str| resolve(label, &Value::Null).map(|tool| tool.name);
        for label in [
            "mcp__t3-code__link_pull_request",
            "t3-code.link_pull_request",
            "t3_code · link_pull_request",
            "t3-code_link_pull_request",
            "link_pull_request",
            "link_pull_request completed",
        ] {
            assert_eq!(name(label), Some("link_pull_request"), "{label}");
        }
        assert_eq!(name("mcp__other__link_pull_request"), None);
        assert_eq!(name("Bash"), None);
        assert_eq!(resolve("t3_thread_transfer", &json!({"action": "fork"})).unwrap().name, "t3_thread_fork");
        assert_eq!(resolve("pull_request_list", &json!({"query": "x"})).unwrap().verbs[2], "Searched");
    }

    #[test]
    fn sentences_follow_the_outcome() {
        let link = resolve("link_pull_request", &Value::Null).unwrap();
        let input = json!({"url": "https://github.com/a/b/pull/12"});
        assert_eq!(sentence(link, Some(Status::Completed), &input, &Value::Null), "Linked PR #12");
        assert_eq!(sentence(link, Some(Status::InProgress), &Value::Null, &Value::Null), "Linking a pull request");
        assert_eq!(sentence(link, Some(Status::Failed), &Value::Null, &Value::Null), "Failed to link a pull request");
        let create = resolve("pull_request_create", &Value::Null).unwrap();
        let existing = json!([{"type": "text", "text": "{\"created\":false}"}]);
        assert_eq!(sentence(create, Some(Status::Completed), &Value::Null, &existing), "Found 1 open pull request");
    }

    #[test]
    fn summaries_count_what_was_worked_on() {
        let first = json!({"taskId": "a"});
        let second = json!({"taskId": "b"});
        let call = |output, status| Call { input: &Value::Null, output, status: Some(status) };
        let calls =
            [call(&first, Status::Completed), call(&first, Status::Completed), call(&second, Status::Completed)];
        assert_eq!(summarize("delegate", &calls), ("Delegated 2 tasks".into(), false));
        assert_eq!(
            summarize("delegate", &[call(&Value::Null, Status::Failed)]),
            ("Tried to delegate 1 task".into(), true)
        );
        let error = json!({"isError": true, "content": []});
        assert!(result_failed(&error));
        assert!(summarize("html-preview", &[call(&error, Status::Completed)]).1);
    }
}
