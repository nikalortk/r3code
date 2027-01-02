//! Addresses of repositories: what users paste, and the folder that a clone gets.

/// Pages of a repository on GitHub, by what comes after its name.
const GITHUB_PAGES: [&str; 27] = [
    "tree",
    "blob",
    "blame",
    "raw",
    "pull",
    "pulls",
    "issues",
    "commit",
    "commits",
    "compare",
    "releases",
    "tags",
    "branches",
    "actions",
    "discussions",
    "wiki",
    "labels",
    "milestone",
    "milestones",
    "projects",
    "packages",
    "security",
    "pulse",
    "graphs",
    "network",
    "activity",
    "forks",
];
/// Parts of GitHub that are no users.
const GITHUB_OTHERS: [&str; 11] = [
    "orgs",
    "enterprises",
    "settings",
    "marketplace",
    "sponsors",
    "apps",
    "topics",
    "collections",
    "users",
    "pulls",
    "issues",
];
const BITBUCKET_PAGES: [&str; 7] = ["src", "pull-requests", "commits", "branch", "branches", "pipelines", "downloads"];
const FORGEJO_PAGES: [&str; 16] = [
    "src",
    "raw",
    "blame",
    "commit",
    "commits",
    "issues",
    "pulls",
    "compare",
    "releases",
    "tags",
    "branches",
    "labels",
    "milestones",
    "activity",
    "actions",
    "wiki",
];

/// The parts of an address that git understands.
#[derive(Debug, PartialEq, Eq)]
struct Address<'a> {
    host: &'a str,
    path: &'a str,
    kind: Kind,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Https,
    Ssh,
    /// Such as "git@host:owner/repository.git".
    Short,
}

impl<'a> Address<'a> {
    fn parse(url: &'a str) -> Option<Self> {
        let url = url.trim();
        let Some((scheme, rest)) = url.split_once("://") else {
            let (host, path) = url.split_once(':')?;
            let host = host.rsplit_once('@').map_or(host, |(_, host)| host);
            let is_host = !host.is_empty() && !host.contains(['/', ' ', '[', ']']);
            return (is_host && !path.is_empty()).then_some(Self { host, path, kind: Kind::Short });
        };
        let kind = match scheme {
            "http" | "https" => Kind::Https,
            "ssh" => Kind::Ssh,
            _ => return None,
        };
        let (authority, path) = rest.split_once('/')?;
        let host = without_port(without_login(authority));
        (!host.is_empty() && !path.is_empty()).then_some(Self { host, path, kind })
    }

    /// Without what only a web server understands.
    fn path(&self) -> &'a str {
        match self.kind {
            Kind::Https => self.path.split(['?', '#']).next(),
            Kind::Ssh => self.path.split('?').next(),
            Kind::Short => Some(self.path),
        }
        .unwrap_or_default()
    }
}

/// An authority can have a name and a password in front, in which there can be another "@".
fn without_login(authority: &str) -> &str {
    authority.rsplit_once('@').map_or(authority, |(_, host)| host)
}

fn without_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|digit| digit.is_ascii_digit()) => name,
        _ => host,
    }
}

/// The host in the address of a page, with its port if it has one.
pub fn web_host(url: &str) -> Option<&str> {
    let rest = url.trim().strip_prefix("https://").or_else(|| url.trim().strip_prefix("http://"))?;
    rest.split(['/', '?', '#']).next().map(without_login).filter(|host| !host.is_empty())
}

/// Whether the text is "owner/repository", which stands for one on GitHub.
fn is_shorthand(text: &str) -> bool {
    let Some((owner, name)) = text.split_once('/') else { return false };
    owner.len() <= 39
        && owner.starts_with(|first: char| first.is_ascii_alphanumeric())
        && owner.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        && !name.is_empty()
        && name.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"._-".contains(&byte))
}

/// Whether only the owner of a GitHub repository is there, so that looking it up can't work.
pub fn lacks_name(text: &str) -> bool {
    let Some((owner, rest)) = text.trim().split_once('/') else { return false };
    !owner.is_empty()
        && rest.bytes().all(|byte| byte == b'/')
        && owner.bytes().all(|byte| byte.is_ascii_alphanumeric() || b"_-".contains(&byte))
}

/// What git can clone for the text that the user typed or pasted. `kind` is the provider that runs
/// on the host, if that is known.
pub fn clone_url(text: &str, kind: Option<&str>) -> String {
    let text = text.trim();
    if is_shorthand(text) {
        return format!("https://github.com/{}.git", text.strip_suffix(".git").unwrap_or(text));
    }
    repository_of_page(text, kind).unwrap_or_else(|| text.to_owned())
}

/// The repository that a page on the web belongs to.
fn repository_of_page(url: &str, kind: Option<&str>) -> Option<String> {
    let host = without_port(web_host(url)?).to_ascii_lowercase();
    let start = url.find("://")? + 3;
    let slash = start + url[start..].find('/')?;
    let path = url[slash..].split(['?', '#']).next().unwrap_or_default();
    let names: Vec<&str> = path.split('/').filter(|name| !name.is_empty()).collect();
    let (first, page) = (*names.first()?, names.get(2).copied());
    let is_on = |name: &str| host.split('.').any(|part| part == name);
    let is_page = |pages: &[&str]| page.is_some_and(|page| pages.contains(&page));
    let is_github = kind == Some("github") || host == "github.com" || host.ends_with(".ghe.com") || is_on("github");
    let length = if is_github {
        (names.len() >= 2 && !GITHUB_OTHERS.contains(&first) && (page.is_none() || is_page(&GITHUB_PAGES))).then_some(2)
    } else if let Some(dash) = names.iter().position(|name| *name == "-").filter(|dash| *dash >= 2) {
        // GitLab's groups can be in other groups.
        (first != "groups").then_some(dash)
    } else if kind == Some("gitlab") {
        (names.len() >= 2 && first != "groups").then_some(names.len())
    } else if host == "bitbucket.org" {
        let is_workspace = names.get(1) == Some(&"workspace");
        (is_page(&BITBUCKET_PAGES) && !is_workspace).then_some(2)
    } else if matches!(&*host, "codeberg.org" | "gitea.com") {
        (is_page(&FORGEJO_PAGES) && !matches!(first, "org" | "user" | "-")).then_some(2)
    } else {
        None
    }?;
    Some(format!("{}/{}", &url[..slash], names[..length].join("/")))
}

/// The folder that a clone gets below the one that the user chose: the repository's name, or its
/// host, owner and name when `is_nested`, as ghq does it.
pub fn clone_folder(url: &str, is_nested: bool) -> String {
    let nested = if is_nested { nested_folder(url) } else { None };
    nested.unwrap_or_else(|| repository_name(url))
}

fn nested_folder(url: &str) -> Option<String> {
    let address = Address::parse(url)?;
    let path = if address.kind == Kind::Short { address.path.to_owned() } else { decoded(address.path())? };
    let mut names: Vec<&str> =
        std::iter::once(address.host).chain(path.split('/').filter(|name| !name.is_empty())).collect();
    let last = names.pop()?;
    names.push(last.strip_suffix(".git").unwrap_or(last));
    // Nothing may lead out of the folder, or to a file that can't be there.
    let is_safe = |name: &&str| {
        !name.is_empty()
            && !name.ends_with(['.', ' '])
            && !name.contains(|char: char| r#"\:*?"<>|"#.contains(char) || char.is_control())
    };
    (names.len() > 1 && names.iter().all(is_safe)).then(|| names.join("/"))
}

fn repository_name(url: &str) -> String {
    let url = url.trim();
    let name = match Address::parse(url) {
        Some(address) => address.path(),
        None if url.contains("://") && !url.starts_with("file://") => "",
        None => url,
    };
    let name = name.trim_end_matches('/').rsplit(['/', ':']).next().unwrap_or_default().trim();
    let name = name.strip_suffix(".git").unwrap_or(name);
    if matches!(name, "." | "..") { String::new() } else { name.to_owned() }
}

fn decoded(path: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, after @ ..] = rest {
        let digits = after.get(..2).filter(|_| *first == b'%').and_then(|digits| std::str::from_utf8(digits).ok());
        match digits.and_then(|digits| u8::from_str_radix(digits, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(*first);
                rest = after;
            }
        }
    }
    String::from_utf8(bytes).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pages_lead_to_their_repository() {
        let url = |text: &str| clone_url(text, None);
        assert_eq!(url(" lantern/map "), "https://github.com/lantern/map.git");
        assert_eq!(url("lantern/map.git"), "https://github.com/lantern/map.git");
        for page in ["", "/", "/tree/main/src", "/pull/7?a=b#c", "#readme"] {
            assert_eq!(url(&format!("https://github.com/lantern/map{page}")), "https://github.com/lantern/map");
        }
        assert_eq!(url("https://github.com/orgs/lantern/projects"), "https://github.com/orgs/lantern/projects");
        assert_eq!(url("https://gitlab.com/a/b/c/-/issues/1"), "https://gitlab.com/a/b/c");
        assert_eq!(url("https://bitbucket.org/a/b/src/main/"), "https://bitbucket.org/a/b");
        assert_eq!(url("https://codeberg.org/a/b/issues"), "https://codeberg.org/a/b");
        assert_eq!(url("https://token@git.example.com:8443/a/b.git"), "https://token@git.example.com:8443/a/b.git");
        assert_eq!(url("git@github.com:lantern/map.git"), "git@github.com:lantern/map.git");
        assert_eq!(clone_url("https://code.example.com/a/b/c?x=1", Some("gitlab")), "https://code.example.com/a/b/c");
        assert_eq!(web_host("https://me@code.example.com:8443/a"), Some("code.example.com:8443"));
    }

    #[test]
    fn an_owner_alone_is_no_repository() {
        assert!(lacks_name("lantern/") && lacks_name(" lantern// "));
        assert!(!lacks_name("lantern") && !lacks_name("lantern/map") && !lacks_name("/"));
    }

    #[test]
    fn clones_are_named_after_their_repository() {
        let names = [
            "https://github.com/lantern/map.git",
            "git@github.com:lantern/map.git",
            "ssh://git@example.com:22/lantern/map/",
            "https://example.com/lantern/map?x=1#y",
            "/srv/git/map.git",
            "git@example.com:map",
        ];
        for url in names {
            assert_eq!(clone_folder(url, false), "map", "{url}");
        }
        assert_eq!([clone_folder("https://github.com", false), clone_folder("..", false)], ["", ""]);
    }

    #[test]
    fn nested_clones_name_their_host_and_owner() {
        assert_eq!(clone_folder("git@github.com:lantern/map.git", true), "github.com/lantern/map");
        assert_eq!(clone_folder("https://me@example.com:8443/a/b%20c.git", true), "example.com/a/b c");
        assert_eq!(clone_folder("https://example.com/a/%2e%2e", true), "%2e%2e", "it must stay in the folder");
        assert_eq!(clone_folder("/srv/git/map.git", true), "map");
    }
}
