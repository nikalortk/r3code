//! What the line of a subagent says.

use std::sync::Arc;

use regex_lite::Regex;

use crate::{
    markdown::plain_text,
    model::{ItemStatus, Subagent, SubagentRecord, TurnItem},
    time::Ts,
};

#[derive(Clone, Debug, PartialEq)]
pub struct Agent {
    pub title: Arc<str>,
    /// What it reported last, in one line.
    pub detail: Option<Arc<str>>,
    pub status: ItemStatus,
    pub started_at: Option<Ts>,
    pub completed_at: Option<Ts>,
}

impl Agent {
    /// The thread keeps a record of every subagent, which is newer than the item that started it.
    pub fn new(item: &TurnItem, subagent: &Subagent, record: Option<&SubagentRecord>) -> Self {
        const LONGEST: usize = 2048;
        let status = record.map_or(item.status, |record| record.status);
        let text = |newer: Option<&Arc<str>>, older: Option<&Arc<str>>| {
            newer.or(older).map(|text| text.trim()).filter(|text| !text.is_empty()).map(str::to_owned)
        };
        let result = text(record.and_then(|record| record.result.as_ref()), subagent.result.as_ref());
        let progress = text(record.and_then(|record| record.progress.as_ref()), subagent.progress.as_ref());
        let detail = if is_settled(status) { result.or(progress) } else { progress.or(result) };
        let title = title(item.title.as_deref().filter(|title| !title.is_empty()).unwrap_or("Subagent"));
        let detail = detail
            .filter(|detail| !detail.to_ascii_lowercase().starts_with("child task ended with status"))
            .map(|detail| plain_text(&detail[..detail.floor_char_boundary(LONGEST)]))
            .filter(|detail| !detail.is_empty() && *detail != title);
        Self {
            title: title.into(),
            detail: detail.map(Into::into),
            status,
            started_at: record.and_then(|record| record.started_at).or(item.started_at),
            completed_at: record.and_then(|record| record.completed_at).or(item.completed_at),
        }
    }

    /// Whether nothing more will come from it.
    pub fn is_settled(&self) -> bool {
        is_settled(self.status)
    }

    /// "2m 05s" of work so far, or in total.
    pub fn elapsed(&self, now: Ts) -> Option<String> {
        let end = if self.is_settled() || self.status == ItemStatus::Idle { self.completed_at? } else { now };
        let seconds = (end.0 - self.started_at?.0).max(0) / 1000;
        Some(match (seconds / 3600, seconds / 60 % 60, seconds % 60) {
            (0, 0, seconds) => format!("{seconds}s"),
            (0, minutes, seconds) => format!("{minutes}m {seconds:02}s"),
            (hours, minutes, _) => format!("{hours}h {minutes:02}m"),
        })
    }
}

fn is_settled(status: ItemStatus) -> bool {
    matches!(status, ItemStatus::Completed | ItemStatus::Failed | ItemStatus::Cancelled | ItemStatus::Interrupted)
}

/// Codex names its subagents by paths such as "/root/fix_the_tests".
fn title(title: &str) -> String {
    let prefix = "subagent:";
    let title = match title.get(..prefix.len()) {
        Some(start) if start.eq_ignore_ascii_case(prefix) => title[prefix.len()..].trim_start(),
        _ => title,
    };
    let path = Regex::new(r"^/root/(?:[^/]+/)*([^/]+)/?$")
        .ok()
        .and_then(|path| Some(path.captures(title)?.get(1)?.as_str().to_owned()));
    let Some(name) = path else { return title.to_owned() };
    let words: Vec<String> = name
        .split(|character: char| character == '_' || character.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut letters = word.chars();
            letters.next().into_iter().flat_map(char::to_uppercase).chain(letters).collect()
        })
        .collect();
    if words.is_empty() { title.to_owned() } else { words.join(" ") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ItemBody;

    fn agent(fields: &str, record: Option<&str>) -> Agent {
        let base = r#""id":"i","ordinal":3,"updatedAt":"2026-12-31T11:07:54.123Z","type":"subagent","subagentId":"s","startedAt":"2026-12-31T11:00:00.000Z""#;
        let item = TurnItem::parse(&format!("{{{base},{fields}}}")).unwrap();
        let record: Option<SubagentRecord> =
            record.map(|record| serde_json::from_str(&format!(r#"{{"id":"s",{record}}}"#)).unwrap());
        let ItemBody::Subagent(subagent) = &item.body else { panic!("not a subagent") };
        Agent::new(&item, subagent, record.as_ref())
    }

    #[test]
    fn agents_say_what_they_last_did() {
        let running =
            agent(r#""status":"running","title":"Subagent: Look around","progress":"**Reading** files\n- one""#, None);
        assert_eq!((&*running.title, running.detail.as_deref()), ("Look around", Some("Reading files one")));
        assert_eq!(running.elapsed(Ts(running.started_at.unwrap().0 + 125_000)).as_deref(), Some("2m 05s"));
        let record = r#""status":"completed","result":"All done.","completedAt":"2026-12-31T12:03:00.000Z""#;
        let done =
            agent(r#""status":"running","title":"/root/tasks/fix_the_tests","progress":"Reading""#, Some(record));
        assert_eq!((&*done.title, done.detail.as_deref()), ("Fix The Tests", Some("All done.")));
        assert_eq!(done.elapsed(Ts::now()).as_deref(), Some("1h 03m"));
    }
}
