//! What R3 Code itself remembers between two starts.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::groups::Filter;
use crate::usage::{Metric, Period, Provider};

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub sidebar_open: bool,
    /// Without one, the sidebar is as wide as usual.
    pub sidebar_width: Option<f32>,
    /// What the sidebar lists.
    pub filter: Filter,
    /// What the usage page showed last.
    pub usage: UsagePreferences,
}

impl Default for Preferences {
    fn default() -> Self {
        Self { sidebar_open: true, sidebar_width: None, filter: Filter::default(), usage: UsagePreferences::default() }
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
    fn preferences_outlast_a_restart() {
        let folder = env::temp_dir().join(format!("r3code-preferences-{}", std::process::id()));
        let file = folder.join("r3code/preferences.json");
        assert!(Preferences::read(&file).sidebar_open, "the first start shows everything");
        for (sidebar_open, sidebar_width) in [(false, None), (true, Some(312.5))] {
            let filter = Filter { projects: vec!["p".into()], excluded_environments: vec!["e".into()] };
            let usage = UsagePreferences {
                metric: Metric::Tokens,
                period: Period::Week,
                hidden_providers: vec![Provider::Codex],
            };
            let preferences = Preferences { sidebar_open, sidebar_width, filter, usage };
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
