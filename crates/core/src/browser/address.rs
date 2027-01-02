//! What the user means by something in the address field: a page, or words to search for.

use std::{fs, path::Path, sync::LazyLock};

use regex_lite::Regex;
use serde::Deserialize;
use url::{Host, Url};

use crate::{client::percent_encode, model::nullable};

/// The server takes no longer ones.
const LONGEST: usize = 2048;
const DUCK_DUCK_GO: &str = "https://duckduckgo.com/?q=%s";

/// Schemes that are known to lead to no web page.
const OTHER_SCHEMES: [&str; 14] = [
    "about",
    "blob",
    "chrome",
    "data",
    "file",
    "ftp",
    "javascript",
    "mailto",
    "sms",
    "ssh",
    "tel",
    "view-source",
    "ws",
    "wss",
];

const LOCALHOST: &str = r"(?:[a-z\d](?:[a-z\d-]*[a-z\d])?\.)*localhost\.?";

fn pattern(pattern: &str) -> Regex {
    #[allow(clippy::unwrap_used, reason = "the patterns below are constant, and the tests use all of them")]
    Regex::new(pattern).unwrap()
}

static IS_LOCALHOST: LazyLock<Regex> = LazyLock::new(|| pattern(&format!("(?i)^{LOCALHOST}$")));
/// A name or a number that can only be a host.
static IS_HOST: LazyLock<Regex> =
    LazyLock::new(|| pattern(&format!(r"(?i)^(?:{LOCALHOST}|\d{{1,3}}(?:\.\d{{1,3}}){{3}}|\[[\da-f:.]+\])$")));
static IS_DOMAIN: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[^.]+(?:\.[^.]+)+\.?$"));
static HAS_SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"(?i)^(?:[a-z][a-z\d+.-]*://|https?:/)"));
static SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^([A-Za-z][A-Za-z\d+.-]*):"));
static HAS_PORT: LazyLock<Regex> = LazyLock::new(|| pattern(r"^[^/?#:@]+:\d+(?:[/?#]|$)"));
static WITHOUT_SCHEME: LazyLock<Regex> = LazyLock::new(|| pattern(r"^//[^/?#\\\s]"));
static IS_THIS_COMPUTER: LazyLock<Regex> =
    LazyLock::new(|| pattern(r"(?i)^(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1?\])(?::|/|$)"));
static BEFORE_PATH: LazyLock<Regex> = LazyLock::new(|| pattern(r"^([^/?#:@]+|\[[^/?#@]+\])(:\d+)?[/?#]"));

/// Something else than a web page, such as a mail address.
#[derive(Debug, PartialEq, Eq, thiserror::Error)]
#[error("Enter an http or https URL.")]
pub struct NoWebPage;

/// How T3 Code's settings say that new tabs are.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(rename = "browserSearchEngine", deserialize_with = "nullable")]
    engine: String,
    #[serde(rename = "browserCustomSearchUrl", deserialize_with = "nullable")]
    custom: String,
    #[serde(rename = "browserDefaultViewport")]
    pub(crate) viewport: Option<serde_json::Value>,
    #[serde(rename = "browserDefaultZoomFactor")]
    pub(crate) zoom: Option<f32>,
    #[serde(rename = "browserDefaultAppearance")]
    pub(crate) scheme: Option<String>,
    #[serde(rename = "browserDefaultProfileId")]
    pub(crate) profile: Option<String>,
}

impl Settings {
    /// Without T3 Code's desktop app, everything is as it is there at first.
    pub fn read(t3_home: &Path) -> Self {
        let file = fs::read(t3_home.join("userdata/client-settings.json"));
        file.ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
    }

    /// The page that an address leads to. Anything that is none is searched for.
    pub fn resolve(&self, input: &str) -> Result<String, NoWebPage> {
        let page = resolve(input, &self.template())?;
        if page.len() > LONGEST { Err(NoWebPage) } else { Ok(page) }
    }

    /// The page with the results of a search, with "%s" in the place of the words.
    fn template(&self) -> String {
        let template = match &*self.engine {
            "google" => "https://www.google.com/search?q=%s",
            "bing" => "https://www.bing.com/search?q=%s",
            "brave" => "https://search.brave.com/search?q=%s",
            "kagi" => "https://kagi.com/search?q=%s",
            "ecosia" => "https://www.ecosia.org/search?q=%s",
            "custom" if is_template(self.custom.trim()) => self.custom.trim(),
            _ => DUCK_DUCK_GO,
        };
        template.to_owned()
    }
}

/// Whether the words go to a search page, and not into the name of the host.
fn is_template(template: &str) -> bool {
    let place = |words: &str| {
        let url = Url::parse(&template.replace("%s", words)).ok()?;
        matches!(url.scheme(), "http" | "https").then(|| url.authority().to_owned())
    };
    let first = place("a");
    template.contains("%s") && first.is_some() && first == place("b")
}

fn search(template: &str, words: &str) -> String {
    // These stay as they are in T3 Code.
    let words = percent_encode(words);
    let plain = [("%21", "!"), ("%27", "'"), ("%28", "("), ("%29", ")"), ("%2A", "*")];
    template.replace("%s", &plain.iter().fold(words, |words, (code, character)| words.replace(code, character)))
}

fn scheme(text: &str) -> Option<String> {
    Some(SCHEME.captures(text)?[1].to_lowercase())
}

fn is_this_computer(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(address)) => address.is_loopback() || address.is_unspecified(),
        Some(Host::Ipv6(address)) => address.is_loopback() || address.is_unspecified(),
        Some(Host::Domain(name)) => {
            let name = name.trim_end_matches('.').to_lowercase();
            name == "localhost" || name.ends_with(".localhost")
        }
        None => false,
    }
}

/// Completes an address. Servers on this computer rarely have a certificate, so they get "http".
fn complete(address: &str) -> Result<String, NoWebPage> {
    let address = address.trim();
    let scheme = scheme(address);
    if address.is_empty() || scheme.as_deref().is_some_and(|scheme| OTHER_SCHEMES.contains(&scheme)) {
        return Err(NoWebPage);
    }
    let is_complete = HAS_SCHEME.is_match(address)
        || (matches!(scheme.as_deref(), Some("http" | "https")) && !HAS_PORT.is_match(address));
    let with = |scheme: &str| Url::parse(&format!("{scheme}://{address}")).map_err(|_| NoWebPage);
    let url = if is_complete {
        Url::parse(address).map_err(|_| NoWebPage)?
    } else if IS_THIS_COMPUTER.is_match(address) {
        with("http")?
    } else {
        let url = with("https")?;
        if is_this_computer(&url) { with("http")? } else { url }
    };
    if matches!(url.scheme(), "http" | "https") { Ok(url.into()) } else { Err(NoWebPage) }
}

fn is_mail(address: &str) -> bool {
    let Some((name, domain)) = address.split_once('@') else { return false };
    let is_plain = |text: &str| !text.contains(|character: char| "@:/?#\\".contains(character));
    let labels: Vec<&str> = domain.strip_suffix('.').unwrap_or(domain).split('.').collect();
    let has_name = labels.last().is_some_and(|last| last.starts_with(char::is_alphabetic));
    let is_domain = labels.len() > 1 && labels.iter().all(|label| !label.is_empty());
    let is_here = || Url::parse(&format!("https://{address}")).is_ok_and(|url| is_this_computer(&url));
    !name.is_empty() && is_plain(name) && is_plain(domain) && is_domain && has_name && !is_here()
}

fn resolve(input: &str, template: &str) -> Result<String, NoWebPage> {
    let text = input.trim();
    if text.is_empty() || HAS_SCHEME.is_match(text) {
        return complete(text);
    }
    let has_slashes = WITHOUT_SCHEME.is_match(text);
    let address = if has_slashes { &text[2..] } else { text };
    // An address such as "//example.com" says everything but the scheme.
    let complete = |_: &str| complete(address);
    if address.contains(char::is_whitespace) {
        // Words are only an address if they begin with a host on this computer, or with a number
        // and a port, and go on with a path.
        let is_address = BEFORE_PATH.captures(address).is_some_and(|parts| {
            let pattern = if parts.get(2).is_some() { &*IS_HOST } else { &*IS_LOCALHOST };
            pattern.is_match(&parts[1])
        });
        if is_address && let Ok(page) = complete(text) {
            return Ok(page);
        }
        return Ok(search(template, text));
    }
    if let Some(scheme) = scheme(text) {
        let is_known = OTHER_SCHEMES.contains(&&*scheme);
        if is_known {
            return Err(NoWebPage);
        }
        if !HAS_PORT.is_match(text) {
            // Something like "std::vector" only looks as if it had a scheme.
            let is_web = matches!(&*scheme, "http" | "https");
            return if is_web { complete(text) } else { Ok(search(template, text)) };
        }
    }
    if !has_slashes && is_mail(address) {
        return Ok(search(template, text));
    }
    let authority = address.split(['/', '?', '#']).next().unwrap_or_default();
    let place = authority.rsplit_once('@').map_or(authority, |(_, place)| place);
    let port = place.rsplit_once(':').filter(|(_, port)| !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()));
    let host = port.map_or(place, |(host, _)| host);
    if (port.is_some() || IS_HOST.is_match(host) || IS_DOMAIN.is_match(host))
        && let Ok(page) = complete(text)
    {
        return Ok(page);
    }
    Ok(search(template, text))
}

/// A page's host, with its port if that is an unusual one.
pub fn host(url: &str) -> Option<String> {
    let url = Url::parse(url).ok()?;
    let host = url.host_str()?;
    Some(url.port().map_or_else(|| host.to_owned(), |port| format!("{host}:{port}")))
}

/// The same address without a name and a password.
pub fn without_credentials(url: &str) -> Option<String> {
    let mut url = Url::parse(url).ok()?;
    url.set_username("").ok()?;
    url.set_password(None).ok()?;
    Some(url.into())
}

/// An address without what every address has.
pub fn short(url: &str) -> String {
    let Some(host) = host(url) else { return url.to_owned() };
    let rest = Url::parse(url).map(|url| url[url::Position::BeforePath..].to_owned()).unwrap_or_default();
    let is_bare = rest == "/" || rest.starts_with("/?") || rest.starts_with("/#");
    format!("{host}{}", if is_bare { &rest[1..] } else { &rest })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(input: &str) -> String {
        Settings::default().resolve(input).unwrap()
    }

    #[test]
    fn addresses_open_directly() {
        for (input, expected) in [
            ("localhost:3000/?next=https://example.com", "http://localhost:3000/?next=https://example.com"),
            ("//127.0.0.1:44605/health", "http://127.0.0.1:44605/health"),
            ("//example.com/docs", "https://example.com/docs"),
            ("localhost:5173", "http://localhost:5173/"),
            ("127.0.0.1:3000/path", "http://127.0.0.1:3000/path"),
            ("my-box.tailnet.ts.net", "https://my-box.tailnet.ts.net/"),
            ("cnn.com", "https://cnn.com/"),
            ("devbox:8080", "https://devbox:8080/"),
            (" https://example.com/a b ", "https://example.com/a%20b"),
            ("localhost:3000?q=a b", "http://localhost:3000/?q=a%20b"),
            ("127.0.0.1:3000#a b", "http://127.0.0.1:3000/#a%20b"),
            ("[::1]:3000", "http://[::1]:3000/"),
            ("app.localhost:5173/hello world", "http://app.localhost:5173/hello%20world"),
            ("app.localhost/hello world", "http://app.localhost/hello%20world"),
            ("localhost?q=a b", "http://localhost/?q=a%20b"),
            ("localhost./health", "http://localhost./health"),
            ("192.168.1.5:3000", "https://192.168.1.5:3000/"),
            ("intranet\\report.pdf", "https://intranet/report.pdf"),
            ("127.0.0.2:3000/path", "http://127.0.0.2:3000/path"),
            ("0.0.0.0?debug=1", "http://0.0.0.0/?debug=1"),
            ("//alice@example.com", "https://alice@example.com/"),
            ("alice@example.com:8080", "https://alice@example.com:8080/"),
            ("alice@example.com/docs", "https://alice@example.com/docs"),
            ("alice@localhost", "http://alice@localhost/"),
            ("alice@app.localhost", "http://alice@app.localhost/"),
            ("alice@127.1", "http://alice@127.0.0.1/"),
            ("alice@192.168.1.5", "https://alice@192.168.1.5/"),
        ] {
            assert_eq!(page(input), expected, "{input}");
        }
    }

    #[test]
    fn everything_else_is_searched_for() {
        for (input, expected) in [
            ("weather", "weather"),
            ("how to center a div", "how%20to%20center%20a%20div"),
            ("what is https://example.com", "what%20is%20https%3A%2F%2Fexample.com"),
            ("//eslint-disable-next-line", "%2F%2Feslint-disable-next-line"),
            ("std::vector", "std%3A%3Avector"),
            ("note: buy milk", "note%3A%20buy%20milk"),
            ("localhost:3000 is not responding", "localhost%3A3000%20is%20not%20responding"),
            ("10.0.0.0/8 vs 172.16.0.0/12", "10.0.0.0%2F8%20vs%20172.16.0.0%2F12"),
            ("16:9/4:3 ratio", "16%3A9%2F4%3A3%20ratio"),
            ("alice@example.com", "alice%40example.com"),
            ("first.last+tag@mail.example.co.uk", "first.last%2Btag%40mail.example.co.uk"),
        ] {
            assert_eq!(page(input), format!("https://duckduckgo.com/?q={expected}"), "{input}");
        }
    }

    #[test]
    fn what_is_no_web_page_is_refused() {
        for input in ["mailto:alice@example.com", "javascript:alert(1)", "about:blank", "file:///etc", "", "ftp://a.b"]
        {
            assert_eq!(Settings::default().resolve(input), Err(NoWebPage), "{input}");
        }
    }

    #[test]
    fn searches_go_where_the_user_wants() {
        let settings = |raw: &str| serde_json::from_str::<Settings>(raw).unwrap();
        let google = settings(r#"{"browserSearchEngine":"google","browserDefaultZoomFactor":1}"#);
        assert_eq!(google.resolve("a div").unwrap(), "https://www.google.com/search?q=a%20div");
        let custom =
            |url: &str| settings(&format!(r#"{{"browserSearchEngine":"custom","browserCustomSearchUrl":"{url}"}}"#));
        let own = custom(" https://search.example/?q=%s&lang=en ");
        assert_eq!(own.resolve("a&b").unwrap(), "https://search.example/?q=a%26b&lang=en");
        for unusable in ["https://search.example/?q=", "javascript:alert('%s')", "https://%s.example.com/"] {
            assert_eq!(custom(unusable).resolve("x").unwrap(), "https://duckduckgo.com/?q=x", "{unusable}");
        }
    }

    #[test]
    fn short_addresses_leave_out_what_is_usual() {
        assert_eq!(short("https://example.com/"), "example.com");
        assert_eq!(short("http://localhost:5173/a?b#c"), "localhost:5173/a?b#c");
        assert_eq!(short("http://localhost:5173/?b"), "localhost:5173?b");
        assert_eq!(host("https://example.com:443/a").as_deref(), Some("example.com"));
        assert_eq!(host("nonsense"), None);
    }
}
