//! What R3 Code itself remembers between two starts.

use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    sync::Arc,
};

use serde::{Deserialize, Serialize};

use crate::{
    browser::address,
    groups::Filter,
    model::Id,
    time::Ts,
    usage::{Metric, Period, Provider},
};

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
    /// The web pages that the user went to, for each project. The last one comes first.
    pub visits: BTreeMap<Id, Vec<Visit>>,
}

/// A web page that the user went to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Visit {
    pub url: Arc<str>,
    pub at: Ts,
}

/// Searches from longer ago are forgotten.
const KEPT_SEARCHES: usize = 10;
const KEPT_VISITS: usize = 10;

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
            visits: BTreeMap::new(),
        }
    }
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

    /// Puts a page before all others of its project. Names and passwords are left out.
    pub fn remember_visit(&mut self, project: &Id, url: &str, at: Ts) {
        let Some(url) = address::without_credentials(url) else { return };
        let visits = self.visits.entry(project.clone()).or_default();
        visits.retain(|visit| *visit.url != *url);
        visits.insert(0, Visit { url: url.into(), at });
        visits.truncate(KEPT_VISITS);
    }

    pub fn forget_visit(&mut self, project: &Id, url: &str) {
        if let Some(visits) = self.visits.get_mut(project) {
            visits.retain(|visit| *visit.url != *url);
        }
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
    fn each_project_has_its_own_visits() {
        let mut preferences = Preferences::default();
        let (one, other): (Id, Id) = ("one".into(), "other".into());
        for (at, url) in ["http://a/", "https://me:secret@b.c/d", "http://a/"].into_iter().enumerate() {
            preferences.remember_visit(&one, url, Ts(at as i64));
        }
        preferences.remember_visit(&other, "nonsense", Ts(0));
        let urls = |preferences: &Preferences| {
            preferences.visits[&one].iter().map(|visit| visit.url.to_string()).collect::<Vec<_>>()
        };
        assert_eq!(urls(&preferences), ["http://a/", "https://b.c/d"]);
        assert!(!preferences.visits.contains_key(&other));
        preferences.forget_visit(&one, "http://a/");
        assert_eq!(urls(&preferences), ["https://b.c/d"]);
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
                visits: BTreeMap::from([("p".into(), vec![Visit { url: "http://a/".into(), at: Ts(5) }])]),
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
