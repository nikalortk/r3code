//! What R3 Code itself remembers between two starts.

use std::{
    env, fs, io,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use crate::groups::Filter;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Preferences {
    pub sidebar_open: bool,
    /// Without one, the sidebar is as wide as usual.
    pub sidebar_width: Option<f32>,
    /// What the sidebar lists.
    pub filter: Filter,
    /// Of the terminals below a thread.
    pub drawer_height: Option<f32>,
    /// Of the panel next to a thread.
    pub panel_width: Option<f32>,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            sidebar_open: true,
            sidebar_width: None,
            filter: Filter::default(),
            drawer_height: None,
            panel_width: None,
        }
    }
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
            let preferences =
                Preferences { sidebar_open, sidebar_width, filter, drawer_height: sidebar_width, panel_width: None };
            preferences.write(&file).unwrap();
            assert_eq!(Preferences::read(&file), preferences);
        }
        fs::write(&file, r#"{"sidebarOpen":false}"#).unwrap();
        let older = Preferences { sidebar_open: false, ..Preferences::default() };
        assert_eq!(Preferences::read(&file), older, "an older file");
        for broken in ["", "{}", r#"{"sidebarOpen":3}"#] {
            fs::write(&file, broken).unwrap();
            assert_eq!(Preferences::read(&file), Preferences::default(), "{broken}");
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
