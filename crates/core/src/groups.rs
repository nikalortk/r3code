//! Projects as the user thinks of them, and which of them the sidebar shows.
//!
//! Clones of a repository are one project, on one computer or on several.

use std::{cmp::Reverse, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::{
    model::{Host, Key, Project, RepositoryIdentity, ThreadShell},
    models::Models,
    shell::Shell,
    sidebar::is_listed,
    time::Ts,
};

/// Stands for having no project. No repository and no folder is called that.
const SCRATCH: &str = "no-project";

/// An environment, as far as lists need to know it.
#[derive(Clone, Debug, Default)]
pub struct Known {
    pub host: Host,
    /// It stays the same when the app starts again, unlike `host`.
    pub id: Arc<str>,
    pub label: Arc<str>,
    /// What kind of computer it is.
    pub machine: Option<Arc<str>>,
    /// Whether its projects can be pinned.
    pub can_pin: bool,
    pub models: Arc<Models>,
}

/// A project with all its clones.
#[derive(Clone, Debug)]
pub struct Group {
    /// It stays the same when the app starts again.
    pub key: Arc<str>,
    pub label: Arc<str>,
    /// Lends the group its icon, and new threads start in it.
    pub project: Arc<Project>,
    pub members: Vec<Arc<Project>>,
    pub is_pinned: bool,
    /// Archived projects can't be chosen.
    pub is_archived: bool,
}

impl Group {
    pub fn has(&self, project: &Key) -> bool {
        self.members.iter().any(|member| member.id == project.id && member.host == project.host)
    }

    /// What a member is called in the sidebar. Folders inside of a repository keep their own names.
    pub fn name_of(&self, member: &Project) -> Arc<str> {
        if is_inside(member, &self.key) { member.title.clone() } else { self.label.clone() }
    }
}

/// All projects that are not in an excluded environment: first those that are pinned, and then
/// those that the user wrote in last.
pub fn groups(shell: &Shell, known: &[Known], filter: &Filter) -> Vec<Group> {
    let shown: Vec<&Known> = known.iter().filter(|known| !filter.excludes(known)).collect();
    let host = |host: Host| shown.iter().copied().find(|known| known.host == host);

    // A folder can be known as several projects. The last one that changed counts.
    let mut folders: Vec<Vec<&Arc<Project>>> = Vec::new();
    let mut places: FxHashMap<(Host, &str), usize> = FxHashMap::default();
    for project in shell.projects.iter().filter(|project| host(project.host).is_some()) {
        let place = *places.entry((project.host, trimmed(&project.workspace_root))).or_insert(folders.len());
        if place == folders.len() {
            folders.push(Vec::new());
        }
        folders[place].push(project);
    }

    struct Gathered<'a> {
        key: Arc<str>,
        /// One project of each folder, and one of the same folder whose repository is known.
        folders: Vec<(&'a Arc<Project>, &'a Arc<Project>)>,
        members: Vec<Arc<Project>>,
    }
    let mut gathered: Vec<Gathered> = Vec::new();
    let mut places: FxHashMap<Arc<str>, usize> = FxHashMap::default();
    for mut folder in folders {
        folder.sort_by_key(|project| Reverse((project.updated_at, project.id.clone())));
        let last = folder[0];
        let identified = folder.iter().copied().find(|project| repository(project).is_some()).unwrap_or(last);
        let Some(host) = host(last.host) else { continue };
        let key = match repository(identified) {
            _ if host.models.is_scratch(last) => SCRATCH.into(),
            Some(repository) => repository.clone(),
            None => format!("{}:{}", host.id, trimmed(&last.workspace_root)).into(),
        };
        let place = *places.entry(key.clone()).or_insert(gathered.len());
        if place == gathered.len() {
            gathered.push(Gathered { key, folders: Vec::new(), members: Vec::new() });
        }
        gathered[place].folders.push((last, identified));
        gathered[place].members.extend(folder.into_iter().cloned());
    }

    let mut written: FxHashMap<(Host, &str), Ts> = FxHashMap::default();
    for thread in shell.threads.iter().filter(|thread| is_listed(thread)) {
        if let Some(project) = thread.project_id.as_deref() {
            let at = thread.latest_user_authored_message_at.unwrap_or(thread.created_at);
            written.entry((thread.host, project)).and_modify(|last| *last = at.max(*last)).or_insert(at);
        }
    }

    let groups = gathered.into_iter().map(|Gathered { key, folders, members }| {
        let is_open = |project: &Project| project.archived_at.is_none();
        let is_archived = !folders.iter().any(|(project, _)| is_open(project));
        let choices = folders.iter().filter(|(project, _)| is_archived || is_open(project));
        let is_root = |project: &Project| path_inside(project) == Some("");
        // The one on this computer comes first, and a repository before a folder inside of it.
        let best = choices.min_by_key(|(project, identified)| (project.host != Host::LOCAL, !is_root(identified)));
        let project = best.map_or(folders[0].0, |(project, _)| project).clone();
        let label = match &*folders {
            _ if &*key == SCRATCH => "No project".into(),
            [_] => project.title.clone(),
            _ => shared_label(&key, &project, &folders),
        };
        let is_pinned = folders.iter().any(|(project, _)| project.pinned_at.is_some());
        let last = members.iter().filter_map(|member| written.get(&(member.host, &*member.id))).max().copied();
        let last = last.or(project.updated_at);
        (Group { key, label, project, members, is_pinned, is_archived }, last)
    });
    let mut groups: Vec<_> = groups.collect();
    groups.sort_by_cached_key(|(group, last)| {
        (!group.is_pinned, Reverse(*last), group.label.to_lowercase(), group.key.clone())
    });
    groups.into_iter().map(|(group, _)| group).collect()
}

/// What clones of a repository are called together.
fn shared_label(key: &Arc<str>, project: &Project, folders: &[(&Arc<Project>, &Arc<Project>)]) -> Arc<str> {
    fn distinct<'a>(names: impl Iterator<Item = Option<&'a Arc<str>>>) -> Vec<&'a Arc<str>> {
        let mut seen = FxHashSet::default();
        names.flatten().filter(|name| !name.trim().is_empty() && seen.insert(name.trim())).collect()
    }
    let identity = |project: &&Arc<Project>| project.repository_identity.clone();
    let identities: Vec<RepositoryIdentity> =
        folders.iter().filter_map(|(_, identified)| identity(identified)).collect();
    // A clone that was added later still has its folder's name.
    let renamed =
        folders.iter().filter(|(project, identified)| project.has_custom_title && !is_inside(identified, key));
    if let [title] = *distinct(renamed.map(|(project, _)| Some(&project.title))) {
        return title.clone();
    }
    let titles = distinct(folders.iter().map(|(project, _)| Some(&project.title)));
    let displayed = distinct(identities.iter().map(display_name));
    let names = distinct(identities.iter().map(|identity| identity.name.as_ref()));
    if let [title] = *titles
        && (folders.iter().any(|(project, _)| project.has_custom_title)
            || !displayed.contains(&title) && !names.contains(&title))
    {
        return title.clone();
    }
    match (&*displayed, &*names) {
        ([name], _) | (_, [name]) => (*name).clone(),
        _ => identities.first().and_then(display_name).unwrap_or(&project.title).clone(),
    }
}

/// Names the repository a project is in, on whatever computer that is.
fn repository(project: &Project) -> Option<&Arc<str>> {
    let identity = project.repository_identity.as_ref()?;
    identity.origin.as_ref().map(|origin| &origin.canonical_key).or(identity.canonical_key.as_ref())
}

fn display_name(identity: &RepositoryIdentity) -> Option<&Arc<str>> {
    match &identity.origin {
        Some(origin) => origin.display_name.as_ref().or(Some(&origin.canonical_key)),
        None => identity.display_name.as_ref(),
    }
}

/// Where a project is in its repository. It is empty for the repository itself.
fn path_inside(project: &Project) -> Option<&str> {
    let root = trimmed(project.repository_identity.as_ref()?.root_path.as_deref()?);
    let path = trimmed(&project.workspace_root).strip_prefix(root)?;
    let is_slash = |c| matches!(c, '/' | '\\');
    (path.is_empty() || path.starts_with(is_slash) || root.ends_with(is_slash)).then(|| path.trim_matches(is_slash))
}

/// Whether a project is a folder inside of this repository, and not the repository itself.
fn is_inside(project: &Project, key: &Arc<str>) -> bool {
    repository(project) == Some(key) && path_inside(project).is_some_and(|path| !path.is_empty())
}

fn trimmed(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['/', '\\']);
    if trimmed.is_empty() { path } else { trimmed }
}

/// What the user wants to see in the sidebar.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Filter {
    /// The keys of the chosen projects. Without any, all of them show.
    pub projects: Vec<Arc<str>>,
    /// The ids of environments that don't show.
    pub excluded_environments: Vec<Arc<str>>,
}

impl Filter {
    pub fn excludes(&self, known: &Known) -> bool {
        self.excluded_environments.contains(&known.id)
    }

    /// The projects to show, if they are only some. Those that are gone don't count, but they are
    /// chosen again when they are back.
    pub fn chosen<'a>(&self, groups: &'a [Group]) -> Vec<&'a Group> {
        groups.iter().filter(|group| !group.is_archived && self.projects.contains(&group.key)).collect()
    }

    /// Shows one more project, or one less.
    pub fn toggle(&mut self, project: &Arc<str>) {
        let count = self.projects.len();
        self.projects.retain(|key| key != project);
        if self.projects.len() == count {
            self.projects.push(project.clone());
        }
    }

    /// Changes which environments don't show. Projects that this hides are no longer chosen.
    /// `groups` are those from before.
    pub fn exclude(&mut self, environments: Vec<Arc<str>>, groups: &[Group], known: &[Known]) {
        self.excluded_environments = environments;
        let shown: Vec<Host> = known.iter().filter(|known| !self.excludes(known)).map(|known| known.host).collect();
        if shown.is_empty() {
            return;
        }
        let is_hidden = |group: &&Group| !group.members.iter().any(|member| shown.contains(&member.host));
        let hidden: Vec<_> = groups.iter().filter(is_hidden).map(|group| &group.key).collect();
        self.projects.retain(|key| !hidden.contains(&key));
    }

    /// Makes sure that a thread of this project shows. Returns whether that changed anything.
    pub fn reveal(&mut self, project: Option<&Key>, groups: &[Group]) -> bool {
        let chosen = self.chosen(groups);
        if chosen.is_empty() || project.is_some_and(|project| chosen.iter().any(|group| group.has(project))) {
            return false;
        }
        let group = project.and_then(|project| groups.iter().find(|group| !group.is_archived && group.has(project)));
        match group {
            Some(group) => self.projects.push(group.key.clone()),
            None => self.projects.clear(),
        }
        true
    }

    /// What of `shell` the sidebar lists.
    pub fn apply(&self, shell: &Shell, groups: &[Group], known: &[Known]) -> Shell {
        let chosen = self.chosen(groups);
        let members = chosen.iter().flat_map(|group| &group.members);
        let members: FxHashSet<(Host, &str)> = members.map(|member| (member.host, &*member.id)).collect();
        let excluded: Vec<Host> = known.iter().filter(|known| self.excludes(known)).map(|known| known.host).collect();
        let threads = shell.threads.iter().filter(|thread| {
            let project = thread.project_id.as_deref();
            !excluded.contains(&thread.host)
                && (chosen.is_empty() || project.is_some_and(|project| members.contains(&(thread.host, project))))
        });
        Shell { projects: shell.projects.clone(), threads: threads.cloned().collect() }
    }
}

/// The threads and projects of all environments, and what the sidebar lists of them.
#[derive(Clone, Debug, Default)]
pub struct Listed {
    pub all: Arc<Shell>,
    pub shown: Arc<Shell>,
    pub groups: Vec<Group>,
    pub known: Vec<Known>,
    pub filter: Filter,
}

impl Listed {
    pub fn new(all: Arc<Shell>, known: Vec<Known>, filter: Filter) -> Self {
        let groups = groups(&all, &known, &filter);
        let shown = if filter == Filter::default() { all.clone() } else { filter.apply(&all, &groups, &known).into() };
        Self { all, shown, groups, known, filter }
    }

    pub fn chosen(&self) -> Vec<&Group> {
        self.filter.chosen(&self.groups)
    }

    pub fn known(&self, host: Host) -> Option<&Known> {
        self.known.iter().find(|known| known.host == host)
    }

    pub fn is_scratch(&self, project: &Project) -> bool {
        self.known(project.host).is_some_and(|known| known.models.is_scratch(project))
    }

    pub fn group_of(&self, project: &Key) -> Option<&Group> {
        self.groups.iter().find(|group| group.has(project))
    }

    /// Whether threads of this project are listed.
    pub fn shows(&self, project: &Key) -> bool {
        let chosen = self.chosen();
        self.group_of(project).is_some() && (chosen.is_empty() || chosen.iter().any(|group| group.has(project)))
    }

    /// The project that a new thread is for, when only one is listed. That is the clone the user
    /// is in, if there are several.
    pub fn only_project(&self, current: Option<&Key>) -> Option<&Arc<Project>> {
        let chosen = self.chosen();
        let mut open = self.groups.iter().filter(|group| !group.is_archived);
        let has_excluded = self.known.iter().any(|known| self.filter.excludes(known));
        let only = match *chosen {
            [only] => only,
            [] if has_excluded => open.next().filter(|_| open.next().is_none())?,
            _ => return None,
        };
        let is_current =
            |member: &&Arc<Project>| member.archived_at.is_none() && current.is_some_and(|key| member.key() == *key);
        Some(only.members.iter().find(is_current).unwrap_or(&only.project))
    }

    /// The filter that shows this thread, too, if the current one doesn't. Excluded environments
    /// stay as they are.
    pub fn reveal(&self, thread: &ThreadShell) -> Option<Filter> {
        if self.known(thread.host).is_none_or(|known| self.filter.excludes(known)) {
            return None;
        }
        let mut filter = self.filter.clone();
        filter.reveal(thread.project_key().as_ref(), &self.groups).then_some(filter)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const LAPTOP: Host = Host(1);

    fn known() -> Vec<Known> {
        let models = |scratch: &str| {
            let raw = json!({ "providers": [], "settings": {}, "scratchWorkspaceRoot": scratch });
            Arc::new(Models::parse(&raw.to_string()).unwrap())
        };
        let known = |host, id: &str| Known {
            host,
            id: id.into(),
            label: id.into(),
            models: models(&format!("/{id}/scratch")),
            ..Known::default()
        };
        vec![known(Host::LOCAL, "here"), known(LAPTOP, "laptop")]
    }

    fn project(host: Host, id: &str, folder: &str, more: Value) -> Arc<Project> {
        let title = folder.rsplit('/').next();
        let mut raw = json!({ "id": id, "title": title, "workspaceRoot": folder });
        raw.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        Arc::new(Project { host, ..serde_json::from_str(&raw.to_string()).unwrap() })
    }

    fn clone_of(name: &str, root: &str) -> Value {
        json!({ "canonicalKey": format!("github.com/me/{name}"), "displayName": format!("me/{name}"), "name": name,
            "rootPath": root })
    }

    fn thread(host: Host, id: &str, project: &str, day: u32) -> Arc<ThreadShell> {
        let at = format!("2026-01-{day:02}T00:00:00.000Z");
        let raw = json!({ "id": id, "projectId": project, "createdAt": at, "updatedAt": at });
        Arc::new(ThreadShell { host, ..serde_json::from_str(&raw.to_string()).unwrap() })
    }

    /// Two clones of "aurora" and one project on each computer. Threads were written in the order
    /// "notes", "aurora", "lantern".
    fn shell() -> Shell {
        Shell {
            projects: vec![
                project(
                    LAPTOP,
                    "a",
                    "/laptop/aurora",
                    json!({ "repositoryIdentity": clone_of("aurora", "/laptop/aurora") }),
                ),
                project(
                    Host::LOCAL,
                    "a",
                    "/here/aurora/",
                    json!({ "repositoryIdentity": clone_of("aurora", "/here/aurora") }),
                ),
                project(Host::LOCAL, "n", "/here/notes", json!({})),
                project(LAPTOP, "l", "/laptop/lantern", json!({})),
                project(Host::LOCAL, "s", "/here/scratch", json!({})),
                project(LAPTOP, "s", "/laptop/scratch/", json!({})),
            ],
            threads: vec![
                thread(Host::LOCAL, "in-notes", "n", 9),
                thread(Host::LOCAL, "in-aurora", "a", 2),
                thread(LAPTOP, "in-aurora", "a", 8),
                thread(LAPTOP, "in-lantern", "l", 7),
                thread(LAPTOP, "without", "s", 1),
            ],
        }
    }

    fn keys(groups: &[Group]) -> Vec<&str> {
        groups.iter().map(|group| &*group.key).collect()
    }

    fn choosing(projects: &[&str], excluded: &[&str]) -> Filter {
        let owned = |names: &[&str]| names.iter().map(|name| Arc::from(*name)).collect();
        Filter { projects: owned(projects), excluded_environments: owned(excluded) }
    }

    fn listed(filter: &Filter) -> Vec<(usize, String)> {
        let (shell, known) = (shell(), known());
        let shown = filter.apply(&shell, &groups(&shell, &known, filter), &known);
        shown.threads.iter().map(|thread| (thread.host.0, thread.id.to_string())).collect()
    }

    #[test]
    fn clones_are_one_project_on_all_computers() {
        let groups = groups(&shell(), &known(), &Filter::default());
        assert_eq!(keys(&groups), ["here:/here/notes", "github.com/me/aurora", "laptop:/laptop/lantern", SCRATCH]);
        let labels: Vec<_> = groups.iter().map(|group| &*group.label).collect();
        assert_eq!(labels, ["notes", "me/aurora", "lantern", "No project"]);
        let aurora = &groups[1];
        assert_eq!((aurora.members.len(), aurora.project.host), (2, Host::LOCAL), "the one here comes first");
        assert!(aurora.has(&Key::new(LAPTOP, "a")) && !aurora.has(&Key::new(LAPTOP, "n")));
        assert_eq!(groups[3].members.len(), 2);
    }

    #[test]
    fn pinned_projects_come_first_and_archived_ones_cannot_be_chosen() {
        let mut shell = shell();
        let at = json!("2026-01-01T00:00:00.000Z");
        shell.projects[3] = project(LAPTOP, "l", "/laptop/lantern", json!({ "pinnedAt": at }));
        shell.projects[2] = project(Host::LOCAL, "n", "/here/notes", json!({ "archivedAt": at }));
        let groups = groups(&shell, &known(), &Filter::default());
        assert_eq!((&*groups[0].label, groups[0].is_pinned, groups[1].is_archived), ("lantern", true, true));
        assert!(choosing(&["here:/here/notes"], &[]).chosen(&groups).is_empty());
    }

    #[test]
    fn names_of_clones() {
        let named = |changes: &[(usize, Value)]| {
            let mut shell = shell();
            for (index, more) in changes {
                let (host, folder) = (shell.projects[*index].host, shell.projects[*index].workspace_root.clone());
                shell.projects[*index] = project(host, "a", &folder, more.clone());
            }
            let groups = groups(&shell, &known(), &Filter::default());
            let group = groups.into_iter().find(|group| group.has(&Key::new(Host::LOCAL, "a"))).unwrap();
            let names: Vec<_> = group.members.iter().map(|member| group.name_of(member).to_string()).collect();
            (group.label.to_string(), names)
        };
        let here = clone_of("aurora", "/here/aurora");
        let renamed = json!({ "title": "Northern light", "hasCustomTitle": true, "repositoryIdentity": here });
        assert_eq!(named(&[(1, renamed)]).0, "Northern light");
        let inside = json!({ "title": "docs", "repositoryIdentity": clone_of("aurora", "/here") });
        let (label, names) = named(&[(1, inside)]);
        assert_eq!((&*label, names), ("me/aurora", vec!["me/aurora".into(), "docs".into()]));
    }

    #[test]
    fn a_filter_leaves_what_was_chosen() {
        let all = [(0, "in-notes"), (0, "in-aurora"), (1, "in-aurora"), (1, "in-lantern"), (1, "without")];
        let expect = |filter: &Filter, places: &[usize]| {
            let expected: Vec<_> = places.iter().map(|place| (all[*place].0, all[*place].1.to_owned())).collect();
            assert_eq!(listed(filter), expected, "{filter:?}");
        };
        expect(&Filter::default(), &[0, 1, 2, 3, 4]);
        expect(&choosing(&["github.com/me/aurora"], &[]), &[1, 2]);
        expect(&choosing(&["github.com/me/aurora", SCRATCH], &[]), &[1, 2, 4]);
        expect(&choosing(&["github.com/me/aurora"], &["laptop"]), &[1]);
        expect(&choosing(&[], &["here"]), &[2, 3, 4]);
        expect(&choosing(&[], &["here", "laptop"]), &[]);
        expect(&choosing(&["gone"], &[]), &[0, 1, 2, 3, 4]);
    }

    #[test]
    fn choosing_changes_the_filter() {
        let (shell, known) = (shell(), known());
        let groups = groups(&shell, &known, &Filter::default());
        let mut filter = Filter::default();
        filter.toggle(&"laptop:/laptop/lantern".into());
        filter.toggle(&"github.com/me/aurora".into());
        filter.toggle(&"here:/here/notes".into());
        filter.toggle(&"here:/here/notes".into());
        assert_eq!(filter, choosing(&["laptop:/laptop/lantern", "github.com/me/aurora"], &[]));
        filter.exclude(vec!["laptop".into()], &groups, &known);
        assert_eq!(filter, choosing(&["github.com/me/aurora"], &["laptop"]), "there is no lantern here");
        filter.exclude(vec!["laptop".into(), "here".into()], &groups, &known);
        assert_eq!(filter.projects.len(), 1, "without any environment the choice waits");
    }

    #[test]
    fn opening_a_hidden_thread_shows_its_project() {
        let groups = groups(&shell(), &known(), &Filter::default());
        let mut filter = Filter::default();
        assert!(!filter.reveal(Some(&Key::new(LAPTOP, "l")), &groups), "nothing is hidden");
        filter.toggle(&"github.com/me/aurora".into());
        assert!(!filter.reveal(Some(&Key::new(LAPTOP, "a")), &groups));
        assert!(filter.reveal(Some(&Key::new(LAPTOP, "l")), &groups));
        assert_eq!(filter, choosing(&["github.com/me/aurora", "laptop:/laptop/lantern"], &[]));
        assert!(filter.reveal(None, &groups));
        assert_eq!(filter, Filter::default());
    }

    #[test]
    fn a_new_thread_starts_in_the_only_project() {
        let only = |filter: Filter, current: Option<Key>| {
            let listed = Listed::new(shell().into(), known(), filter);
            listed.only_project(current.as_ref()).map(|project| project.key())
        };
        assert_eq!(only(Filter::default(), None), None);
        let aurora = || choosing(&["github.com/me/aurora"], &[]);
        assert_eq!(only(aurora(), None), Some(Key::new(Host::LOCAL, "a")));
        assert_eq!(only(aurora(), Some(Key::new(LAPTOP, "a"))), Some(Key::new(LAPTOP, "a")));
        assert_eq!(only(aurora(), Some(Key::new(LAPTOP, "l"))), Some(Key::new(Host::LOCAL, "a")));
        assert_eq!(only(choosing(&[], &["here"]), None), None, "the laptop has three");
    }

    #[test]
    fn excluded_environments_stay_hidden() {
        let listed = Listed::new(shell().into(), known(), choosing(&["here:/here/notes"], &["laptop"]));
        let thread = |host, id: &str| shell().thread(&Key::new(host, id)).unwrap().clone();
        assert_eq!(listed.reveal(&thread(LAPTOP, "in-lantern")), None);
        let revealed = listed.reveal(&thread(Host::LOCAL, "in-aurora")).unwrap();
        assert_eq!(revealed, choosing(&["here:/here/notes", "github.com/me/aurora"], &["laptop"]));
        assert!(listed.shows(&Key::new(Host::LOCAL, "n")) && !listed.shows(&Key::new(Host::LOCAL, "a")));
    }
}
