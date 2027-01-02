//! Adding a project: a new one, a folder that is there, or a clone of a repository. What the user
//! can choose from, what the server is asked for, and how far a clone is.

use std::sync::Arc;

use jiff::Timestamp;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Deserializer, de::DeserializeOwned};
use serde_json::{Value, json};

use crate::model::{Id, lenient, new_id, nullable};

pub mod path;
pub mod remote;

/// The server takes no longer names, counted like JavaScript does.
const LONGEST_NAME: usize = 200;

/// A site that repositories are on.
#[derive(Debug, PartialEq, Eq)]
pub struct Provider {
    /// What the server calls it.
    pub kind: &'static str,
    pub label: &'static str,
    /// What it is called in a list, where it can also stand for others of its kind.
    pub list_label: &'static str,
    /// How its repositories are written.
    pub hint: &'static str,
    /// Whether clones use HTTPS, instead of SSH.
    uses_https: bool,
    owner: Owner,
}

/// Who owns a repository that the server makes.
#[derive(Debug, PartialEq, Eq)]
enum Owner {
    Account,
    /// The same, but only when the server knows who that is.
    KnownAccount,
    /// The account's own project, which has its name after a "~".
    PersonalProject,
    /// The server can't make repositories there.
    Nobody,
}

impl Provider {
    pub fn find(kind: &str) -> Option<&'static Self> {
        PROVIDERS.iter().find(|provider| provider.kind == kind)
    }
}

pub static PROVIDERS: [Provider; 9] = [
    provider("github", "GitHub", "owner/repo", true, Owner::Account),
    provider("cursor-origin", "Cursor Origin", "owner/repo", true, Owner::Account),
    provider("gitlab", "GitLab", "group/project", false, Owner::Account),
    provider("gitcafe", "GitCafe", "owner/repo", false, Owner::KnownAccount),
    provider("tanstack-source", "TanStack Source", "owner/repo", true, Owner::Account),
    Provider {
        list_label: "Forgejo / Gitea",
        ..provider("forgejo", "Forgejo", "owner/repo", true, Owner::KnownAccount)
    },
    provider("bitbucket", "Bitbucket", "workspace/repository", false, Owner::Nobody),
    provider("bitbucket-data-center", "Bitbucket Data Center", "PROJECT/repository", false, Owner::PersonalProject),
    provider("azure-devops", "Azure DevOps", "project/repository", false, Owner::Nobody),
];

const fn provider(
    kind: &'static str,
    label: &'static str,
    hint: &'static str,
    uses_https: bool,
    owner: Owner,
) -> Provider {
    Provider { kind, label, list_label: label, hint, uses_https, owner }
}

/// What the server and its settings say about adding projects.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Setup {
    /// Where new projects go. Without it the server can't make any.
    pub new_projects: Option<Arc<str>>,
    /// The folder that the user keeps projects in, if they have said so.
    base: String,
    /// Whether clones go in a folder for their host and owner, as ghq does it.
    pub nests_clones: bool,
    offered: FxHashMap<String, bool>,
}

impl Setup {
    /// Reads the server's configuration.
    pub fn parse(raw: &str) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Configuration {
            #[serde(default)]
            new_projects_root: Option<Arc<str>>,
            #[serde(default, deserialize_with = "lenient")]
            settings: Option<Settings>,
        }
        #[derive(Default, Deserialize)]
        #[serde(rename_all = "camelCase", default)]
        struct Settings {
            #[serde(deserialize_with = "nullable")]
            add_project_base_directory: String,
            #[serde(deserialize_with = "nullable")]
            ghq_clone_layout: bool,
            #[serde(deserialize_with = "nullable")]
            offered_source_control_providers: FxHashMap<String, bool>,
        }
        let Configuration { new_projects_root, settings } = serde_json::from_str(raw)?;
        let settings = settings.unwrap_or_default();
        Ok(Self {
            new_projects: new_projects_root,
            base: settings.add_project_base_directory,
            nests_clones: settings.ghq_clone_layout,
            offered: settings.offered_source_control_providers,
        })
    }

    /// Where the user begins to look for a folder.
    pub fn beginning(&self) -> String {
        path::beginning(&self.base)
    }

    /// Only GitHub is there until the user turns others on.
    fn offers(&self, provider: &Provider) -> bool {
        self.offered.get(provider.kind).copied().unwrap_or(provider.kind == "github")
    }

    /// The sites to clone from, with those that are ready first.
    pub fn sources(&self, sites: &Sites) -> Vec<&'static Provider> {
        let mut sources: Vec<_> = PROVIDERS.iter().filter(|provider| self.offers(provider)).collect();
        sources.sort_by_key(|provider| (sites.problem(provider).is_some(), provider.list_label));
        sources
    }

    /// The sites that a new project can get a repository on, and who would own it.
    pub fn publishers(&self, sites: &Sites) -> Vec<(&'static Provider, Option<String>)> {
        let ready = PROVIDERS.iter().filter(|provider| self.offers(provider) && sites.problem(provider).is_none());
        let publisher = |provider: &'static Provider| {
            let account = sites.find(provider).and_then(|site| site.auth.account.clone());
            let owner = match provider.owner {
                Owner::Account => account,
                Owner::KnownAccount => Some(account?),
                Owner::PersonalProject => Some(format!("~{}", account?.to_lowercase())),
                Owner::Nobody => return None,
            };
            Some((provider, owner))
        };
        ready.filter_map(publisher).collect()
    }

    /// The folder that a new project gets.
    pub fn new_folder(&self, name: &str) -> Option<String> {
        Some(path::below(self.new_projects.as_ref()?, &path::folder_name(name)))
    }
}

/// Whether the server takes this name for a new project.
pub fn is_name(name: &str) -> bool {
    !name.trim().is_empty() && name.trim().encode_utf16().count() <= LONGEST_NAME
}

/// The sites that the server can reach, and as whom.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Sites {
    #[serde(rename = "sourceControlProviders", default)]
    all: Vec<Site>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Site {
    kind: String,
    #[serde(default, deserialize_with = "nullable")]
    label: String,
    #[serde(default)]
    status: String,
    #[serde(default, deserialize_with = "nullable")]
    install_hint: String,
    #[serde(default, deserialize_with = "nullable")]
    auth: Auth,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
struct Auth {
    status: String,
    #[serde(deserialize_with = "option")]
    account: Option<String>,
    #[serde(deserialize_with = "option")]
    host: Option<String>,
    #[serde(deserialize_with = "option")]
    detail: Option<String>,
}

/// Something that may be missing, the way the server's library writes it.
fn option<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<String>, D::Error> {
    let value = Value::deserialize(deserializer)?;
    Ok(value.get("value").unwrap_or(&value).as_str().map(str::to_owned))
}

impl Sites {
    fn find(&self, provider: &Provider) -> Option<&Site> {
        self.all.iter().find(|site| site.kind == provider.kind)
    }

    /// Why nothing can be cloned from there, if that is so.
    pub fn problem(&self, provider: &Provider) -> Option<String> {
        let Some(site) = self.find(provider) else {
            return Some("Provider status unavailable. Open Source Control settings and rescan.".to_owned());
        };
        if site.status != "available" {
            return Some(site.install_hint.clone());
        }
        let hint = || format!("{} is not authenticated. Open Source Control settings for setup guidance.", site.label);
        (site.auth.status == "unauthenticated").then(|| site.auth.detail.clone().unwrap_or_else(hint))
    }

    /// What git can clone for the text that the user typed or pasted.
    pub fn clone_url(&self, text: &str) -> String {
        let host = remote::web_host(text);
        let site = self.all.iter().find(|site| host.is_some() && site.auth.host.as_deref() == host);
        remote::clone_url(text, site.map(|site| &*site.kind))
    }
}

/// Something that the server is asked for. The answer comes with it, so that it is clear which
/// question it belongs to.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Ask {
    Sites,
    /// What folders are in this one. `here` is where paths that begin with a dot start.
    Folders {
        folder: Arc<str>,
        here: Option<Arc<str>>,
    },
    Repository {
        provider: &'static str,
        name: Arc<str>,
    },
    /// Makes a folder with a repository for a new project.
    Create(Arc<str>),
    /// Adds a folder, which the server makes if it is not there.
    Add {
        project: Id,
        folder: Arc<str>,
    },
    Unarchive(Id),
    Remove(Id),
    Clone {
        project: Id,
        url: Arc<str>,
        folder: Arc<str>,
    },
    CancelClone(Id),
    RetryClone(Id),
    /// Makes a private repository for a folder, and sends its content there.
    Publish {
        folder: Arc<str>,
        provider: &'static str,
        repository: Arc<str>,
    },
}

#[derive(Clone, Debug)]
pub enum Answer {
    Sites(Arc<Sites>),
    Folders(Arc<Listing>),
    Repository(Arc<Repository>),
    Created(Created),
    Done,
}

impl Ask {
    /// The name of the request, and what is in it.
    pub(crate) fn request(&self) -> (&'static str, Value) {
        match self {
            Self::Sites => ("server.discoverSourceControl", json!({})),
            Self::Folders { folder, here } => {
                let mut payload = json!({ "partialPath": folder });
                if let Some(here) = here {
                    payload["cwd"] = json!(here);
                }
                ("filesystem.browse", payload)
            }
            Self::Repository { provider, name } => {
                ("sourceControl.lookupRepository", json!({ "provider": provider, "repository": name }))
            }
            Self::Create(name) => ("projects.createNew", json!({ "name": name })),
            Self::Add { project, folder } => {
                let payload = json!({
                    "type": "project.create",
                    "commandId": new_id(),
                    "projectId": project,
                    "title": path::last_name(folder),
                    "workspaceRoot": folder,
                    "createWorkspaceRootIfMissing": true,
                    "defaultModelSelection": null,
                });
                ("projects.mutate", payload)
            }
            Self::Unarchive(project) => {
                let payload =
                    json!({ "type": "project.update", "commandId": new_id(), "projectId": project, "archived": false });
                ("projects.mutate", payload)
            }
            // The server refuses when the project has threads by now.
            Self::Remove(project) => {
                ("projects.mutate", json!({ "type": "project.delete", "commandId": new_id(), "projectId": project }))
            }
            Self::Clone { project, url, folder } => {
                let payload = json!({
                    "projectId": project,
                    "title": path::last_name(folder),
                    "createdAt": format!("{:.3}", Timestamp::now()),
                    "remoteUrl": url,
                    "destinationPath": folder,
                });
                ("projectClone.start", payload)
            }
            Self::CancelClone(project) => ("projectClone.cancel", json!({ "projectId": project })),
            Self::RetryClone(project) => ("projectClone.retry", json!({ "projectId": project })),
            Self::Publish { folder, provider, repository } => {
                let payload = json!({
                    "cwd": folder,
                    "provider": provider,
                    "repository": repository,
                    "visibility": "private",
                });
                ("sourceControl.publishRepository", payload)
            }
        }
    }

    /// Reads what the server says to this. `None` when it makes no sense.
    pub(crate) fn answer(&self, raw: Option<&str>) -> Option<Answer> {
        fn read<T: DeserializeOwned>(raw: Option<&str>) -> Option<T> {
            serde_json::from_str(raw?).ok()
        }
        Some(match self {
            Self::Sites => Answer::Sites(Arc::new(read(raw)?)),
            Self::Folders { .. } => Answer::Folders(Arc::new(read(raw)?)),
            Self::Repository { .. } => Answer::Repository(Arc::new(read(raw)?)),
            Self::Create(_) => Answer::Created(read(raw)?),
            _ => Answer::Done,
        })
    }
}

/// The folders in a folder.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listing {
    /// The folder itself, without anything that only the server understands.
    #[serde(rename = "parentPath")]
    pub path: Arc<str>,
    #[serde(rename = "entries")]
    pub folders: Vec<Folder>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Folder {
    pub name: Arc<str>,
    #[serde(rename = "fullPath")]
    pub path: Arc<str>,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Repository {
    pub provider: Arc<str>,
    pub name_with_owner: Arc<str>,
    pub url: Arc<str>,
    pub ssh_url: Arc<str>,
}

impl Repository {
    /// What git clones it from.
    pub fn clone_url(&self) -> &Arc<str> {
        let uses_https = Provider::find(&self.provider).is_some_and(|provider| provider.uses_https);
        if uses_https { &self.url } else { &self.ssh_url }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Created {
    #[serde(rename = "projectId")]
    pub project: Id,
    #[serde(rename = "workspaceRoot")]
    pub folder: Arc<str>,
    /// Why the project has no first commit, if it has none.
    #[serde(default)]
    pub commit_error: Option<Arc<str>>,
}

/// A repository that the server is cloning, or has tried to.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cloning {
    #[serde(rename = "projectId")]
    pub project: Id,
    destination_path: Arc<str>,
    #[serde(default, deserialize_with = "lenient")]
    repository: Option<Repository>,
    pub phase: Phase,
    #[serde(default)]
    stage: Box<str>,
    #[serde(default)]
    percent: Option<u8>,
    #[serde(default)]
    detail: Option<Box<str>>,
    /// Whether git has been silent for a while.
    #[serde(default)]
    stalled: bool,
    #[serde(default)]
    error: Option<Arc<str>>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Running,
    Failed,
    Cancelled,
    #[serde(other)]
    Done,
}

impl Cloning {
    /// Reads the list that the server sends when one of them changes.
    pub(crate) fn parse(raw: &str) -> Option<Arc<[Self]>> {
        serde_json::from_str::<Vec<Self>>(raw).ok().map(Into::into)
    }

    pub fn name(&self) -> &str {
        match &self.repository {
            Some(repository) => &repository.name_with_owner,
            None => path::last_name(&self.destination_path),
        }
    }

    /// What git is doing, or why it gave up.
    pub fn about(&self) -> String {
        match self.phase {
            Phase::Failed => self.error.as_deref().unwrap_or("An error occurred.").to_owned(),
            Phase::Cancelled => "Retry to bring in the repository.".to_owned(),
            Phase::Running | Phase::Done => {
                let stage = match &*self.stage {
                    "counting" => "Counting objects",
                    "receiving" => "Receiving objects",
                    "resolving" => "Resolving deltas",
                    "checkout" => "Checking out files",
                    _ => "Connecting",
                };
                // The detail is how fast it was before it stalled.
                let detail = if self.stalled { Some("Stalled") } else { self.detail.as_deref() };
                let percent = self.percent.map(|percent| format!(" · {percent}%")).unwrap_or_default();
                let detail = detail.filter(|detail| !detail.is_empty()).map(|detail| format!(" · {detail}"));
                format!("{stage}{percent}{}", detail.unwrap_or_default())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sites() -> Sites {
        let raw = r#"{"versionControlSystems":[],"sourceControlProviders":[
            {"kind":"github","label":"GitHub","status":"available","installHint":"Install gh.","auth":
                {"status":"authenticated","account":{"_tag":"Some","value":"ada"},"host":{"_tag":"Some","value":"github.com"},"detail":{"_tag":"None"}}},
            {"kind":"gitlab","label":"GitLab","status":"missing","installHint":"Install glab.","auth":{"status":"unknown"}},
            {"kind":"forgejo","label":"Forgejo","status":"available","auth":
                {"status":"unauthenticated","account":{"_tag":"None"},"host":{"_tag":"None"},"detail":{"_tag":"None"}}}]}"#;
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn the_configuration_says_what_to_offer() {
        let raw = r#"{"newProjectsRoot":"/srv/new","settings":{"addProjectBaseDirectory":"code","ghqCloneLayout":true,
            "offeredSourceControlProviders":{"gitlab":true,"forgejo":true,"bitbucket":false}}}"#;
        let setup = Setup::parse(raw).unwrap();
        assert_eq!((&*setup.beginning(), setup.nests_clones), ("~/code/", true));
        assert_eq!(setup.new_folder("Star Map").as_deref(), Some("/srv/new/star-map"));
        let labels = |sites: &Sites| setup.sources(sites).iter().map(|source| source.list_label).collect::<Vec<_>>();
        assert_eq!(labels(&sites()), ["GitHub", "Forgejo / Gitea", "GitLab"], "those that are ready come first");
        assert_eq!(labels(&Sites::default()), ["Forgejo / Gitea", "GitHub", "GitLab"]);

        let usual = Setup::parse("{}").unwrap();
        assert_eq!((usual.beginning(), usual.new_folder("a")), ("~/".to_owned(), None));
        assert_eq!(usual.sources(&sites()), [&PROVIDERS[0]]);
    }

    #[test]
    fn sites_say_what_is_missing() {
        let problem = |kind| sites().problem(Provider::find(kind).unwrap());
        assert_eq!(problem("github"), None);
        assert_eq!(problem("gitlab").as_deref(), Some("Install glab."));
        assert!(problem("forgejo").unwrap().starts_with("Forgejo is not authenticated"));
        assert!(problem("bitbucket").unwrap().starts_with("Provider status unavailable"));
        let publishers = Setup::default().publishers(&sites());
        assert_eq!(publishers, [(&PROVIDERS[0], Some("ada".to_owned()))]);
        assert!(Setup::default().publishers(&Sites::default()).is_empty());
    }

    #[test]
    fn answers_are_read() {
        let folders = Ask::Folders { folder: "~/".into(), here: None };
        let raw = r#"{"parentPath":"/home/ada","entries":[{"name":"code","fullPath":"/home/ada/code"}]}"#;
        let Some(Answer::Folders(listing)) = folders.answer(Some(raw)) else { panic!() };
        assert_eq!((&*listing.path, &*listing.folders[0].path), ("/home/ada", "/home/ada/code"));
        assert!(folders.answer(None).is_none());
        let Some(Answer::Created(created)) =
            Ask::Create("a".into()).answer(Some(r#"{"projectId":"p","workspaceRoot":"/srv/a"}"#))
        else {
            panic!()
        };
        assert_eq!((&*created.project, created.commit_error), ("p", None));
        assert!(matches!(Ask::Remove("p".into()).answer(None), Some(Answer::Done)));
    }

    #[test]
    fn a_clone_gets_the_folders_name() {
        let ask = Ask::Clone { project: "p".into(), url: "u".into(), folder: "/srv/star-map".into() };
        let (tag, payload) = ask.request();
        assert_eq!((tag, &payload["title"]), ("projectClone.start", &json!("star-map")));
        let at = payload["createdAt"].as_str().unwrap();
        assert!(at.len() == 24 && at.ends_with('Z'), "{at}");
    }

    #[test]
    fn clones_say_how_far_they_are() {
        let cloning = |fields: &str| {
            let raw = format!(r#"[{{"projectId":"p","destinationPath":"/srv/star-map/",{fields}}}]"#);
            Cloning::parse(&raw).unwrap()[0].clone()
        };
        let running =
            cloning(r#""repository":null,"phase":"running","stage":"receiving","percent":42,"detail":"3 MiB/s""#);
        assert_eq!((running.name(), &*running.about()), ("star-map", "Receiving objects · 42% · 3 MiB/s"));
        let stalled = cloning(r#""phase":"running","stage":"connecting","percent":null,"detail":"x","stalled":true"#);
        assert_eq!(stalled.about(), "Connecting · Stalled");
        let repository = r#""repository":{"provider":"github","nameWithOwner":"ada/map","url":"h","sshUrl":"s"}"#;
        let failed = cloning(&format!(r#"{repository},"phase":"failed","stage":"connecting","error":"No such host""#));
        assert_eq!((failed.name(), &*failed.about()), ("ada/map", "No such host"));
        assert_eq!(&**failed.repository.unwrap().clone_url(), "h");
    }
}
