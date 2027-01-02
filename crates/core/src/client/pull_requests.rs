//! Reads the changes of a pull request. They come over HTTP, because they can be large.

use std::sync::Arc;

use tokio::{sync::mpsc::UnboundedSender, task::spawn_blocking};

use super::{backend::Update, http};
use crate::pull_request::{
    Reference,
    diff::{Colors, File, Page, Request},
};

/// Even the largest pull requests have fewer parts.
const MOST_PAGES: usize = 50;

/// What to show the changes of.
#[derive(Debug, PartialEq, Eq)]
pub struct DiffRequest {
    pub reference: Arc<Reference>,
    /// Only what this commit changed.
    pub commit: Option<Arc<str>>,
    /// Only this file, which was too large to come with the others.
    pub path: Option<Arc<str>>,
}

#[derive(Debug)]
pub enum DiffEvent {
    /// More files. The last page says so.
    Page {
        page: Page,
        is_last: bool,
    },
    /// The colours of a file, which arrive after the file itself.
    Colors {
        file: Arc<File>,
        colors: Arc<Colors>,
    },
    Failed(String),
}

/// Sends the changes page by page, and then the colours of each file.
pub async fn load(host: String, token: String, request: Arc<DiffRequest>, updates: UnboundedSender<Update>) {
    let send = |event| updates.send(Update::Diff(request.clone(), event)).is_ok();
    let mut files = Vec::new();
    let mut cursor = None;
    for number in 1..=MOST_PAGES {
        let page = match read(&host, &token, &request, cursor.as_deref()).await {
            Ok(page) => page,
            Err(reason) => {
                send(DiffEvent::Failed(reason));
                return;
            }
        };
        cursor.clone_from(&page.next);
        files.extend(page.files.iter().cloned());
        let is_last = cursor.is_none() || number == MOST_PAGES;
        if !send(DiffEvent::Page { page, is_last }) {
            return;
        }
        if is_last {
            break;
        }
    }
    for file in files.into_iter().filter(|file| !file.rows.is_empty()) {
        let colored = file.clone();
        let Ok(colors) = spawn_blocking(move || colored.colors()).await else { continue };
        if !send(DiffEvent::Colors { file, colors: colors.into() }) {
            return;
        }
    }
}

async fn read(host: &str, token: &str, request: &DiffRequest, cursor: Option<&str>) -> Result<Page, String> {
    let body = Request {
        reference: &request.reference,
        cursor,
        commit: request.commit.as_deref(),
        path: request.path.as_deref(),
    };
    let body = serde_json::to_vec(&body).map_err(|error| error.to_string())?;
    let answer = http::post(host, "/api/pull-requests/diff", "application/json", body.into(), Some(token)).await;
    let answer = answer.map_err(|error| error.to_string())?;
    let page = spawn_blocking(move || Page::parse(&answer)).await;
    page.ok().and_then(Result::ok).ok_or_else(|| "The server's answer was not understood".to_owned())
}
