//! What R3 Code itself remembers between two starts.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::groups::Filter;
use crate::pull_request::{conversation, model::MergeMethod};
use crate::usage::{Metric, Period, Provider};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub sidebar_open: bool,
    /// Without one, the sidebar is as wide as usual.
    pub sidebar_width: Option<f32>,
    /// What the sidebar lists.
    pub filter: Filter,
    /// What the user searched for, the last one first.
    pub searches: Vec<Arc<str>>,
    /// Of the terminals below a thread.
    pub drawer_height: Option<f32>,
    /// Of the panel next to a thread.
    pub panel_width: Option<f32>,
    /// Whether the files of the folder show next to an open one.
    pub explorer_open: bool,
    pub explorer_width: Option<f32>,
    /// Whether Markdown files show as they are meant to look.
    pub markdown_rendered: bool,
    /// Whether long lines of files go on below.
    pub word_wrap: bool,
    /// What the usage page showed last.
    pub usage: UsagePreferences,
    /// How pull requests show.
    pub pull_requests: PullRequestPreferences,
}

/// Searches from longer ago are forgotten.
const KEPT_SEARCHES: usize = 10;

impl Default for Preferences {
    fn default() -> Self {
        Self {
            sidebar_open: true,
            sidebar_width: None,
            filter: Filter::default(),
            searches: Vec::new(),
            drawer_height: None,
            panel_width: None,
            explorer_open: true,
            explorer_width: None,
            markdown_rendered: true,
            word_wrap: true,
            usage: UsagePreferences::default(),
            pull_requests: PullRequestPreferences::default(),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PullRequestPreferences {
    /// How the user merged last.
    pub merge_method: MergeMethod,
    /// The newest comments and events come first, unless this is set.
    pub oldest_first: bool,
    pub filter: conversation::Filter,
    pub wraps_lines: bool,
    /// Shows the old and the new version of a file next to each other.
    pub splits_changes: bool,
    pub hides_tests: bool,
    pub shows_file_tree: bool,
    /// How wide the user made it.
    pub file_tree_width: Option<f32>,
}

/// As T3 Code's usage page remembers it.
#[derive(Clone, Debug, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct UsagePreferences {
    #[serde(deserialize_with = "forgiving")]
    pub metric: Metric,
    #[serde(deserialize_with = "forgiving")]
    pub period: Period,
    /// Providers left out of the page.
    #[serde(deserialize_with = "crate::usage::known")]
    pub hidden_providers: Vec<Provider>,
}

/// A value a later version wrote reads as the default.
fn forgiving<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(crate::model::lenient(deserializer)?.unwrap_or_default())
}

impl Preferences {
    /// Without a file that can be read, everything is as on the first start.
    pub fn load() -> Self {
        Self::read(&file())
    }

    pub fn store(&self) -> io::Result<()> {
        self.write(&file())
    }

    /// Puts a search before all others. Returns whether that is a change.
    pub fn remember_search(&mut self, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() || self.searches.first().is_some_and(|last| **last == *query) {
            return false;
        }
        self.searches.retain(|other| **other != *query);
        self.searches.insert(0, query.into());
        self.searches.truncate(KEPT_SEARCHES);
        true
    }

    fn read(file: &Path) -> Self {
        fs::read(file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
    }

    fn write(&self, file: &Path) -> io::Result<()> {
        if let Some(folder) = file.parent() {
            fs::create_dir_all(folder)?;
        }
        // Never half written, even if the app ends meanwhile.
        let new = file.with_extension("new");
        fs::write(&new, serde_json::to_vec(self)?)?;
        fs::rename(new, file)
    }
}

fn file() -> PathBuf {
    folder().join("preferences.json")
}

/// Where R3 Code keeps its own files.
pub(crate) fn folder() -> PathBuf {
    let config = env::var_os("XDG_CONFIG_HOME").filter(|path| !path.is_empty()).map(PathBuf::from);
    let home = || env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    config.unwrap_or_else(|| home().join(".config")).join("r3code")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_last_searches_are_remembered() {
        let mut preferences = Preferences::default();
        for query in ["a", " b ", "a", "a", "", "  "] {
            preferences.remember_search(query);
        }
        assert_eq!(preferences.searches, ["a".into(), "b".into()]);
        for query in 0..20 {
            assert!(preferences.remember_search(&query.to_string()));
        }
        assert_eq!((&*preferences.searches[0], preferences.searches.len()), ("19", 10));
    }

    #[test]
    fn preferences_outlast_a_restart() {
        let folder = env::temp_dir().join(format!("r3code-preferences-{}", std::process::id()));
        let file = folder.join("r3code/preferences.json");
        assert!(Preferences::read(&file).sidebar_open, "the first start shows everything");
        for (sidebar_open, sidebar_width) in [(false, None), (true, Some(312.5))] {
            let filter = Filter { projects: vec!["p".into()], excluded_environments: vec!["e".into()] };
            let searches = vec!["sidebar".into()];
            let usage = UsagePreferences {
                metric: Metric::Tokens,
                period: Period::Week,
                hidden_providers: vec![Provider::Codex],
            };
            let preferences = Preferences {
                sidebar_open,
                sidebar_width,
                filter,
                searches,
                drawer_height: sidebar_width,
                panel_width: None,
                explorer_open: !sidebar_open,
                explorer_width: sidebar_width,
                markdown_rendered: sidebar_open,
                word_wrap: false,
                usage,
                pull_requests: PullRequestPreferences {
                    merge_method: MergeMethod::Squash,
                    oldest_first: true,
                    filter: conversation::Filter { bots: true, resolved: false },
                    wraps_lines: true,
                    splits_changes: true,
                    hides_tests: false,
                    shows_file_tree: true,
                    file_tree_width: Some(240.),
                },
            };
            preferences.write(&file).unwrap();
            assert_eq!(Preferences::read(&file), preferences);
        }
        fs::write(&file, r#"{"sidebarOpen":false}"#).unwrap();
        let older = Preferences { sidebar_open: false, ..Preferences::default() };
        assert_eq!(Preferences::read(&file), older, "an older file");
        fs::write(&file, r#"{"usage":{"metric":"later","period":"week","hiddenProviders":["claude","later"]}}"#)
            .unwrap();
        let usage =
            UsagePreferences { metric: Metric::Limits, period: Period::Week, hidden_providers: vec![Provider::Claude] };
        assert_eq!(Preferences::read(&file).usage, usage, "a newer file");
        for broken in ["", "{}", r#"{"sidebarOpen":3}"#] {
            fs::write(&file, broken).unwrap();
            assert_eq!(Preferences::read(&file), Preferences::default(), "{broken}");
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
