//! The list of projects and threads, kept current by `orchestration.subscribeShell`.

use std::{borrow::Cow, collections::BTreeMap, sync::Arc};

use serde::Deserialize;
use serde_json::value::RawValue;

use crate::model::{Host, Id, Key, Project, ThreadShell, nullable};

/// Projects and threads at one point in time. Cheap to clone and hand to another thread.
#[derive(Clone, Debug, Default)]
pub struct Shell {
    pub projects: Vec<Arc<Project>>,
    pub threads: Vec<Arc<ThreadShell>>,
}

impl Shell {
    /// What several environments have together.
    pub fn merged<'a>(shells: impl IntoIterator<Item = &'a Self>) -> Self {
        let mut merged = Self::default();
        for shell in shells {
            merged.projects.extend_from_slice(&shell.projects);
            merged.threads.extend_from_slice(&shell.threads);
        }
        merged
    }

    pub fn project(&self, key: &Key) -> Option<&Arc<Project>> {
        self.projects.iter().find(|project| project.id == key.id && project.host == key.host)
    }

    pub fn thread(&self, key: &Key) -> Option<&Arc<ThreadShell>> {
        self.threads.iter().find(|thread| thread.id == key.id && thread.host == key.host)
    }

    pub fn project_of(&self, thread: &ThreadShell) -> Option<&Arc<Project>> {
        let id = thread.project_id.as_ref()?;
        self.projects.iter().find(|project| project.id == *id && project.host == thread.host)
    }

    /// The folder a thread works in: its own worktree or its project's folder.
    pub fn folder(&self, thread: &Key) -> Option<&Arc<str>> {
        let thread = self.thread(thread)?;
        let root = || Some(&self.project_of(thread)?.workspace_root);
        thread.worktree_path.as_ref().or_else(root).filter(|folder| !folder.is_empty())
    }
}

/// What an update did to the state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applied {
    Unchanged,
    Changed,
    /// The update builds on something this client never received. Subscribe again.
    OutOfSync,
}

/// The server resolves a repository later than it announces the project.
fn keep_identity(project: &mut Project, known: &Project) {
    if project.repository_identity.is_none() && project.workspace_root == known.workspace_root {
        project.repository_identity.clone_from(&known.repository_identity);
    }
}

type RawFields = BTreeMap<String, Box<RawValue>>;

#[derive(Default)]
pub struct ShellState {
    /// The environment that all of this is from.
    host: Host,
    sequence: u64,
    shell: Shell,
    /// Each thread's fields as sent, because patches replace single fields.
    raw_threads: Vec<RawFields>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawUpdate<'a> {
    #[serde(borrow)]
    kind: Cow<'a, str>,
    #[serde(default)]
    sequence: Option<u64>,
    #[serde(default, borrow)]
    snapshot: Option<&'a RawValue>,
    /// Marks a snapshot that only tells which repositories some projects belong to.
    #[serde(default)]
    resolved_repository_identity_roots: Option<Vec<Arc<str>>>,
    #[serde(default, borrow)]
    project: Option<&'a RawValue>,
    #[serde(default)]
    project_id: Option<Id>,
    #[serde(default, borrow)]
    location: Option<Cow<'a, str>>,
    #[serde(default, borrow)]
    thread: Option<&'a RawValue>,
    #[serde(default)]
    thread_id: Option<Id>,
    #[serde(default, borrow)]
    patch: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawSnapshot<'a> {
    snapshot_sequence: u64,
    #[serde(default, borrow, deserialize_with = "nullable")]
    projects: Vec<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "nullable")]
    threads: Vec<&'a RawValue>,
}

fn parse<'a, T: Deserialize<'a>>(raw: &'a RawValue) -> Option<T> {
    serde_json::from_str(raw.get()).ok()
}

impl ShellState {
    pub fn new(host: Host) -> Self {
        Self { host, ..Self::default() }
    }

    fn read_thread(&self, fields: &RawFields) -> Option<ThreadShell> {
        let thread: ThreadShell = serde_json::from_str(&serde_json::to_string(fields).ok()?).ok()?;
        Some(ThreadShell { host: self.host, ..thread })
    }

    pub fn shell(&self) -> &Shell {
        &self.shell
    }

    /// Applies one item of the subscription.
    pub fn apply(&mut self, raw: &str) -> Applied {
        let Ok(update) = serde_json::from_str::<RawUpdate>(raw) else {
            return Applied::Unchanged;
        };
        match &*update.kind {
            "snapshot" => {
                return match (update.snapshot, update.resolved_repository_identity_roots) {
                    (Some(raw), None) => self.replace(raw.get()),
                    (Some(raw), Some(roots)) => self.identify_projects(raw.get(), &roots),
                    (None, _) => Applied::Unchanged,
                };
            }
            "snapshot-required" => return Applied::OutOfSync,
            "synchronized" => return Applied::Unchanged,
            _ => {}
        }
        if let Some(sequence) = update.sequence {
            if sequence <= self.sequence {
                return Applied::Unchanged;
            }
            self.sequence = sequence;
        }
        let archived = update.location.as_deref().is_some_and(|location| location != "active");
        match &*update.kind {
            "project.updated" => {
                update.project.and_then(parse).map_or(Applied::Unchanged, |project| self.upsert_project(project))
            }
            "project.removed" => {
                let before = self.shell.projects.len();
                self.shell.projects.retain(|project| Some(&project.id) != update.project_id.as_ref());
                changed_if(self.shell.projects.len() != before)
            }
            "thread.updated" => {
                let Some(fields) = update.thread.and_then(parse::<RawFields>) else {
                    return Applied::Unchanged;
                };
                let Some(thread) = self.read_thread(&fields) else {
                    return Applied::Unchanged;
                };
                if archived {
                    return self.remove_thread(&thread.id);
                }
                match self.index_of(&thread.id) {
                    Some(index) => {
                        self.shell.threads[index] = Arc::new(thread);
                        self.raw_threads[index] = fields;
                    }
                    None => {
                        self.shell.threads.push(Arc::new(thread));
                        self.raw_threads.push(fields);
                    }
                }
                Applied::Changed
            }
            "thread.patched" => {
                let Some(id) = &update.thread_id else {
                    return Applied::Unchanged;
                };
                if archived {
                    return self.remove_thread(id);
                }
                let Some(index) = self.index_of(id) else {
                    return Applied::OutOfSync;
                };
                let Some(patch) = update.patch.and_then(parse::<RawFields>) else {
                    return Applied::Unchanged;
                };
                self.raw_threads[index].extend(patch);
                match self.read_thread(&self.raw_threads[index]) {
                    Some(thread) => self.shell.threads[index] = Arc::new(thread),
                    None => return Applied::OutOfSync,
                }
                Applied::Changed
            }
            "thread.removed" => update.thread_id.map_or(Applied::Unchanged, |id| self.remove_thread(&id)),
            _ => Applied::Unchanged,
        }
    }

    /// Replaces everything with a snapshot.
    pub fn replace(&mut self, raw: &str) -> Applied {
        let Ok(snapshot) = serde_json::from_str::<RawSnapshot>(raw) else {
            return Applied::Unchanged;
        };
        self.sequence = snapshot.snapshot_sequence;
        let before = std::mem::take(&mut self.shell.projects);
        for mut project in snapshot.projects.into_iter().filter_map(parse::<Project>) {
            project.host = self.host;
            if let Some(known) = before.iter().find(|known| known.id == project.id) {
                keep_identity(&mut project, known);
            }
            self.shell.projects.push(Arc::new(project));
        }
        self.shell.threads.clear();
        self.raw_threads.clear();
        for raw in snapshot.threads {
            if let (Some(thread), Some(fields)) = (parse::<ThreadShell>(raw), parse(raw)) {
                self.shell.threads.push(Arc::new(ThreadShell { host: self.host, ..thread }));
                self.raw_threads.push(fields);
            }
        }
        Applied::Changed
    }

    /// Notes which repositories projects belong to. For `roots` that is certain, even if it is none.
    fn identify_projects(&mut self, raw: &str, roots: &[Arc<str>]) -> Applied {
        let Ok(snapshot) = serde_json::from_str::<RawSnapshot>(raw) else {
            return Applied::Unchanged;
        };
        let mut is_changed = false;
        for project in snapshot.projects.into_iter().filter_map(parse::<Project>) {
            let is_same =
                |known: &&mut Arc<Project>| known.id == project.id && known.workspace_root == project.workspace_root;
            let Some(known) = self.shell.projects.iter_mut().find(is_same) else { continue };
            let is_news = roots.contains(&project.workspace_root) || known.repository_identity.is_none();
            if is_news && known.repository_identity != project.repository_identity {
                Arc::make_mut(known).repository_identity = project.repository_identity;
                is_changed = true;
            }
        }
        changed_if(is_changed)
    }

    fn index_of(&self, id: &str) -> Option<usize> {
        self.shell.threads.iter().position(|thread| &*thread.id == id)
    }

    fn remove_thread(&mut self, id: &str) -> Applied {
        let Some(index) = self.index_of(id) else {
            return Applied::Unchanged;
        };
        self.shell.threads.remove(index);
        self.raw_threads.remove(index);
        Applied::Changed
    }

    fn upsert_project(&mut self, mut project: Project) -> Applied {
        project.host = self.host;
        match self.shell.projects.iter_mut().find(|known| known.id == project.id) {
            Some(known) => {
                keep_identity(&mut project, known);
                *known = Arc::new(project);
            }
            None => self.shell.projects.push(Arc::new(project)),
        }
        Applied::Changed
    }
}

fn changed_if(changed: bool) -> Applied {
    if changed { Applied::Changed } else { Applied::Unchanged }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn thread(id: &str, title: &str) -> String {
        format!(
            r#"{{"id":"{id}","projectId":"p","title":"{title}","status":"idle","lineage":{{}},"pinnedAt":"2026-01-01T00:00:00.000Z","createdAt":"2026-01-01T00:00:00.000Z","updatedAt":"2026-01-01T00:00:00.000Z"}}"#
        )
    }

    fn state() -> ShellState {
        let mut state = ShellState::default();
        let snapshot = format!(
            r#"{{"kind":"snapshot","snapshot":{{"snapshotSequence":5,"projects":[{{"id":"p","title":"One","workspaceRoot":"/one","repositoryIdentity":{{"owner":"o"}}}}],"threads":[{},{{"id":7}}]}}}}"#,
            thread("a", "First")
        );
        assert_eq!(state.apply(&snapshot), Applied::Changed);
        state
    }

    #[test]
    fn unreadable_threads_do_not_hide_the_others() {
        assert_eq!(state().shell().threads.len(), 1);
    }

    #[test]
    fn environments_can_have_the_same_ids() {
        let shell = |host, title: &str| {
            let mut state = ShellState::new(host);
            let raw = format!(
                r#"{{"snapshotSequence":1,"projects":[{{"id":"p","title":"{title}","workspaceRoot":"/{title}"}}],"threads":[{}]}}"#,
                thread("a", title)
            );
            assert_eq!(state.replace(&raw), Applied::Changed);
            let patch = r#"{"kind":"thread.patched","sequence":6,"threadId":"a","patch":{"pinnedAt":null}}"#;
            assert_eq!(state.apply(patch), Applied::Changed);
            state.shell().clone()
        };
        let merged = Shell::merged([&shell(Host::LOCAL, "here"), &shell(Host(1), "there")]);
        for (host, title) in [(Host::LOCAL, "here"), (Host(1), "there")] {
            let key = Key::new(host, "a");
            let thread = merged.thread(&key).unwrap();
            assert_eq!((&*thread.title, thread.key()), (title, key.clone()));
            assert_eq!(&*merged.project_of(thread).unwrap().title, title);
            assert_eq!(merged.folder(&key).unwrap().trim_start_matches('/'), title);
        }
        assert!(merged.thread(&Key::new(Host(2), "a")).is_none());
    }

    #[test]
    fn patches_replace_single_fields() {
        let mut state = state();
        let patch = r#"{"kind":"thread.patched","sequence":6,"location":"active","threadId":"a","patch":{"title":"Renamed","pinnedAt":null}}"#;
        assert_eq!(state.apply(patch), Applied::Changed);
        let thread = &state.shell().threads[0];
        assert_eq!((&*thread.title, thread.pinned_at, thread.project_id.as_deref()), ("Renamed", None, Some("p")));
        assert_eq!(state.apply(patch), Applied::Unchanged, "an update already applied is ignored");
        let unknown = r#"{"kind":"thread.patched","sequence":7,"location":"active","threadId":"b","patch":{}}"#;
        assert_eq!(state.apply(unknown), Applied::OutOfSync);
    }

    #[test]
    fn threads_come_and_go() {
        let mut state = state();
        let update = |sequence: u64, location: &str, id: &str| {
            format!(
                r#"{{"kind":"thread.updated","sequence":{sequence},"location":"{location}","thread":{}}}"#,
                thread(id, "x")
            )
        };
        assert_eq!(state.apply(&update(6, "active", "b")), Applied::Changed);
        assert_eq!(state.shell().threads.len(), 2);
        assert_eq!(state.apply(&update(7, "archived", "b")), Applied::Changed);
        assert_eq!(state.apply(r#"{"kind":"thread.removed","sequence":8,"threadId":"a"}"#), Applied::Changed);
        assert!(state.shell().threads.is_empty());
        assert_eq!(state.apply(r#"{"kind":"something.new","sequence":9}"#), Applied::Unchanged);
        assert_eq!(state.apply(r#"{"kind":"snapshot-required"}"#), Applied::OutOfSync);
    }

    #[test]
    fn a_project_keeps_its_repository_until_the_server_knows_better() {
        let mut state = state();
        state.apply(r#"{"kind":"project.updated","sequence":6,"project":{"id":"p","title":"Two","workspaceRoot":"/one","repositoryIdentity":null}}"#);
        let project = state.shell().project(&Key::new(Host::LOCAL, "p")).unwrap();
        assert_eq!((&*project.title, project.repository_identity.is_some()), ("Two", true));
        state.apply(
            r#"{"kind":"project.updated","sequence":7,"project":{"id":"p","title":"Two","workspaceRoot":"/moved"}}"#,
        );
        assert!(state.shell().project(&Key::new(Host::LOCAL, "p")).unwrap().repository_identity.is_none());
    }

    #[test]
    fn repository_news_leave_everything_else_alone() {
        let mut state = state();
        let news = |identity: &str, roots: &str| {
            format!(
                r#"{{"kind":"snapshot","resolvedRepositoryIdentityRoots":[{roots}],"snapshot":{{"snapshotSequence":9,"threads":[],"projects":[{{"id":"p","title":"Other","workspaceRoot":"/one","repositoryIdentity":{identity}}}]}}}}"#
            )
        };
        let owner = |state: &ShellState| state.shell().projects[0].repository_identity.as_ref()?.owner.clone();
        assert_eq!(state.apply(&news("null", "")), Applied::Unchanged, "no answer yet");
        assert_eq!(state.apply(&news(r#"{"owner":"new"}"#, r#""/one""#)), Applied::Changed);
        assert_eq!((state.shell().threads.len(), &*state.shell().projects[0].title), (1, "One"));
        assert_eq!(owner(&state).as_deref(), Some("new"));
        assert_eq!(state.apply(&news("null", r#""/one""#)), Applied::Changed, "it is certain that there is none");
        assert_eq!(owner(&state), None);
    }
}
