//! Projects as the user thinks of them, and which of them the sidebar shows.
//!
//! Folders of the same repository are one project, in one environment or in several.

use std::{cmp::Reverse, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};

use crate::{
    model::{Environment, Id, Project, RepositoryIdentity, ThreadShell},
    models::Models,
    shell::Shell,
    sidebar::is_listed,
    time::Ts,
};

/// Stands for having no project. No repository and no folder is called that.
const SCRATCH: &str = "no-project";

/// An environment that projects are from, and what it told so far.
#[derive(Clone, Debug)]
pub struct Source {
    pub environment: Arc<Environment>,
    pub models: Arc<Models>,
}

impl Source {
    pub fn id(&self) -> &Id {
        &self.environment.environment_id
    }
}

/// A project with all its folders.
#[derive(Clone, Debug)]
pub struct Group {
    /// It stays the same when the app starts again.
    pub key: Arc<str>,
    pub label: Arc<str>,
    /// Lends the group its icon, and new threads start in it.
    pub project: Arc<Project>,
    /// One project for each folder.
    pub members: Vec<Arc<Project>>,
    /// Older projects of the same folders, which can still have threads.
    replaced: Vec<Arc<Project>>,
    pub is_pinned: bool,
    /// Archived projects can't be chosen.
    pub is_archived: bool,
}

impl Group {
    fn projects(&self) -> impl Iterator<Item = &Arc<Project>> {
        self.members.iter().chain(&self.replaced)
    }

    fn has(&self, environment: &str, project: &str) -> bool {
        self.projects().any(|member| *member.id == *project && *member.environment == *environment)
    }

    /// Whether it stands for threads without a project.
    pub fn is_scratch(&self) -> bool {
        *self.key == *SCRATCH
    }

    /// What one of its projects is called in the sidebar. Folders inside of a repository keep their
    /// own names.
    pub fn name_of(&self, project: &Project) -> Arc<str> {
        let is_inside = is_inside(project.repository_identity.as_ref(), &project.workspace_root, &self.key);
        if is_inside { project.title.clone() } else { self.label.clone() }
    }
}

/// All projects that are not in an excluded environment: first those that are pinned, and then
/// those that the user wrote in last. The first source is the one on this computer.
pub fn groups(shell: &Shell, sources: &[Source], filter: &Filter) -> Vec<Group> {
    struct Folder<'a> {
        /// A folder can be known as several projects. The last one that changed counts.
        last: &'a Arc<Project>,
        replaced: Vec<&'a Arc<Project>>,
        /// The repository, which not all of them need to know.
        identity: Option<&'a RepositoryIdentity>,
    }

    let mut folders: Vec<Vec<&Arc<Project>>> = Vec::new();
    let mut places: FxHashMap<(&str, &str), usize> = FxHashMap::default();
    for project in shell.projects.iter().filter(|project| !filter.excludes(&project.environment)) {
        let place = *places.entry((&project.environment, trimmed(&project.workspace_root))).or_insert(folders.len());
        if place == folders.len() {
            folders.push(Vec::new());
        }
        folders[place].push(project);
    }

    let mut gathered: Vec<(Arc<str>, Vec<Folder>)> = Vec::new();
    let mut places: FxHashMap<Arc<str>, usize> = FxHashMap::default();
    for mut projects in folders {
        projects.sort_by_key(|project| Reverse((project.updated_at, project.id.clone())));
        let identity = projects.iter().find_map(|project| project.repository_identity.as_ref());
        let last = projects.remove(0);
        let source = sources.iter().find(|source| *source.id() == last.environment);
        let key = match identity.and_then(repository) {
            _ if source.is_some_and(|source| source.models.is_scratch(last)) => SCRATCH.into(),
            Some(repository) => repository.clone(),
            None => format!("{}:{}", last.environment, trimmed(&last.workspace_root)).into(),
        };
        let place = *places.entry(key.clone()).or_insert(gathered.len());
        if place == gathered.len() {
            gathered.push((key, Vec::new()));
        }
        gathered[place].1.push(Folder { last, replaced: projects, identity });
    }

    let mut written: FxHashMap<(&str, &str), Ts> = FxHashMap::default();
    for thread in shell.threads.iter().filter(|thread| is_listed(thread)) {
        if let Some(project) = &thread.project_id {
            let at = thread.latest_user_authored_message_at.unwrap_or(thread.created_at);
            written.entry((&thread.environment, project)).and_modify(|last| *last = at.max(*last)).or_insert(at);
        }
    }

    let here = sources.first().map(Source::id);
    let groups = gathered.into_iter().map(|(key, folders)| {
        let is_archived = folders.iter().all(|folder| folder.last.archived_at.is_some());
        let choices = folders.iter().map(|folder| folder.last);
        let choices = choices.filter(|project| is_archived || project.archived_at.is_none());
        // The one on this computer comes first, and a repository before a folder inside of it.
        let best = choices.min_by_key(|project| (Some(&project.environment) != here, !is_root(project)));
        let project = best.unwrap_or(folders[0].last).clone();
        let label = match &*folders {
            _ if &*key == SCRATCH => "No project".into(),
            [_] => project.title.clone(),
            folders => {
                let names: Vec<_> = folders
                    .iter()
                    .map(|Folder { last, identity, .. }| Name {
                        title: &last.title,
                        is_chosen: last.has_custom_title,
                        is_inside: is_inside(*identity, &last.workspace_root, &key),
                        identity: *identity,
                    })
                    .collect();
                shared_label(&key, &project, &names)
            }
        };
        let group = Group {
            key,
            label,
            is_pinned: folders.iter().any(|folder| folder.last.pinned_at.is_some()),
            is_archived,
            members: folders.iter().map(|folder| folder.last.clone()).collect(),
            replaced: folders.iter().flat_map(|folder| &folder.replaced).map(|project| (*project).clone()).collect(),
            project,
        };
        let last = group.projects().filter_map(|project| written.get(&(&*project.environment, &*project.id))).max();
        let last = last.copied().or(group.project.updated_at);
        (group, last)
    });
    let mut groups: Vec<_> = groups.collect();
    groups.sort_by_cached_key(|(group, last)| {
        (!group.is_pinned, Reverse(*last), group.project.title.to_lowercase(), group.key.clone())
    });
    groups.into_iter().map(|(group, _)| group).collect()
}

/// What one folder adds to the name of its group.
struct Name<'a> {
    title: &'a Arc<str>,
    /// Whether the user chose the title.
    is_chosen: bool,
    is_inside: bool,
    identity: Option<&'a RepositoryIdentity>,
}

/// What several folders of a repository are called together.
fn shared_label(key: &str, project: &Project, names: &[Name]) -> Arc<str> {
    fn distinct<'a>(names: impl Iterator<Item = Option<&'a Arc<str>>>) -> Vec<&'a Arc<str>> {
        let mut seen = FxHashSet::default();
        names.flatten().filter(|name| !name.trim().is_empty() && seen.insert(name.trim())).collect()
    }
    // A folder that was added after the project got its name still has its own.
    let chosen = names.iter().filter(|name| name.is_chosen && !name.is_inside);
    if let [title] = *distinct(chosen.map(|name| Some(name.title))) {
        return title.clone();
    }
    let titles = distinct(names.iter().map(|name| Some(name.title)));
    let displayed = distinct(names.iter().map(|name| display_name(name.identity?)));
    let repositories = distinct(names.iter().map(|name| name.identity?.name.as_ref()));
    if let [title] = *titles
        && (names.iter().any(|name| name.is_chosen) || !displayed.contains(&title) && !repositories.contains(&title))
    {
        return title.clone();
    }
    if let [name] = *displayed {
        return name.clone();
    }
    if let [name] = *repositories {
        return name.clone();
    }
    let identity = project.repository_identity.as_ref();
    let identity = identity.filter(|identity| repository(identity).is_some_and(|repository| **repository == *key));
    let name = identity.and_then(|identity| display_name(identity).or(identity.name.as_ref()));
    name.unwrap_or(&project.title).clone()
}

/// Names a repository, wherever it was cloned to.
fn repository(identity: &RepositoryIdentity) -> Option<&Arc<str>> {
    let key = identity.origin.as_ref().map(|origin| &origin.canonical_key).or(identity.canonical_key.as_ref());
    key.filter(|key| !key.is_empty())
}

fn display_name(identity: &RepositoryIdentity) -> Option<&Arc<str>> {
    match &identity.origin {
        Some(origin) => origin.display_name.as_ref().or(Some(&origin.canonical_key)),
        None => identity.display_name.as_ref(),
    }
}

/// Where a folder is in its repository. It is empty for the repository itself.
fn path_inside<'a>(identity: &RepositoryIdentity, folder: &'a str) -> Option<&'a str> {
    let root = trimmed(identity.root_path.as_deref().filter(|root| !root.is_empty())?);
    let path = trimmed(folder).strip_prefix(root)?;
    let is_slash = |c| matches!(c, '/' | '\\');
    (path.is_empty() || path.starts_with(is_slash) || root.ends_with(is_slash)).then(|| path.trim_matches(is_slash))
}

fn is_root(project: &Project) -> bool {
    let identity = project.repository_identity.as_ref();
    identity.and_then(|identity| path_inside(identity, &project.workspace_root)) == Some("")
}

/// Whether a folder is inside of the repository with this key, and not the repository itself.
fn is_inside(identity: Option<&RepositoryIdentity>, folder: &str, key: &str) -> bool {
    identity.is_some_and(|identity| {
        repository(identity).is_some_and(|repository| **repository == *key)
            && path_inside(identity, folder).is_some_and(|path| !path.is_empty())
    })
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
    pub excluded_environments: Vec<Id>,
}

impl Filter {
    pub fn excludes(&self, environment: &Id) -> bool {
        self.excluded_environments.contains(environment)
    }

    /// The projects to show, if they are only some. Those that are gone don't count, but they are
    /// chosen again when they are back.
    fn chosen<'a>(&self, groups: &'a [Group]) -> Vec<&'a Group> {
        groups.iter().filter(|group| !group.is_archived && self.projects.contains(&group.key)).collect()
    }

    /// Shows one more project, or one less.
    pub fn toggle(&mut self, project: &Arc<str>) {
        toggle(&mut self.projects, project);
    }

    /// Shows one more environment, or one less.
    pub fn toggle_environment(&mut self, environment: &Id, listed: &Listed) {
        toggle(&mut self.excluded_environments, environment);
        self.drop_hidden(listed);
    }

    /// Shows all environments, or none.
    pub fn toggle_all_environments(&mut self, listed: &Listed) {
        let shown: Vec<_> = listed.sources.iter().map(Source::id).filter(|id| !self.excludes(id)).cloned().collect();
        if shown.len() == listed.sources.len() {
            self.excluded_environments.extend(shown);
        } else {
            self.excluded_environments.clear();
        }
        self.drop_hidden(listed);
    }

    /// Projects of environments that don't show anymore are no longer chosen. `listed` is from
    /// before. Without any environment, the choice waits until there is one again.
    fn drop_hidden(&mut self, listed: &Listed) {
        if listed.sources.iter().all(|source| self.excludes(source.id())) {
            return;
        }
        let is_hidden = |group: &&Group| group.projects().all(|project| self.excludes(&project.environment));
        let hidden: Vec<_> = listed.groups.iter().filter(is_hidden).map(|group| &group.key).collect();
        self.projects.retain(|key| !hidden.contains(&key));
    }

    /// What of `shell` the sidebar lists.
    fn apply(&self, shell: &Shell, groups: &[Group]) -> Shell {
        let chosen = self.chosen(groups);
        let projects = chosen.iter().flat_map(|group| group.projects());
        let projects: FxHashSet<(&str, &str)> = projects.map(|project| (&*project.environment, &*project.id)).collect();
        let threads = shell.threads.iter().filter(|thread| {
            let is_chosen = |project: &Id| projects.contains(&(&*thread.environment, &**project));
            !self.excludes(&thread.environment)
                && (chosen.is_empty() || thread.project_id.as_ref().is_some_and(is_chosen))
        });
        Shell { projects: shell.projects.clone(), threads: threads.cloned().collect() }
    }
}

fn toggle(among: &mut Vec<Arc<str>>, one: &Arc<str>) {
    let count = among.len();
    among.retain(|other| other != one);
    if among.len() == count {
        among.push(one.clone());
    }
}

/// All threads and projects, and what the sidebar lists of them.
#[derive(Clone, Debug, Default)]
pub struct Listed {
    pub all: Arc<Shell>,
    pub shown: Arc<Shell>,
    pub groups: Vec<Group>,
    /// The first one is on this computer.
    pub sources: Vec<Source>,
    pub filter: Filter,
}

impl Listed {
    pub fn new(all: Arc<Shell>, sources: Vec<Source>, filter: Filter) -> Self {
        let groups = groups(&all, &sources, &filter);
        let shown = if filter == Filter::default() { all.clone() } else { filter.apply(&all, &groups).into() };
        Self { all, shown, groups, sources, filter }
    }

    /// The projects that the sidebar is limited to, if it is.
    pub fn chosen(&self) -> Vec<&Group> {
        self.filter.chosen(&self.groups)
    }

    /// The ids of all projects that the sidebar is limited to, if it is.
    pub fn chosen_projects(&self) -> Option<Vec<Id>> {
        let chosen = self.chosen();
        let mut projects: Vec<_> =
            chosen.iter().flat_map(|group| group.projects()).map(|project| project.id.clone()).collect();
        // Their own order changes whenever the user writes something.
        projects.sort();
        (!chosen.is_empty()).then_some(projects)
    }

    /// The projects that can be chosen.
    pub fn open_groups(&self) -> impl Iterator<Item = &Group> {
        self.groups.iter().filter(|group| !group.is_archived)
    }

    pub fn group(&self, key: &str) -> Option<&Group> {
        self.groups.iter().find(|group| *group.key == *key)
    }

    pub fn group_of(&self, project: &Project) -> Option<&Group> {
        self.groups.iter().find(|group| group.has(&project.environment, &project.id))
    }

    pub fn source(&self, environment: &str) -> Option<&Source> {
        self.sources.iter().find(|source| **source.id() == *environment)
    }

    /// Whether an environment is left out.
    pub fn is_excluding(&self) -> bool {
        self.sources.iter().any(|source| self.filter.excludes(source.id()))
    }

    /// Whether threads of this project are listed.
    pub fn shows(&self, project: &Project) -> bool {
        let is_chosen = |group: &Group| self.filter.projects.contains(&group.key);
        self.group_of(project).is_some_and(|group| is_chosen(group) || self.chosen().is_empty())
    }

    /// Whether a project can be pinned. Older servers don't know how to.
    pub fn can_pin(&self, group: &Group) -> bool {
        group.members.iter().all(|member| {
            self.source(&member.environment).is_some_and(|source| source.environment.capabilities.project_organization)
        })
    }

    /// The project that a new thread is for, when only one is listed. That is the folder the user
    /// is in, if it has several.
    pub fn only_project<'a>(&'a self, current: Option<&'a Arc<Project>>) -> Option<&'a Arc<Project>> {
        let chosen = self.chosen();
        let groups = if chosen.is_empty() { self.open_groups().collect() } else { chosen };
        let [only] = *groups else { return None };
        let is_in =
            |project: &&Arc<Project>| project.archived_at.is_none() && only.has(&project.environment, &project.id);
        Some(current.filter(is_in).unwrap_or(&only.project))
    }

    /// The filter that shows this thread, too, if its project is not among the chosen ones.
    /// Excluded environments stay as they are.
    pub fn reveal(&self, thread: &ThreadShell) -> Option<Filter> {
        let chosen = self.chosen();
        if chosen.is_empty() || !is_listed(thread) || self.filter.excludes(&thread.environment) {
            return None;
        }
        let has =
            |group: &&Group| thread.project_id.as_ref().is_some_and(|project| group.has(&thread.environment, project));
        if chosen.iter().any(has) {
            return None;
        }
        let mut filter = self.filter.clone();
        match self.open_groups().find(has) {
            Some(group) => filter.projects.push(group.key.clone()),
            None => filter.projects.clear(),
        }
        Some(filter)
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const HERE: &str = "here";
    const LAPTOP: &str = "laptop";

    fn sources() -> Vec<Source> {
        let source = |id: &str| {
            let environment = json!({ "environmentId": id, "capabilities": { "projectOrganization": id == HERE } });
            let models = json!({ "providers": [], "settings": {}, "scratchWorkspaceRoot": format!("/{id}/scratch") });
            Source {
                environment: Arc::new(serde_json::from_str(&environment.to_string()).unwrap()),
                models: Arc::new(Models::parse(&models.to_string()).unwrap()),
            }
        };
        vec![source(HERE), source(LAPTOP)]
    }

    fn project(environment: &str, id: &str, folder: &str, more: Value) -> Arc<Project> {
        let title = folder.trim_end_matches('/').rsplit('/').next();
        let mut raw = json!({ "id": id, "title": title, "workspaceRoot": folder });
        raw.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let project: Project = serde_json::from_str(&raw.to_string()).unwrap();
        Arc::new(Project { environment: environment.into(), ..project })
    }

    fn clone_of(name: &str, root: &str) -> Value {
        json!({ "canonicalKey": format!("github.com/me/{name}"), "displayName": format!("me/{name}"), "name": name,
            "rootPath": root })
    }

    fn thread(environment: &str, id: &str, project: &str, day: u32) -> Arc<ThreadShell> {
        let at = format!("2026-01-{day:02}T00:00:00.000Z");
        let raw = json!({ "id": id, "projectId": project, "createdAt": at, "updatedAt": at });
        let thread: ThreadShell = serde_json::from_str(&raw.to_string()).unwrap();
        Arc::new(ThreadShell { environment: environment.into(), ..thread })
    }

    /// Two clones of "aurora", and one project in each environment. The user wrote in "notes" last,
    /// and before that in "aurora" and "lantern".
    fn shell() -> Shell {
        let aurora = |environment: &str| {
            let root = format!("/{environment}/aurora");
            project(environment, "a", &format!("{root}/"), json!({ "repositoryIdentity": clone_of("aurora", &root) }))
        };
        Shell {
            projects: vec![
                aurora(LAPTOP),
                aurora(HERE),
                project(HERE, "n", "/here/notes", json!({})),
                project(LAPTOP, "l", "/laptop/lantern", json!({})),
                project(HERE, "s", "/here/scratch", json!({})),
                project(LAPTOP, "s", "/laptop/scratch/", json!({})),
            ],
            threads: vec![
                thread(HERE, "in-notes", "n", 9),
                thread(HERE, "in-aurora", "a", 2),
                thread(LAPTOP, "in-other-aurora", "a", 8),
                thread(LAPTOP, "in-lantern", "l", 7),
                thread(LAPTOP, "without", "s", 1),
            ],
        }
    }

    const AURORA: &str = "github.com/me/aurora";
    const NOTES: &str = "here:/here/notes";
    const LANTERN: &str = "laptop:/laptop/lantern";

    fn choosing(projects: &[&str], excluded: &[&str]) -> Filter {
        let owned = |names: &[&str]| names.iter().map(|name| Arc::from(*name)).collect();
        Filter { projects: owned(projects), excluded_environments: owned(excluded) }
    }

    fn listed(filter: Filter) -> Listed {
        Listed::new(shell().into(), sources(), filter)
    }

    fn labels(groups: &[Group]) -> Vec<&str> {
        groups.iter().map(|group| &*group.label).collect()
    }

    fn with(changes: impl IntoIterator<Item = (usize, Arc<Project>)>) -> Vec<Group> {
        let mut shell = shell();
        for (index, project) in changes {
            match shell.projects.get_mut(index) {
                Some(place) => *place = project,
                None => shell.projects.push(project),
            }
        }
        groups(&shell, &sources(), &Filter::default())
    }

    #[test]
    fn clones_are_one_project_in_all_environments() {
        let groups = with([]);
        assert_eq!(labels(&groups), ["notes", "me/aurora", "lantern", "No project"]);
        assert_eq!(groups.iter().map(|group| &*group.key).collect::<Vec<_>>(), [NOTES, AURORA, LANTERN, SCRATCH]);
        let aurora = &groups[1];
        assert_eq!((aurora.members.len(), &*aurora.project.environment), (2, HERE), "the one here comes first");
        assert!(aurora.has(LAPTOP, "a") && !aurora.has(LAPTOP, "n"));
        assert_eq!(groups[3].members.len(), 2);
    }

    #[test]
    fn a_folder_is_its_latest_project() {
        let at = |day: u32| format!("2026-02-{day:02}T00:00:00.000Z");
        let notes = |id, day, more: Value| {
            let mut all = json!({ "updatedAt": at(day) });
            all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
            project(HERE, id, "/here/notes/", all)
        };
        let identity = json!({ "repositoryIdentity": clone_of("notes", "/here/notes") });
        let groups = with([(2, notes("n", 1, identity)), (6, notes("new", 2, json!({ "title": "Diary" })))]);
        let notes = &groups[0];
        assert_eq!((&*notes.key, &*notes.label, notes.members.len()), ("github.com/me/notes", "Diary", 1));
        assert!(notes.has(HERE, "new") && notes.has(HERE, "n"), "it still has the older one's threads");
    }

    #[test]
    fn pinned_projects_come_first_and_archived_ones_cannot_be_chosen() {
        let at = "2026-01-01T00:00:00.000Z";
        let groups = with([
            (3, project(LAPTOP, "l", "/laptop/lantern", json!({ "pinnedAt": at }))),
            (2, project(HERE, "n", "/here/notes", json!({ "archivedAt": at }))),
        ]);
        assert_eq!((&*groups[0].label, groups[0].is_pinned, groups[1].is_archived), ("lantern", true, true));
        assert!(choosing(&[NOTES], &[]).chosen(&groups).is_empty());
    }

    #[test]
    fn a_repository_lends_its_name_to_its_folders() {
        let named = |more: Value| {
            let groups = with([(1, project(HERE, "a", "/here/aurora", more))]);
            let group = groups.into_iter().find(|group| group.has(HERE, "a")).unwrap();
            let names: Vec<_> = group.members.iter().map(|member| group.name_of(member).to_string()).collect();
            (group.label.to_string(), names.join(", "), group.project.environment.to_string())
        };
        let expect = |more, label: &str, names: &str, environment: &str| {
            assert_eq!(named(more), (label.to_owned(), names.to_owned(), environment.to_owned()));
        };
        let here = clone_of("aurora", "/here/aurora");
        let chosen = json!({ "title": "Northern light", "hasCustomTitle": true, "repositoryIdentity": here });
        expect(chosen, "Northern light", "Northern light, Northern light", HERE);
        let inside = json!({ "title": "docs", "repositoryIdentity": clone_of("aurora", "/here") });
        expect(inside, "me/aurora", "me/aurora, docs", HERE);
        let mut fork = clone_of("fork", "/here/aurora");
        fork["origin"] = json!({ "canonicalKey": AURORA, "displayName": "me/aurora" });
        expect(json!({ "repositoryIdentity": fork }), "me/aurora", "me/aurora, me/aurora", HERE);
    }

    #[test]
    fn a_filter_leaves_what_was_chosen() {
        let expect = |filter: Filter, expected: &[&str]| {
            let listed = listed(filter);
            let threads: Vec<_> = listed.shown.threads.iter().map(|thread| &*thread.id).collect();
            assert_eq!(threads, expected, "{:?}", listed.filter);
        };
        let all = ["in-notes", "in-aurora", "in-other-aurora", "in-lantern", "without"];
        expect(Filter::default(), &all);
        expect(choosing(&[AURORA], &[]), &["in-aurora", "in-other-aurora"]);
        expect(choosing(&[AURORA, SCRATCH], &[]), &["in-aurora", "in-other-aurora", "without"]);
        expect(choosing(&[AURORA], &[LAPTOP]), &["in-aurora"]);
        expect(choosing(&[], &[HERE]), &["in-other-aurora", "in-lantern", "without"]);
        expect(choosing(&[], &[HERE, LAPTOP]), &[]);
        expect(choosing(&["gone"], &[]), &all);
    }

    #[test]
    fn projects_are_chosen_one_by_one() {
        let mut filter = Filter::default();
        for key in [LANTERN, AURORA, NOTES, NOTES] {
            filter.toggle(&key.into());
        }
        assert_eq!(filter, choosing(&[LANTERN, AURORA], &[]));
        let listed = listed(filter);
        let shows = |environment: &str, id: &str| {
            let is_it = |project: &&Arc<Project>| *project.id == *id && *project.environment == *environment;
            listed.shows(listed.all.projects.iter().find(is_it).unwrap())
        };
        assert!(shows(LAPTOP, "l") && shows(HERE, "a") && !shows(HERE, "n"));
    }

    #[test]
    fn hiding_an_environment_drops_its_projects_from_the_choice() {
        let before = listed(choosing(&[LANTERN, AURORA, "gone"], &[]));
        let mut filter = before.filter.clone();
        filter.toggle_environment(&LAPTOP.into(), &before);
        assert_eq!(filter, choosing(&[AURORA, "gone"], &[LAPTOP]), "there is no lantern here");
        let without_laptop = listed(filter.clone());
        filter.toggle_environment(&HERE.into(), &without_laptop);
        assert_eq!(filter, choosing(&[AURORA, "gone"], &[LAPTOP, HERE]), "without any, the choice waits");

        filter.toggle_all_environments(&listed(filter.clone()));
        assert_eq!(filter.excluded_environments.len(), 0);
        filter.toggle_all_environments(&listed(filter.clone()));
        assert_eq!(filter, choosing(&[AURORA, "gone"], &[HERE, LAPTOP]));
        let some = listed(choosing(&[], &[LAPTOP]));
        assert!(some.is_excluding());
        filter = some.filter.clone();
        filter.toggle_all_environments(&some);
        assert_eq!(filter, Filter::default(), "some are not all");
    }

    #[test]
    fn opening_a_hidden_thread_shows_its_project() {
        let revealed = |filter: Filter, id: &str| {
            let listed = listed(filter);
            listed.reveal(listed.all.thread(id).unwrap())
        };
        assert_eq!(revealed(Filter::default(), "in-lantern"), None, "nothing is hidden");
        assert_eq!(revealed(choosing(&[AURORA], &[]), "in-other-aurora"), None);
        assert_eq!(revealed(choosing(&[AURORA], &[]), "in-lantern"), Some(choosing(&[AURORA, LANTERN], &[])));
        assert_eq!(revealed(choosing(&[AURORA], &[LAPTOP]), "in-lantern"), None, "its environment stays hidden");

        let mut lost = listed(choosing(&[AURORA], &[]));
        let of_nothing = thread(HERE, "lost", "unknown", 1);
        assert_eq!(lost.reveal(&of_nothing), Some(Filter::default()));
        let archived = ThreadShell { archived_at: Some(of_nothing.created_at), ..(*of_nothing).clone() };
        assert_eq!(lost.reveal(&archived), None, "it is in no list");
        lost.filter.projects.clear();
        assert_eq!(lost.reveal(&of_nothing), None);
    }

    #[test]
    fn a_new_thread_starts_in_the_only_project() {
        let only = |filter: Filter, current: Option<(&str, &str)>| {
            let listed = listed(filter);
            let is_current = |project: &&Arc<Project>| current == Some((&*project.environment, &*project.id));
            let current = listed.all.projects.iter().find(is_current);
            listed.only_project(current).map(|project| (project.environment.to_string(), project.id.to_string()))
        };
        let of = |environment: &str, id: &str| Some((environment.to_owned(), id.to_owned()));
        assert_eq!(only(Filter::default(), Some((HERE, "a"))), None);
        assert_eq!(only(choosing(&[AURORA], &[]), None), of(HERE, "a"));
        assert_eq!(only(choosing(&[AURORA], &[]), Some((LAPTOP, "a"))), of(LAPTOP, "a"), "the user is there");
        assert_eq!(only(choosing(&[AURORA], &[]), Some((LAPTOP, "l"))), of(HERE, "a"));
        assert_eq!(only(choosing(&[AURORA, NOTES], &[]), Some((HERE, "a"))), None);

        let one = Shell { projects: vec![shell().projects[2].clone()], threads: Vec::new() };
        let one = Listed::new(one.into(), sources(), Filter::default());
        assert_eq!(&*one.only_project(None).unwrap().id, "n");
    }

    #[test]
    fn a_project_can_be_pinned_if_all_its_environments_can() {
        let listed = listed(Filter::default());
        let can_pin = |key| listed.can_pin(listed.group(key).unwrap());
        assert_eq!([NOTES, AURORA, LANTERN].map(can_pin), [true, false, false]);
    }
}
