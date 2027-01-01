use serde_json::{Value, json};

use super::*;

const DAY: i64 = 24 * 60 * 60 * 1000;

fn now() -> Ts {
    Ts::parse("2026-10-23T00:00:00.000Z").unwrap()
}

fn days_ago(days: i64) -> String {
    jiff::Timestamp::from_millisecond(now().0 - days * DAY).unwrap().to_string()
}

fn opened(days: i64, score: u32) -> Value {
    json!({ "openedAt": now().0 - days * DAY, "score": score, "picks": [] })
}

/// The user wrote in it a month ago. "project" and "environment" are their names.
fn thread(title: &str, more: Value) -> Subject {
    let at = days_ago(30);
    let mut raw = json!({ "id": title, "title": title, "createdAt": at, "updatedAt": at });
    raw.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    let thread: ThreadShell = serde_json::from_str(&raw.to_string()).unwrap();
    let name = |key| raw.get(key).and_then(Value::as_str).map(Arc::from);
    Subject::new(thread.into(), name("project"), name("environment"))
}

fn plain(title: &str) -> Subject {
    thread(title, json!({}))
}

fn active(title: &str, days: i64) -> Subject {
    thread(title, json!({ "latestUserAuthoredMessageAt": days_ago(days) }))
}

fn busy(title: &str, days: i64, score: u32) -> Subject {
    thread(title, json!({ "latestUserAuthoredMessageAt": days_ago(days), "opens": opened(days, score) }))
}

fn index(subjects: Vec<Subject>) -> Index {
    let places = subjects.iter().enumerate().map(|(place, subject)| (subject.thread.id.clone(), place)).collect();
    Index { subjects, places }
}

fn titles(found: &[Found]) -> Vec<String> {
    found.iter().map(|found| found.thread.title.to_string()).collect()
}

fn search(query: &str, subjects: Vec<Subject>) -> Vec<String> {
    titles(&index(subjects).search(query, None, now()))
}

fn finds(query: &str, subject: Subject) -> bool {
    !search(query, vec![subject]).is_empty()
}

#[test]
fn whole_words_come_before_beginnings_and_parts_of_words() {
    let found = search(
        "auth",
        vec![active("Fix oauth redirect", 0), plain("Authentication cleanup"), plain("Share auth across worktrees")],
    );
    assert_eq!(found, ["Share auth across worktrees", "Authentication cleanup", "Fix oauth redirect"]);
    let found = search("share auth", vec![busy("Share authentication cleanup", 0, 12), plain("Auth to share")]);
    assert_eq!(found, ["Auth to share", "Share authentication cleanup"]);
    assert_eq!(search("किताब", vec![active("मेरी किताबें", 0), plain("मेरी किताब")]), ["मेरी किताब", "मेरी किताबें"]);
    assert_eq!(search(".ts", vec![plain("Fix parser.tsx"), plain("Rename index.ts")])[0], "Rename index.ts");
}

#[test]
fn words_start_in_the_middle_of_names() {
    for (title, query) in [
        ("useThreadSearch hook", "search"),
        ("fix/sidebar-perf", "perf"),
        ("Upgrade to pnpm12", "12"),
        ("Fix JSONSchema parsing", "sch"),
        ("Add v2API client", "api"),
        ("实现全文搜索", "搜索"),
        ("新しい検索機能", "検索"),
        ("⚠️Fix login", "fix"),
    ] {
        assert!(finds(query, plain(title)), "{query} in {title}");
    }
    for (title, query) in [("Decision log", "ci"), ("किताब सूची", "ताब"), ("Julius’s notes", "s")]
    {
        assert!(!finds(query, plain(title)), "{query} in {title}");
    }
}

#[test]
fn case_and_accents_do_not_matter() {
    for title in ["Résumé", "Re\u{301}sume\u{301}"] {
        for query in ["resume", "RÉSUMÉ", "re\u{301}sume\u{301}"] {
            let rank = plain(title).rank(&Query::new(query), false, now()).unwrap();
            assert_eq!(rank.quality, WHOLE_NAME, "{query} in {title}");
        }
    }
    assert!(finds("ド", plain("ト\u{3099}ア")));
    assert!(finds("don't", plain("Don’t merge yet")));
}

#[test]
fn use_decides_between_equals() {
    let found = search("goldbug", vec![active("Goldbug epilogue", 20), active("Goldbug processes", 1)]);
    assert_eq!(found, ["Goldbug processes", "Goldbug epilogue"]);
    let often = json!({ "latestUserAuthoredMessageAt": days_ago(40), "opens": opened(1, 12) });
    let found = search("goldbug", vec![active("Goldbug processes", 1), thread("Goldbug notes", often)]);
    assert_eq!(found, ["Goldbug notes", "Goldbug processes"]);
    let found = search(
        "triage",
        vec![
            thread("Daily triage run", json!({ "createdAt": days_ago(0), "latestUserMessageAt": days_ago(0) })),
            thread("Triage settled", json!({ "createdAt": days_ago(2), "settledOverride": "settled" })),
            active("Triage active", 2),
            thread("Triage pinned", json!({ "createdAt": days_ago(2), "pinnedAt": days_ago(2) })),
        ],
    );
    assert_eq!(found, ["Triage pinned", "Triage active", "Triage settled", "Daily triage run"]);
}

#[test]
fn everything_about_a_thread_counts() {
    let trim = || {
        let pull_request = json!({ "number": 22889, "repository": "pingdotgg/t3code",
            "url": "https://github.com/pingdotgg/t3code/pull/22889",
            "snapshot": { "state": "open", "title": "Smaller MCP payloads" } });
        let more = json!({ "id": "thread-5fe6f59c-4976", "branch": "t3/trim-mcp-models", "project": "t3code",
            "environment": "BeeBox", "pullRequests": [pull_request] });
        thread("Trim model lists", more)
    };
    for query in [
        "#22889",
        "22889",
        "trim mcp",
        "payloads t3code",
        "models trim",
        "\"mcp payloads\"",
        "\"t3/trim-mcp-models\"",
        "\"pr 22889\"",
        "t3code#22889",
        "github.com/pingdotgg/t3code/pull/22889",
        "https://github.com/pingdotgg/t3code/pull/22889/files",
        "5fe6f59c",
        "beebox",
    ] {
        assert!(finds(query, trim()), "{query}");
    }
    for query in
        ["trim lakebed", "\"payloads mcp\"", "github.com", "github.com/pingdotgg/t3code/pull/2288", "#", "\"#\""]
    {
        assert!(!finds(query, trim()), "{query}");
    }
    // The prefix that the app gives its branches says nothing.
    let connect = json!({ "branch": "t3/diagnose-connect", "project": "t3code", "opens": opened(0, 6) });
    let found = search("t3 connect", vec![thread("Connect fails", connect), plain("T3 Connect tunnels")]);
    assert_eq!(found[0], "T3 Connect tunnels");
}

#[test]
fn words_spread_over_several_things_are_an_accident() {
    let linked = |titles: &[&str]| -> Value {
        let pull_request = |(index, title)| json!({ "number": 200 + index, "snapshot": { "title": title } });
        titles.iter().enumerate().map(pull_request).collect()
    };
    let request = json!({ "pullRequests": linked(&["fix model picker", "CI speedups"]) });
    assert!(!finds("fix ci", thread("Certificate request", request)));
    for query in ["lakebed perf", "lakebed beebox", "lakebed on beebox", "lakebed beebox perf"] {
        let more = json!({ "project": "lakebed", "environment": "BeeBox",
            "pullRequests": linked(&["perf: faster cold starts"]) });
        assert!(finds(query, thread("Weekly notes", more)), "{query}");
    }
}

#[test]
fn a_mistake_is_forgiven_if_nothing_else_fits() {
    let of = |query: &str, titles: &[&str]| search(query, titles.iter().map(|title| plain(title)).collect());
    assert_eq!(of("railwya", &["Alternatives to Railway", "Trim lists"]), ["Alternatives to Railway"]);
    assert_eq!(of("trim mpc", &["Trim MCP model lists"]), ["Trim MCP model lists"]);
    assert_eq!(of("drga", &["Restore drag handles", "Organize indicators"]), ["Restore drag handles"]);
    assert_eq!(of("t3coed", &["t3code perf audit", "Other"]), ["t3code perf audit"]);
    assert_eq!(of("githbu", &["GitHub API usage", "Other"]), ["GitHub API usage"]);
    assert_eq!(of("srv", &["Server restart", "Other"]), ["Server restart"]);
    assert_eq!(of("ilde", &["App Builder", "Idle tunnels"]), ["Idle tunnels", "App Builder"]);
    assert_eq!(of("cmd enter", &["Fix Cmd+Enter", "Open links external"]), ["Fix Cmd+Enter"]);
    for (query, title) in [("ing", "Nightly build fix"), ("cron", "Config cleanup"), ("the", "Fix sidebar lag")] {
        assert!(!finds(query, plain(title)), "{query} in {title}");
    }
    let number = json!({ "pullRequests": [{ "number": 22189 }] });
    assert!(!finds("22889", thread("Stats", number)), "another number is another pull request");
    assert!(finds("fix the sidebar", plain("Fix Sidebar Lag")), "a filler is not needed");
}

#[test]
fn words_can_be_typed_together() {
    for (query, title) in [
        ("fixsid", "Feature: Fix sidebar lag"),
        ("vscode", "VS Code settings"),
        ("t3co", "T3 Code"),
        ("dont", "Don’t merge yet"),
        ("vscodesettings", "VS Code's settings"),
    ] {
        assert!(finds(query, plain(title)), "{query} in {title}");
    }
    for (query, title) in [("fsl", "Fix sidebar lag"), ("inth", "Link it in thread")] {
        assert!(!finds(query, plain(title)), "{query} in {title}");
    }
}

#[test]
fn quotes_ask_for_exactly_these_words() {
    let all = || ["Fix sidebar lag", "Sidebar scroll lag", "Fix sidebar lagging", "Lag in the sidebar"].map(plain);
    assert_eq!(search("sidebar lag", all().into()).len(), 4);
    assert_eq!(search("\"sidebar lag", all().into()).len(), 4, "still being typed");
    for query in ["\"sidebar lag\"", "“Sidebar  Lag”"] {
        assert_eq!(search(query, all().into()), ["Fix sidebar lag"]);
    }
    for query in ["\"sidebra lag\"", "\"fix the sidebar\"", "\"\"", "  "] {
        assert!(search(query, all().into()).is_empty(), "{query}");
    }
}

#[test]
fn the_name_of_a_pull_request_or_an_issue_finds_its_threads_first() {
    let url = "https://github.com/pingdotgg/t3code/pull/22889";
    let issue_url = "https://github.com/pingdotgg/t3code/issues/22889";
    let first = |query: &str| {
        let issue = |key: &str, url: &str| json!([{ "displayKey": key, "title": "Crash", "scope": "pingdotgg/t3code", "url": url }]);
        let pull_request = |number: u32, repository: &str, url: String| json!([{ "number": number, "repository": repository, "url": url }]);
        let subjects = vec![
            thread(query, json!({ "id": "same", "pinnedAt": days_ago(0) })),
            thread(
                "Repo named issues",
                json!({ "pullRequests": pull_request(7, "acme/issues", "https://github.com/acme/issues/pull/7".into()) }),
            ),
            thread("Linear work", json!({ "issues": issue("ENG-41", "https://linear.app/acme/issue/ENG-41/x") })),
            thread(
                "Shipped it",
                json!({ "pullRequests": pull_request(22889, "pingdotgg/t3code", format!("{url}/files")) }),
            ),
            thread("Crash report", json!({ "issues": issue("#22889", &format!("{issue_url}#top")) })),
        ];
        let found = index(subjects).search(query, None, now());
        let named = found[0].pull_request.as_ref().map(|pull_request| pull_request.number);
        (titles(&found), named)
    };
    for query in ["22889", "#22889", "pingdotgg/t3code#22889"] {
        assert_eq!(first(query).0[..2], ["Shipped it", "Crash report"], "{query}");
        assert_eq!(first(query).1, Some(22889));
    }
    for query in ["pr 22889", url, &format!("{url}/files?w=1")] {
        assert_eq!(first(query).0[0], "Shipped it", "{query}");
    }
    for query in ["issue 22889", issue_url] {
        assert_eq!(first(query).0[0], "Crash report", "{query}");
        assert_eq!(first(query).1, None);
    }
    assert_eq!(first("eng-41").0[0], "Linear work");
    for query in [&format!("{url}abc"), "2288", "https://github.com/acme/issues/pull/8"] {
        assert_eq!(first(query).0[0], *query);
    }
}

fn message(thread: &str, author: &str, quality: f64, hits: u32) -> MessageMatch {
    let raw = json!({ "threadId": thread, "projectId": "p", "source": author, "snippet": "We made the sidebar quick",
        "messageCreatedAt": null, "quality": quality, "hits": hits });
    serde_json::from_str(&raw.to_string()).unwrap()
}

#[test]
fn threads_with_the_words_in_their_messages_come_last() {
    let index = index(vec![plain("Agent"), plain("User"), plain("Phrase"), plain("Quick sidebar"), plain("Part")]);
    let matches = vec![
        message("Part", "user", 0.3, 50),
        message("Agent", "assistant", 1., 2),
        message("User", "user", 1., 1),
        message("gone", "user", 2., 1),
        message("Quick sidebar", "user", 1., 1),
        message("Phrase", "assistant", 1.25, 1),
    ];
    let messages = Messages::new("sidebar".into(), matches, &index, None, false, now());
    let found = index.search("sidebar", Some(&messages), now());
    assert_eq!(titles(&found), ["Quick sidebar", "Phrase", "User", "Agent", "Part"]);
    assert_eq!(found[0].excerpt, None, "the title says enough");
    let excerpt = found[2].excerpt.as_ref().unwrap();
    assert_eq!((excerpt.author, &excerpt.text[excerpt.marks[0].clone()]), (Author::User, "sidebar"));
}

#[test]
fn a_message_says_more_than_the_name_of_a_project() {
    let in_project = |title| thread(title, json!({ "project": "sidebar" }));
    let index = index(vec![in_project("One"), in_project("Two"), plain("Written"), plain("Sidebar lag")]);
    let messages = |open: Option<&str>, is_settled| {
        let open = open.map(Id::from);
        let matches = vec![message("Written", "user", 1., 1)];
        Messages::new("sidebar".into(), matches, &index, open.as_ref(), is_settled, now())
    };
    let found = |typed, messages: &Messages| titles(&index.search(typed, Some(messages), now()));
    assert_eq!(found("sidebar", &messages(None, false)), ["Sidebar lag", "Written", "One", "Two"]);
    for messages in [messages(Some("Written"), false), messages(None, true)] {
        assert_eq!(found("sidebar", &messages), ["Sidebar lag", "One", "Two", "Written"]);
    }
    assert_eq!(found("sideba", &messages(None, false)).last().unwrap(), "Written", "these are for other words");
}

#[test]
fn results_stay_while_the_query_goes_on() {
    let messages = Messages { query: "Side bar".into(), ..Messages::default() };
    assert!(["side", "side bars", "SIDE BAR "].iter().all(|typed| messages.resemble(typed)));
    assert!(!["", "bar"].iter().any(|typed| messages.resemble(typed)));
}

#[test]
fn messages_are_only_searched_for_words() {
    let text = |typed: &str| MessageQuery::new(typed, None).map(|query| query.text.to_string());
    assert_eq!(text(" fix ci ").as_deref(), Some("fix ci"));
    assert_eq!(text("部署").as_deref(), Some("部署"));
    for noise in ["", "ci", "a b", "é"] {
        assert_eq!(text(noise), None, "{noise}");
    }
    assert_eq!(text(&"🚀ab ".repeat(100)).unwrap().encode_utf16().count(), 199);
}

#[test]
fn marks_are_where_the_words_are() {
    let marked = |message: &str, query: &str| -> Vec<String> {
        text::marks(message, query).into_iter().map(|mark| message[mark].to_owned()).collect()
    };
    assert_eq!(marked("Le Café résumé ci", "CAFE resume ci"), ["Café", "résumé"]);
    assert_eq!(marked("Le Cafe\u{301} ouvert", "cafe"), ["Cafe\u{301}"]);
    assert_eq!(marked("किताबें पढ़ो", "किताब"), ["किताबें"]);
    assert_eq!(marked("שלוםעולם", "שלום עולם"), ["שלוםעולם"]);
    assert_eq!(marked("drafts and FTS", "fts"), ["FTS"]);
    assert_eq!(marked("7cafe52bb8 cafe", "cafe"), ["cafe"]);
    assert_eq!(marked("the sidebar lag, sidebar", "\"sidebar lag\""), ["sidebar lag"]);
}
