//! What is being written, and how it gets to the server.

use std::{path::PathBuf, sync::Arc, time::Duration};

use gpui::{App, AppContext, Context, Entity, Image, PathPromptOptions, SharedString, Window};
use r3code_core::{
    attachment::{self, File, Kind},
    client::{Asset, Bytes, Checkout, Command},
    model::{Host, Id, Key, ModelSelection, Project, ThreadShell, new_id},
    prompt::{LONGEST_TEXT, Prompt, Target, Workspace, title},
};

use super::{Overlay, Root};
use crate::{
    assets::Icon,
    attachments::{Attached, Progress},
    composer::{Action, Press},
    editor::{Editor, Pasted},
    landing::Settings,
    ui,
    viewer::{AddToChat, Gallery, Shown},
};

/// Uploads that take longer say so.
const PATIENCE: Duration = Duration::from_millis(400);

/// A prompt that is being written.
pub struct Draft {
    /// Where it will be sent to. The files are already there.
    pub host: Host,
    pub editor: Entity<Editor>,
    pub files: Vec<Attached>,
    /// Pictures of the thread that will be among the files once they are here, with their names.
    pub awaited: Vec<(Asset, SharedString)>,
    /// What the user chose. Without it, a thread keeps its model.
    pub model: Option<ModelSelection>,
    /// The prompt that is on its way to the server.
    pub sending: Option<Id>,
    pub problem: Option<Problem>,
}

/// Something that did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub title: &'static str,
    pub reason: SharedString,
}

impl Problem {
    pub fn new(title: &'static str, reason: impl Into<SharedString>) -> Self {
        Self { title, reason: reason.into() }
    }
}

impl Draft {
    pub fn new(host: Host, editor: Entity<Editor>) -> Self {
        Self { host, editor, files: Vec::new(), awaited: Vec::new(), model: None, sending: None, problem: None }
    }

    /// Whether there is nothing to send.
    pub fn is_blank(&self, cx: &App) -> bool {
        self.files.is_empty() && self.editor.read(cx).draft().is_blank()
    }

    /// Whether anything would be lost without it.
    pub fn is_needed(&self, cx: &App) -> bool {
        self.model.is_some() || self.sending.is_some() || !self.awaited.is_empty() || !self.is_blank(cx)
    }
}

impl Root {
    pub(super) fn draft(&self) -> &Draft {
        &self.drafts[&self.open]
    }

    fn draft_mut(&mut self) -> &mut Draft {
        self.drafts.get_mut(&self.open).expect("whatever is open has a draft")
    }

    /// The thread that is open, if the server has listed it already.
    fn open_thread(&self) -> Option<&Arc<ThreadShell>> {
        self.listed.all.thread(self.open.as_ref()?)
    }

    /// The project of a new thread: what the user picked, or else where they wrote last.
    pub(super) fn project(&self) -> Option<&Arc<Project>> {
        match &self.new_project {
            Some(key) => self.listed.all.project(key),
            None => self.listed.all.project_of(self.example.as_ref()?),
        }
    }

    /// The model that the next prompt goes to.
    pub(super) fn model(&self) -> Option<ModelSelection> {
        if let Some(chosen) = &self.draft().model {
            return Some(chosen.clone());
        }
        if self.open.is_some() {
            return self.open_thread()?.model_selection.clone();
        }
        // Other computers can have other models.
        let (host, models) = (self.host(), &self.here().models);
        let example = self.example.as_ref().and_then(|thread| Some((thread.host, thread.model_selection.as_ref()?)));
        let last = self.last_model.as_ref().map(|(host, model)| (*host, model)).or(example);
        let last = last.filter(|(sent_to, model)| *sent_to == host || models.has(model)).map(|(_, model)| model);
        models.first_choice(self.project().map(|project| &**project), last)
    }

    /// What the agent may do without asking.
    pub(super) fn access(&self) -> Option<(Icon, SharedString)> {
        let mode = match &self.open {
            Some(_) => self.open_thread()?.runtime_mode.clone(),
            None => {
                let models = &self.here().models;
                Some(models.runtime_mode(self.project().filter(|_| models.is_known())?))
            }
        };
        Some(match &*mode? {
            "approval-required" => (Icon::Lock, "Supervised".into()),
            "auto-accept-edits" => (Icon::PenLine, "Auto-accept edits".into()),
            "auto" => (Icon::ShieldCheck, "Auto".into()),
            "full-access" => (Icon::ShieldOff, "Full access".into()),
            other => (Icon::Shield, SharedString::new(other)),
        })
    }

    /// Where a new thread works. `None` while that is not known yet.
    fn workspace(&self) -> Option<Workspace> {
        let models = &self.here().models;
        let project = self.project().filter(|_| models.is_known())?;
        let checkout = self.here().checkouts.get(&project.workspace_root)?;
        let is_worktree = checkout.is_repository
            && checkout.base.is_some()
            && !models.is_scratch(project)
            && models.prefers_worktree(project, checkout.prefers_worktree);
        Some(if is_worktree {
            let start_from_origin = checkout.has_remote && models.starts_from_origin();
            Workspace::Worktree { base_ref: checkout.base.clone(), start_from_origin }
        } else {
            Workspace::Folder
        })
    }

    /// Describes how a new thread starts.
    pub(super) fn settings(&self) -> Settings {
        let access = self.access();
        let checkout = self.project().and_then(|project| self.here().checkouts.get(&project.workspace_root));
        let (Some(checkout), Some(workspace)) = (checkout, self.workspace()) else {
            return Settings { access, ..Settings::default() };
        };
        match workspace {
            Workspace::Worktree { base_ref, start_from_origin } => {
                let remote = if start_from_origin { " (remote)" } else { "" };
                Settings {
                    folder: Some((Icon::FolderGit, "New worktree".into())),
                    branch: base_ref.map(|base| format!("From {base}{remote}").into()),
                    access,
                }
            }
            Workspace::Folder if checkout.is_repository => Settings {
                folder: Some((Icon::Folder, "Current checkout".into())),
                branch: checkout.branch.as_ref().map(ui::shared),
                access,
            },
            Workspace::Folder => Settings { access, ..Settings::default() },
        }
    }

    /// Finds out what a new thread can start from, once its project is known.
    pub(super) fn follow_project(&mut self, cx: &mut Context<Self>) {
        if self.open.is_some() {
            self.asked_checkout = None;
            return;
        }
        self.move_draft(self.host(), cx);
        let folder = self.project().map(|project| (project.host, project.workspace_root.clone()));
        if self.asked_checkout != folder {
            if let Some((host, folder)) = &folder {
                self.clients.send(*host, Command::LoadCheckout(folder.clone()));
            }
            self.asked_checkout = folder;
        }
    }

    /// Takes the files of a new thread to another computer, where its project is.
    fn move_draft(&mut self, host: Host, cx: &mut Context<Self>) {
        let draft = self.drafts.get_mut(&None).filter(|draft| draft.sending.is_none() && draft.host != host);
        let Some(draft) = draft else { return };
        draft.model = None;
        draft.host = host;
        for attached in &mut draft.files {
            self.clients.send(attached.host, Command::Discard(attached.id.clone()));
            attached.host = host;
            attached.progress = Progress::Uploading { is_slow: false };
            self.clients.send(host, Command::Upload { id: attached.id.clone(), file: attached.file.clone() });
            Self::watch(attached.id.clone(), cx);
        }
        self.fit_composer(cx);
        cx.notify();
    }

    pub(super) fn set_checkout(
        &mut self,
        host: Host,
        folder: Arc<str>,
        checkout: Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.told[host.0].checkouts.insert(folder, checkout);
        self.send_if_ready(window, cx);
    }

    /// Starts over with a new thread in this project, or in none. What was written stays.
    pub(super) fn start_in(&mut self, project: Option<Key>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(None, window, cx);
        match project {
            Some(project) => self.set_project(project, cx),
            None => {
                self.awaits_scratch = true;
                self.clients.send(Host::LOCAL, Command::LoadScratch);
            }
        }
    }

    pub(super) fn set_scratch(&mut self, project: Result<Id, String>, cx: &mut Context<Self>) {
        // The user may have picked a project in the meantime.
        if !std::mem::take(&mut self.awaits_scratch) {
            return;
        }
        match project {
            Ok(project) => self.set_project(Key::new(Host::LOCAL, project), cx),
            Err(reason) => self.complain(&None, Problem::new("Couldn't start without a project", reason), cx),
        }
    }

    fn set_project(&mut self, project: Key, cx: &mut Context<Self>) {
        self.awaits_scratch = false;
        self.new_project = Some(project);
        self.follow_project(cx);
        self.tell_sidebar(cx);
        cx.notify();
    }

    pub(super) fn complain(&mut self, draft: &Option<Key>, problem: Problem, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(draft) {
            draft.problem = Some(problem);
        }
        self.fit_composer(cx);
        cx.notify();
    }

    pub(super) fn press(&mut self, press: &Press, window: &mut Window, cx: &mut Context<Self>) {
        match press {
            Press::Attach => self.pick_files(window, cx),
            Press::Open(id) => self.open_file(id, window, cx),
            Press::Remove(id) => self.remove(id, cx),
            Press::Retry(id) => self.retry(id, cx),
            Press::Model => self.toggle_models(window, cx),
            Press::Act => self.submit(window, cx),
            Press::Project => self.pick_project(window, cx),
            Press::NoProject => self.start_in(None, window, cx),
            Press::Dismiss => {
                self.draft_mut().problem = None;
                self.fit_composer(cx);
                cx.notify();
            }
        }
    }

    /// Lets the user choose files with the system's own dialog.
    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let draft = self.open.clone();
        let options =
            PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            _ = this.update_in(cx, |this, window, cx| {
                match picked {
                    Ok(Ok(Some(paths))) => this.attach_paths(draft, paths, cx),
                    Ok(Err(error)) => {
                        let reason = error.to_string().lines().next().unwrap_or_default().to_owned();
                        this.complain(&draft, Problem::new("Couldn't open the file dialog", reason), cx);
                    }
                    // Nothing was picked.
                    Ok(Ok(None)) | Err(_) => {}
                }
                this.draft().editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            });
        })
        .detach();
    }

    pub(super) fn attach_paths(&mut self, draft: Option<Key>, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let read = move || paths.iter().take(attachment::MOST + 1).map(|path| File::read(path)).collect();
        self.attach_when_read(draft, read, cx);
    }

    pub(super) fn attach_pasted(&mut self, pasted: Vec<Pasted>, cx: &mut Context<Self>) {
        let read = move || {
            let read = |pasted: &Pasted| match pasted {
                Pasted::Path(path) => File::read(path),
                Pasted::Image(Image { format, bytes, .. }) => {
                    // Drawings are "image/svg+xml".
                    let ending = format.mime_type().split(['/', '+']).nth(1).unwrap_or("png");
                    File::new(&format!("image.{ending}"), bytes.clone())
                }
            };
            pasted.iter().map(read).collect()
        };
        self.attach_when_read(self.open.clone(), read, cx);
    }

    /// Reads files in the background, because they can be large or far away.
    fn attach_when_read(
        &mut self,
        draft: Option<Key>,
        read: impl FnOnce() -> Vec<Result<File, attachment::Error>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let files = cx.background_spawn(async move { read() });
        cx.spawn(async move |this, cx| {
            let files = files.await;
            _ = this.update(cx, |this, cx| this.attach(&draft, files, cx));
        })
        .detach();
    }

    fn attach(&mut self, key: &Option<Key>, files: Vec<Result<File, attachment::Error>>, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get_mut(key).filter(|draft| draft.sending.is_none()) else { return };
        draft.problem = None;
        for file in files {
            let checked = file.and_then(|file| {
                attachment::check(draft.files.iter().map(|attached| &*attached.file), &file)?;
                Ok(file)
            });
            match checked {
                Ok(file) => {
                    let (id, file) = (new_id(), Arc::new(file));
                    let host = draft.host;
                    self.clients.send(host, Command::Upload { id: id.clone(), file: file.clone() });
                    Self::watch(id.clone(), cx);
                    draft.files.push(Attached { id, host, file, progress: Progress::Uploading { is_slow: false } });
                }
                Err(error) => draft.problem = Some(Problem::new("Not attached", error.to_string())),
            }
        }
        self.fit_composer(cx);
        cx.notify();
    }

    /// Attaches a picture of the open thread, which the server has to hand over first.
    pub(super) fn add_picture(&mut self, picture: &AddToChat, cx: &mut Context<Self>) {
        let AddToChat { asset, name } = picture;
        let draft = self.draft_mut();
        if draft.sending.is_some() || draft.awaited.iter().any(|(awaited, _)| awaited == asset) {
            return;
        }
        draft.awaited.push((asset.clone(), name.clone()));
        draft.problem = None;
        self.clients.send(self.draft().host, Command::LoadFile(asset.clone()));
        self.fit_composer(cx);
        cx.notify();
    }

    /// Attaches a picture that arrived to the prompts that wait for it.
    pub(super) fn add_loaded(
        &mut self,
        host: Host,
        asset: &Asset,
        file: &Result<Bytes, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut waiting = Vec::new();
        for (key, draft) in self.drafts.iter_mut().filter(|(_, draft)| draft.host == host) {
            if let Some(index) = draft.awaited.iter().position(|(awaited, _)| awaited == asset) {
                waiting.push((key.clone(), draft.awaited.remove(index).1));
            }
        }
        for (key, name) in waiting {
            match file {
                Ok(bytes) => self.attach(&key, vec![File::new(&name, bytes.clone())], cx),
                Err(reason) => self.complain(&key, Problem::new("Couldn't add the picture", reason.clone()), cx),
            }
            if key != self.open {
                continue;
            }
            let has_failed = self.draft().problem.is_some();
            // A prompt should not go out without a picture that belongs to it.
            self.is_eager &= !has_failed;
            if let Some(Overlay::Viewer(viewer)) = self.overlay.clone() {
                if has_failed {
                    // The notice could be behind the picture.
                    self.close_overlay(window, cx);
                } else {
                    viewer.update(cx, |viewer, cx| viewer.confirm(asset, cx));
                }
            }
        }
        self.send_if_ready(window, cx);
    }

    /// Says that a file is still on its way, if it takes long.
    fn watch(id: Id, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            _ = this.update(cx, |this, cx| {
                if let Some(attached) = this.attached(&id)
                    && matches!(attached.progress, Progress::Uploading { .. })
                {
                    attached.progress = Progress::Uploading { is_slow: true };
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn attached(&mut self, id: &Id) -> Option<&mut Attached> {
        self.drafts.values_mut().flat_map(|draft| &mut draft.files).find(|attached| attached.id == *id)
    }

    pub(super) fn uploaded(&mut self, id: &Id, result: Result<(), String>) {
        if let Some(attached) = self.attached(id) {
            attached.progress = result.map_or_else(|reason| Progress::Failed(reason.into()), |()| Progress::Done);
        }
    }

    fn remove(&mut self, id: &Id, cx: &mut Context<Self>) {
        let draft = self.draft_mut();
        if draft.sending.is_none() {
            draft.files.retain(|attached| attached.id != *id);
            draft.problem = None;
            let host = draft.host;
            self.clients.send(host, Command::Discard(id.clone()));
            self.fit_composer(cx);
            cx.notify();
        }
    }

    fn retry(&mut self, id: &Id, cx: &mut Context<Self>) {
        if let Some(attached) = self.attached(id) {
            attached.progress = Progress::Uploading { is_slow: false };
            let (host, file) = (attached.host, attached.file.clone());
            self.clients.send(host, Command::Upload { id: id.clone(), file });
            Self::watch(id.clone(), cx);
            self.draft_mut().problem = None;
            self.fit_composer(cx);
            cx.notify();
        }
    }

    /// Shows an attached image together with the others.
    fn open_file(&mut self, id: &Id, window: &mut Window, cx: &mut Context<Self>) {
        let images: Vec<_> = self.draft().files.iter().filter(|attached| attached.file.is_image()).collect();
        let Some(index) = images.iter().position(|attached| attached.id == *id) else { return };
        let shown = images.into_iter().map(|attached| Shown {
            asset: Asset::Upload(attached.id.clone()),
            name: ui::shared(&attached.file.name),
            size: None,
            preview: None,
        });
        let gallery = Gallery { host: self.draft().host, shown: shown.collect(), index, is_draft: true };
        self.view(&gallery, window, cx);
    }

    /// Sends what is written, if there is anything.
    pub(super) fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.is_eager = false;
        let draft = self.draft();
        if draft.sending.is_some() || draft.awaited.is_empty() && draft.is_blank(cx) {
            return;
        }
        if self.here().offline.is_some() {
            // The notice says what is wrong, but may not show yet.
            self.show_notice(self.host(), true, cx);
            return;
        }
        if !draft.awaited.is_empty() {
            // It goes out as soon as these pictures are here.
            self.is_eager = true;
            return;
        }
        let text: Arc<str> = draft.editor.read(cx).draft().text().trim().into();
        let has_failed = draft.files.iter().any(|attached| matches!(attached.progress, Progress::Failed(_)));
        let key = self.open.clone();
        if text.encode_utf16().count() > LONGEST_TEXT {
            self.complain(&key, Problem::new("The prompt is too long", "It can have at most 120,000 characters."), cx);
            return;
        }
        if has_failed {
            let reason = "Try again with the failed ones, or remove them.";
            self.complain(&key, Problem::new("Some attachments are missing", reason), cx);
            return;
        }
        let model = self.model();
        let (thread, target) = match &self.open {
            Some(thread) => {
                let is_steer = self.thread.read(cx).action() == Action::Stop;
                (thread.id.clone(), Target::Thread { is_steer })
            }
            None => {
                let Some(project) = self.project().cloned() else {
                    self.pick_project(window, cx);
                    return;
                };
                let Some(workspace) = self.workspace() else {
                    // It goes out as soon as the server has said how threads start here.
                    self.is_eager = true;
                    return;
                };
                let files = self.draft().files.iter().map(|attached| (attached.file.kind, &*attached.file.name));
                let target = Target::New {
                    project: project.id.clone(),
                    title: title(&text, files.collect::<Vec<(Kind, &str)>>()),
                    workspace,
                    runtime_mode: self.here().models.runtime_mode(&project),
                };
                (new_id(), target)
            }
        };
        let Some(model) = model else {
            let reason = "T3 Code has no model that is ready.";
            self.complain(&key, Problem::new("Couldn't send the prompt", reason), cx);
            return;
        };
        let host = self.host();
        let draft = self.draft_mut();
        let attachments = draft.files.iter().map(|attached| attached.id.clone()).collect();
        let prompt = Prompt { id: new_id(), thread, text, attachments, model, target };
        draft.sending = Some(prompt.id.clone());
        draft.problem = None;
        draft.editor.clone().update(cx, |editor, _| editor.set_locked(true));
        self.clients.send(host, Command::Send(prompt.into()));
        self.fit_composer(cx);
        cx.notify();
    }

    /// Sends a prompt that only waited for something from the server.
    pub(super) fn send_if_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.is_eager {
            self.submit(window, cx);
        }
    }

    /// The server took a prompt, or did not.
    pub(super) fn sent(
        &mut self,
        host: Host,
        prompt: &Prompt,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_new = matches!(prompt.target, Target::New { .. });
        let thread = Some(Key::new(host, prompt.thread.clone()));
        let key = thread.clone().filter(|_| !is_new);
        let Some(draft) = self.drafts.get_mut(&key).filter(|draft| draft.sending.as_ref() == Some(&prompt.id)) else {
            return;
        };
        draft.sending = None;
        draft.editor.clone().update(cx, |editor, _| editor.set_locked(false));
        if let Err(reason) = result {
            self.complain(&key, Problem::new("Couldn't send the prompt", reason), cx);
            // The user may have picked a project on another computer in the meantime.
            self.follow_project(cx);
            return;
        }
        self.last_model = Some((host, prompt.model.clone()));
        self.drafts.remove(&key);
        if is_new {
            // What was the page for this thread is the thread now.
            self.history.replace(&None, &thread);
            self.follow_history(cx);
        }
        if key == self.open {
            if is_new {
                self.new_project = None;
                self.show(thread, window, cx);
            } else {
                self.open_editor(window, cx);
                self.thread.update(cx, |thread, cx| thread.show_end(cx));
            }
        } else {
            // The user went on to something else.
            self.tell_sidebar(cx);
        }
        cx.notify();
    }

    fn toggle_models(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Some(Overlay::Models(_))) {
            self.close_overlay(window, cx);
        } else if self.draft().sending.is_none() {
            self.open_models(window, cx);
        }
    }

    pub(super) fn set_model(&mut self, model: ModelSelection, cx: &mut Context<Self>) {
        self.draft_mut().model = Some(model);
        cx.notify();
    }
}
