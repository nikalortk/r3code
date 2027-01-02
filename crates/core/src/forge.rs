//! What texts on a pull request's host have besides Markdown: emoji by name, links to issues,
//! commits and people, and line breaks where their author made them.

use std::{
    borrow::Cow,
    ops::Range,
    sync::{Arc, LazyLock},
};

use rustc_hash::FxHashMap;

/// A name and its emoji on each line.
static EMOJI: LazyLock<FxHashMap<&str, &str>> = LazyLock::new(|| {
    include_str!("../assets/emoji/github.txt").lines().filter_map(|line| line.split_once(' ')).collect()
});

/// GitHub shortens commits to this.
const SHORT_SHA: usize = 7;

/// Where a text was written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Forge {
    /// The web page of the repository, if the host turns `#12` into links.
    repository_url: Option<Arc<str>>,
    has_emoji: bool,
    /// Whether a new line in a text is one on the page, too.
    pub keeps_lines: bool,
}

/// Something in a text that the host makes a link of.
#[derive(Debug, PartialEq, Eq)]
pub struct Reference {
    pub range: Range<usize>,
    pub label: String,
    pub url: String,
}

impl Forge {
    /// `provider` is the server's name for the kind of host.
    pub fn new(provider: &str, repository_url: Option<&str>) -> Self {
        Self {
            repository_url: repository_url.filter(|_| provider == "github").map(Into::into),
            has_emoji: matches!(provider, "github" | "gitlab" | "forgejo" | "bitbucket-data-center"),
            keeps_lines: matches!(provider, "github" | "forgejo" | "azure-devops" | "bitbucket-data-center"),
        }
    }

    /// Replaces names like `:tada:` with their emoji. A colon closes only one name.
    pub fn with_emoji<'a>(&self, text: &'a str) -> Cow<'a, str> {
        if !self.has_emoji || !text.contains(':') {
            return text.into();
        }
        let (mut out, mut copied, mut search) = (String::new(), 0, 0);
        while let Some(start) = text[search..].find(':').map(|index| search + index) {
            let name = start + 1;
            let length = text[name..].bytes().take_while(|&byte| is_emoji_name(byte)).count();
            let end = name + length;
            let emoji = EMOJI.get(&text[name..end]).filter(|_| text[end..].starts_with(':'));
            search = end;
            if let Some(emoji) = emoji {
                out.push_str(&text[copied..start]);
                out.push_str(emoji);
                search = end + 1;
                copied = search;
            }
        }
        if copied == 0 {
            return text.into();
        }
        out.push_str(&text[copied..]);
        out.into()
    }

    /// Finds `#12`, `GH-12`, `owner/repository#12`, commits, `@someone` and `@organization/team`.
    pub fn references(&self, text: &str) -> Vec<Reference> {
        let Some((origin, owner, repository)) = self.repository_url.as_deref().and_then(parts) else {
            return Vec::new();
        };
        let page = Page { origin, owner, repository };
        let bytes = text.as_bytes();
        let (mut found, mut at) = (Vec::new(), 0);
        while at < bytes.len() {
            let is_start = at == 0 || !(is_word(bytes[at - 1]) || matches!(bytes[at - 1], b'.' | b'/' | b'\\' | b'-'));
            match (is_start && text.is_char_boundary(at)).then(|| page.read(text, at)).flatten() {
                Some((end, link)) => {
                    found.extend(link.map(|(label, url)| Reference { range: at..end, label, url }));
                    at = end;
                }
                None => at += 1,
            }
        }
        found
    }
}

/// The address of the host, the owner and the repository.
fn parts(url: &str) -> Option<(&str, &str, &str)> {
    let (scheme, rest) = url.split_once("://")?;
    let (host, path) = rest.split_once('/')?;
    let mut names = path.split('/').filter(|name| !name.is_empty());
    Some((&url[..scheme.len() + 3 + host.len()], names.next()?, names.next()?))
}

fn is_emoji_name(byte: u8) -> bool {
    byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'_' | b'+' | b'-')
}

fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// Where the letters end that fit, starting at `from`.
fn run(text: &str, from: usize, fits: impl Fn(u8) -> bool) -> usize {
    from + text.as_bytes()[from..].iter().take_while(|&&byte| fits(byte)).count()
}

struct Page<'a> {
    origin: &'a str,
    owner: &'a str,
    repository: &'a str,
}

/// The label and the address.
type Link = (String, String);

impl Page<'_> {
    /// Reads what starts here: where it ends, and its link. A number could be a commit, but hardly
    /// ever is one, so it ends without a link.
    fn read(&self, text: &str, at: usize) -> Option<(usize, Option<Link>)> {
        let qualifier = qualifier(text, at);
        let after = at + qualifier.map_or(0, str::len);
        let next = text.as_bytes().get(after).copied();
        if next == Some(b'#')
            && let Some(end) = number(text, after + 1)
        {
            let url = format!("{}/{}/issues/{}", self.origin, self.named(qualifier), &text[after + 1..end]);
            return Some((end, Some((text[at..end].to_owned(), url))));
        }
        let commit = match qualifier {
            Some(_) if next == Some(b'@') => self.commit(text, at, qualifier, after + 1),
            _ => None,
        };
        let is_color = at > 0 && text.as_bytes()[at - 1] == b'#';
        commit
            .or_else(|| (!is_color).then(|| self.commit(text, at, None, at)).flatten())
            .or_else(|| self.mention(text, at))
            .or_else(|| self.issue(text, at))
    }

    /// The repository that a word in front of a reference names.
    fn named(&self, qualifier: Option<&str>) -> String {
        match qualifier {
            Some(name) if name.contains('/') => name.to_owned(),
            Some(owner) => format!("{owner}/{}", self.repository),
            None => format!("{}/{}", self.owner, self.repository),
        }
    }

    fn commit(&self, text: &str, at: usize, qualifier: Option<&str>, from: usize) -> Option<(usize, Option<Link>)> {
        let end = run(text, from, |byte| byte.is_ascii_hexdigit());
        let sha = &text[from..end];
        let rest = &text.as_bytes()[end..];
        let dots = run(text, end, |byte| byte == b'.') - end;
        // `deadbeef.png` is a file, but a sentence may end after a commit.
        let goes_on = match rest.first() {
            Some(b'.') => dots <= 3 && rest.get(dots).is_some_and(|&byte| is_word(byte)),
            Some(&byte) => is_word(byte) || matches!(byte, b'/' | b'\\' | b'@' | b'-'),
            None => false,
        };
        if !(SHORT_SHA..=40).contains(&sha.len()) || goes_on {
            return None;
        }
        if sha.bytes().all(|byte| byte.is_ascii_digit()) {
            return Some((end, None));
        }
        let url = format!("{}/{}/commit/{sha}", self.origin, self.named(qualifier));
        Some((end, Some((format!("{}{}", &text[at..from], &sha[..SHORT_SHA]), url))))
    }

    fn mention(&self, text: &str, at: usize) -> Option<(usize, Option<Link>)> {
        let rest = text[at..].strip_prefix('@')?;
        let length = run(rest, 0, |byte| byte.is_ascii_alphanumeric() || byte == b'-');
        let name = rest[..length].trim_end_matches('-');
        if !name.starts_with(|letter: char| letter.is_ascii_alphanumeric()) {
            return None;
        }
        let after = &rest[name.len()..];
        if let Some(team) = after.strip_prefix('/') {
            let length = run(team, 0, |byte| byte.is_ascii_alphanumeric() || byte == b'-');
            let team = &team[..length];
            let ends = !rest[name.len() + 1 + length..].starts_with('_');
            if team.starts_with(|letter: char| letter.is_ascii_alphanumeric()) && ends {
                let end = at + 1 + name.len() + 1 + length;
                let url = format!("{}/orgs/{name}/teams/{team}", self.origin);
                return Some((end, Some((text[at..end].to_owned(), url))));
            }
        }
        if after.starts_with('_') {
            return None;
        }
        // `@pytest.mark`, `@angular/*` and `x[bot]@users.noreply.github.com` name no user.
        let is_other = after.starts_with("[bot]")
            || after.starts_with('/')
            || after.strip_prefix('.').is_some_and(|rest| rest.bytes().next().is_some_and(is_word));
        let end = at + 1 + name.len();
        let link = (!is_other).then(|| (text[at..end].to_owned(), format!("{}/{name}", self.origin)));
        Some((end, link))
    }

    /// `GH-12`
    fn issue(&self, text: &str, at: usize) -> Option<(usize, Option<Link>)> {
        let start = text.get(at..at + 3).filter(|start| start.eq_ignore_ascii_case("GH-"))?;
        let from = at + start.len();
        let end = number(text, from)?;
        let url = format!("{}/{}/issues/{}", self.origin, self.named(None), &text[from..end]);
        Some((end, Some((text[at..end].to_owned(), url))))
    }
}

/// `repository` or `owner/repository` in front of a `#` or an `@`.
fn qualifier(text: &str, at: usize) -> Option<&str> {
    let bytes = text.as_bytes();
    let is_name = |byte: u8| is_word(byte) || matches!(byte, b'.' | b'-');
    let leads = |end: usize| matches!(bytes.get(end), Some(b'#' | b'@'));
    let owner = run(text, at, is_name);
    if owner > at && bytes.get(owner) == Some(&b'/') {
        let end = run(text, owner + 1, is_name);
        return (end > owner + 1 && leads(end)).then(|| &text[at..end]);
    }
    let end = run(text, at, |byte| is_word(byte) || byte == b'-');
    (end > at && leads(end)).then(|| &text[at..end])
}

/// Where a whole number that starts here ends.
fn number(text: &str, from: usize) -> Option<usize> {
    let end = run(text, from, |byte| byte.is_ascii_digit());
    let is_number = end > from && text.as_bytes()[from] != b'0';
    (is_number && !text.as_bytes().get(end).is_some_and(|&byte| is_word(byte))).then_some(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn forge() -> Forge {
        Forge::new("github", Some("https://github.com/team/repo"))
    }

    fn linked(text: &str) -> Vec<(String, String)> {
        let shorten = |url: String| url.trim_start_matches("https://github.com/").to_owned();
        forge().references(text).into_iter().map(|found| (found.label, shorten(found.url))).collect()
    }

    fn pairs<const N: usize>(pairs: [(&str, &str); N]) -> Vec<(String, String)> {
        pairs.map(|(label, url)| (label.to_owned(), url.to_owned())).into()
    }

    #[test]
    fn issues_commits_and_people_become_links() {
        let text = "Closes #123, fixes other/project#9; other#4 @julius @team/mobile abc1234 other/project@abcdef1 \
                    deadbeef@cafebabe GH-26 gh-27";
        let expected = pairs([
            ("#123", "team/repo/issues/123"),
            ("other/project#9", "other/project/issues/9"),
            ("other#4", "other/repo/issues/4"),
            ("@julius", "julius"),
            ("@team/mobile", "orgs/team/teams/mobile"),
            ("abc1234", "team/repo/commit/abc1234"),
            ("other/project@abcdef1", "other/project/commit/abcdef1"),
            ("deadbeef@cafebab", "deadbeef/repo/commit/cafebabe"),
            ("GH-26", "team/repo/issues/26"),
            ("gh-27", "team/repo/issues/27"),
        ]);
        assert_eq!(linked(text), expected);
    }

    #[test]
    fn what_only_looks_like_a_reference_stays_text() {
        let text = r"https://example.com/#123 user@example.com renovate[bot]@users.noreply.github.com @pytest.mark.skip
            @angular/* deadbeef@example.com \#123 1234567 issue#x a#1b #1a2b3c4d #000000cc #ff00aa80 #deadbeef
            550e8400-e29b-41d4-a716-446655440000 deadbeef.png deadbeef.1 abcdef01/index.ts abcdef01\index.ts
            deadbeef-rc1 other@deadbeef.png other@deadbeef-rc1 other/project@deadbeef.png deadbeef@deadbeef-rc1
            deadbeef..cafebabe deadbeef...cafebabe deadbeef..HEAD HIGH-5 gh-pages GH-0 GH-26x xGH-31 é";
        assert_eq!(linked(text), []);
    }

    #[test]
    fn a_sentence_can_end_after_a_commit() {
        let labels = |text: &str| linked(text).into_iter().map(|(label, _)| label).collect::<Vec<_>>();
        assert_eq!(labels("Fixed in abcdef1. (see abcdef2). Fixed in abcdef3..."), ["abcdef1", "abcdef2", "abcdef3"]);
    }

    #[test]
    fn names_of_emoji_become_emoji() {
        let text = |text: &str| forge().with_emoji(text).into_owned();
        assert_eq!(text("Done :tada: :+1:!"), "Done 🎉 👍!");
        assert_eq!(text(":tada:tada:"), "🎉tada:");
        assert_eq!(text("at 10:30:12, a::tada:"), "at 10:30:12, a:🎉");
        assert_eq!(text("é: :nothing_like_it:"), "é: :nothing_like_it:");
        assert_eq!(text(":heart:"), "❤\u{fe0f}");
    }

    #[test]
    fn other_hosts_have_other_rules() {
        let forge = Forge::new("bitbucket", Some("https://bitbucket.org/team/repo"));
        assert_eq!(forge.with_emoji(":tada:"), ":tada:");
        assert!(forge.references("#12").is_empty());
        assert!(!forge.keeps_lines);
    }
}
