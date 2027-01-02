//! What is being written, and how it gets to the server.

use std::{path::PathBuf, rc::Rc, sync::Arc, time::Duration};

use gpui::{App, AppContext, Context, Entity, Image, PathPromptOptions, SharedString, Window};
use r3code_core::{
    add_project::Ask,
    attachment::{self, File, Kind},
    client::{Asset, Bytes, Checkout, Command},
    model::{Id, ModelSelection, Project, ThreadShell, new_id},
    prompt::{LONGEST_TEXT, Prompt, Target, Workspace, title},
    side_chat::{self, Reference},
};
use rustc_hash::FxHashMap;

use super::{Overlay, Root};
use crate::{
    assets::Icon,
    attachments::{Attached, Progress},
    composer::{Action, Press},
    editor::{Editor, Pasted},
    landing::Settings,
    ui,
    viewer::{AddToChat, Gallery, Save, Shown},
};

/// Uploads that take longer say so.
const PATIENCE: Duration = Duration::from_millis(400);

/// A prompt that is being written.
pub struct Draft {
    pub editor: Entity<Editor>,
    pub files: Vec<Attached>,
    /// Pictures of the thread that will be among the files once they are here, with their names.
    pub awaited: Vec<(Asset, SharedString)>,
    /// The side chats that the agent will get to read.
    pub references: Vec<Reference>,
    /// What the user chose. Without it, a thread keeps its model.
    pub model: Option<ModelSelection>,
    /// The prompt that is on its way to the server.
    pub sending: Option<Id>,
    /// Whether to send the prompt as soon as everything it needs is here.
    pub is_eager: bool,
    pub problem: Option<Problem>,
}

/// Something that did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub title: SharedString,
    pub reason: SharedString,
}

impl Problem {
    pub(super) fn new(title: impl Into<SharedString>, reason: impl Into<SharedString>) -> Self {
        Self { title: title.into(), reason: reason.into() }
    }
}

impl Draft {
    pub fn new(editor: Entity<Editor>) -> Self {
        Self {
            editor,
            files: Vec::new(),
            awaited: Vec::new(),
            references: Vec::new(),
            model: None,
            sending: None,
            is_eager: false,
            problem: None,
        }
    }

    /// Whether there is nothing to send.
    pub fn is_blank(&self, cx: &App) -> bool {
        self.files.is_empty() && self.references.is_empty() && self.editor.read(cx).draft().is_blank()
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

    /// A thread, if the server has listed it already.
    fn listed(&self, key: &Option<Id>) -> Option<&Arc<ThreadShell>> {
        self.shell.thread(key.as_ref()?)
    }

    /// The project of a new thread: what the user picked, or else where they wrote last.
    pub(super) fn project(&self) -> Option<&Arc<Project>> {
        match &self.new_project {
            Some(id) => self.shell.project(id),
            None => self.project_of(self.example.as_ref()?),
        }
    }

    /// The model that the next prompt goes to.
    pub(super) fn model(&self, key: &Option<Id>) -> Option<ModelSelection> {
        if let Some(chosen) = &self.drafts.get(key)?.model {
            return Some(chosen.clone());
        }
        if key.is_some() {
            return self.listed(key)?.model_selection.clone();
        }
        let example = self.example.as_ref().and_then(|thread| thread.model_selection.as_ref());
        self.models.first_choice(self.project().map(|project| &**project), self.last_model.as_ref().or(example))
    }

    /// What the agent may do without asking.
    pub(super) fn access(&self, key: &Option<Id>) -> Option<(Icon, SharedString)> {
        let mode = match key {
            Some(_) => self.listed(key)?.runtime_mode.clone(),
            None => Some(self.models.runtime_mode(self.project().filter(|_| self.models.is_known())?)),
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
        let project = self.project().filter(|_| self.models.is_known())?;
        let checkout = self.checkouts.get(&project.workspace_root)?;
        let is_worktree = checkout.is_repository
            && checkout.base.is_some()
            && !self.models.is_scratch(project)
            && self.models.prefers_worktree(project, checkout.prefers_worktree);
        Some(if is_worktree {
            let start_from_origin = checkout.has_remote && self.models.starts_from_origin();
            Workspace::Worktree { base_ref: checkout.base.clone(), start_from_origin }
        } else {
            Workspace::Folder
        })
    }

    /// Describes how a new thread starts.
    pub(super) fn settings(&self) -> Settings {
        let access = self.access(&None);
        let checkout = self.project().and_then(|project| self.checkouts.get(&project.workspace_root));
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
    pub(super) fn follow_project(&mut self) {
        if self.open.is_some() {
            self.asked_checkout = None;
            return;
        }
        let folder = self.project().map(|project| project.workspace_root.clone());
        if self.asked_checkout != folder {
            if let Some(folder) = &folder {
                self.client.send(Command::LoadCheckout(folder.clone()));
            }
            self.asked_checkout = folder;
        }
    }

    pub(super) fn set_checkout(
        &mut self,
        folder: Arc<str>,
        checkout: Checkout,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.checkouts.insert(folder, checkout);
        self.send_if_ready(window, cx);
    }

    /// Starts over with a new thread in this project, or in none. What was written stays.
    pub(super) fn start_in(&mut self, project: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        self.open(None, window, cx);
        match project {
            Some(project) => self.set_project(project, cx),
            None => {
                self.awaits_scratch = true;
                self.client.send(Command::LoadScratch);
            }
        }
    }

    pub(super) fn set_scratch(&mut self, project: Result<Id, String>, cx: &mut Context<Self>) {
        // The user may have picked a project in the meantime.
        if !std::mem::take(&mut self.awaits_scratch) {
            return;
        }
        match project {
            Ok(project) => self.set_project(project, cx),
            Err(reason) => self.complain(&None, Problem::new("Couldn't start without a project", reason), cx),
        }
    }

    fn set_project(&mut self, project: Id, cx: &mut Context<Self>) {
        self.awaits_scratch = false;
        self.new_project = Some(project);
        self.follow_project();
        self.tell_sidebar(cx);
        // It may be one that is still being cloned, which the composer says.
        self.fit_composer(cx);
        cx.notify();
    }

    pub(super) fn complain(&mut self, draft: &Option<Id>, problem: Problem, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(draft) {
            draft.problem = Some(problem);
        }
        self.fit_composer(cx);
        cx.notify();
    }

    /// What the user presses around the prompt to this thread.
    pub(super) fn press(&mut self, key: &Option<Id>, press: &Press, window: &mut Window, cx: &mut Context<Self>) {
        match press {
            Press::Attach => self.pick_files(key.clone(), window, cx),
            Press::Open(id) => self.open_file(key, id, window, cx),
            Press::Remove(id) => self.remove(key, id, cx),
            Press::RemoveReference(id) => self.remove_reference(key, id, cx),
            Press::Retry(id) => self.retry(key, id, cx),
            Press::Model => self.toggle_models(key, window, cx),
            Press::Act => self.submit(key, window, cx),
            Press::Project => self.pick_project(window, cx),
            Press::NoProject => self.start_in(None, window, cx),
            Press::AddProject => self.open_add_project(window, cx),
            Press::CancelClone => self.ask_about_clone(Ask::CancelClone),
            Press::RetryClone => self.ask_about_clone(Ask::RetryClone),
            Press::RemoveProject => self.ask_about_clone(Ask::Remove),
            Press::Dismiss => self.forget_problem(key, cx),
        }
    }

    fn forget_problem(&mut self, key: &Option<Id>, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(key) {
            draft.problem = None;
        }
        self.fit_composer(cx);
        cx.notify();
    }

    /// Lets the user choose files with the system's own dialog.
    fn pick_files(&mut self, draft: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) };
        let picked = cx.prompt_for_paths(options);
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.focus_prompt(&draft, window, cx);
                match picked {
                    Ok(Ok(Some(paths))) => this.attach_paths(draft, paths, cx),
                    Ok(Err(error)) => {
                        let reason = error.to_string().lines().next().unwrap_or_default().to_owned();
                        this.complain(&draft, Problem::new("Couldn't open the file dialog", reason), cx);
                    }
                    // Nothing was picked.
                    Ok(Ok(None)) | Err(_) => {}
                }
            });
        })
        .detach();
    }

    pub(super) fn attach_paths(&mut self, draft: Option<Id>, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let read = move || paths.iter().take(attachment::MOST + 1).map(|path| File::read(path)).collect();
        self.attach_when_read(draft, read, cx);
    }

    pub(super) fn attach_pasted(&mut self, draft: Option<Id>, pasted: Vec<Pasted>, cx: &mut Context<Self>) {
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
        self.attach_when_read(draft, read, cx);
    }

    /// Reads files in the background, because they can be large or far away.
    fn attach_when_read(
        &mut self,
        draft: Option<Id>,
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

    fn attach(&mut self, key: &Option<Id>, files: Vec<Result<File, attachment::Error>>, cx: &mut Context<Self>) {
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
                    self.client.send(Command::Upload { id: id.clone(), file: file.clone() });
                    Self::watch(id.clone(), cx);
                    draft.files.push(Attached { id, file, progress: Progress::Uploading { is_slow: false } });
                }
                Err(error) => draft.problem = Some(Problem::new("Not attached", error.to_string())),
            }
        }
        self.fit_composer(cx);
        cx.notify();
    }

    /// Attaches a picture of a thread, which the server has to hand over first.
    pub(super) fn add_picture(&mut self, key: &Option<Id>, picture: &AddToChat, cx: &mut Context<Self>) {
        let AddToChat { asset, name } = picture;
        let Some(draft) = self.drafts.get_mut(key) else { return };
        if draft.sending.is_some() || draft.awaited.iter().any(|(awaited, _)| awaited == asset) {
            return;
        }
        draft.awaited.push((asset.clone(), name.clone()));
        draft.problem = None;
        self.client.send(Command::LoadFile(asset.clone()));
        self.fit_composer(cx);
        cx.notify();
    }

    /// Attaches a picture that arrived to the prompts that wait for it.
    pub(super) fn add_loaded(
        &mut self,
        asset: &Asset,
        file: &Result<Bytes, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut waiting = Vec::new();
        for (key, draft) in &mut self.drafts {
            if let Some(index) = draft.awaited.iter().position(|(awaited, _)| awaited == asset) {
                waiting.push((key.clone(), draft.awaited.remove(index).1));
            }
        }
        for (key, name) in waiting {
            match file {
                Ok(bytes) => self.attach(&key, vec![File::new(&name, bytes.clone())], cx),
                Err(reason) => self.complain(&key, Problem::new("Couldn't add the picture", reason.clone()), cx),
            }
            let Some(draft) = self.drafts.get_mut(&key) else { continue };
            let has_failed = draft.problem.is_some();
            // A prompt should not go out without a picture that belongs to it.
            draft.is_eager &= !has_failed;
            if key != self.open && !self.is_side_chat(&key) {
                continue;
            }
            if let Some(Overlay::Viewer(viewer)) = self.overlay.clone() {
                if !has_failed {
                    viewer.update(cx, |viewer, cx| viewer.confirm(asset, cx));
                } else if !viewer.read(cx).is_drawing() {
                    // The notice could be behind the picture.
                    self.close_overlay(window, cx);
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

    fn remove(&mut self, key: &Option<Id>, id: &Id, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(key).filter(|draft| draft.sending.is_none()) {
            draft.files.retain(|attached| attached.id != *id);
            draft.problem = None;
            self.client.send(Command::Discard(id.clone()));
            self.fit_composer(cx);
            cx.notify();
        }
    }

    /// Lets the agent read a side chat along with the next prompt.
    pub(super) fn refer_to(&mut self, key: &Option<Id>, thread: &ThreadShell, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get_mut(key).filter(|draft| draft.sending.is_none()) else { return };
        if !draft.references.iter().any(|known| known.thread == thread.id) {
            draft.references.push(Reference::new(thread));
        }
        self.fit_composer(cx);
        cx.notify();
    }

    fn remove_reference(&mut self, key: &Option<Id>, thread: &Id, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(key).filter(|draft| draft.sending.is_none()) {
            draft.references.retain(|reference| reference.thread != *thread);
            self.fit_composer(cx);
            cx.notify();
        }
    }

    fn retry(&mut self, key: &Option<Id>, id: &Id, cx: &mut Context<Self>) {
        if let Some(attached) = self.attached(id) {
            attached.progress = Progress::Uploading { is_slow: false };
            let file = attached.file.clone();
            self.client.send(Command::Upload { id: id.clone(), file });
            Self::watch(id.clone(), cx);
            self.forget_problem(key, cx);
        }
    }

    /// Puts a changed file where another one was, and returns its id. `None` if it can't be there,
    /// or if the other one is gone or on its way to an agent.
    fn replace(&mut self, old: &Id, file: &Arc<File>, cx: &mut Context<Self>) -> Option<Id> {
        let has_old = |draft: &&mut Draft| draft.files.iter().any(|attached| attached.id == *old);
        let draft = self.drafts.values_mut().find(has_old).filter(|draft| draft.sending.is_none())?;
        let others = draft.files.iter().filter(|attached| attached.id != *old);
        attachment::check(others.map(|attached| &*attached.file), file).ok()?;
        let attached = draft.files.iter_mut().find(|attached| attached.id == *old)?;
        // With a new id, nothing can mistake one file for the other.
        let (id, file) = (new_id(), file.clone());
        *attached = Attached { id: id.clone(), file: file.clone(), progress: Progress::Uploading { is_slow: false } };
        draft.problem = None;
        self.client.send(Command::Discard(old.clone()));
        self.client.send(Command::Upload { id: id.clone(), file });
        Self::watch(id.clone(), cx);
        self.fit_composer(cx);
        cx.notify();
        Some(id)
    }

    /// Shows an attached image together with the others.
    fn open_file(&mut self, key: &Option<Id>, id: &Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get(key) else { return };
        let images: Vec<_> = draft.files.iter().filter(|attached| attached.file.is_image()).collect();
        let Some(index) = images.iter().position(|attached| attached.id == *id) else { return };
        let shown = images.into_iter().map(|attached| Shown {
            asset: Asset::Upload(attached.id.clone()),
            name: ui::shared(&attached.file.name),
            size: None,
            preview: None,
            file: Some(attached.file.clone()),
        });
        let root = cx.weak_entity();
        let save: Save =
            Rc::new(move |id, file, cx| root.update(cx, |root, cx| root.replace(id, file, cx)).ok().flatten());
        let gallery = Gallery { shown: shown.collect(), index, save: Some(save) };
        self.view(key.clone(), &gallery, window, cx);
    }

    /// Sends what is written, if there is anything.
    pub(super) fn submit(&mut self, key: &Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(draft) = self.drafts.get_mut(key) else { return };
        draft.is_eager = false;
        if draft.sending.is_some() || draft.awaited.is_empty() && draft.is_blank(cx) {
            return;
        }
        if self.offline.is_some() {
            // The notice says what is wrong, but may not show yet.
            self.show_notice(true, cx);
            return;
        }
        let text: Arc<str> = draft.editor.read(cx).draft().text().trim().into();
        if let Some(question) = side_chat::question(&text) {
            self.start_side_chat(key, Some(question), cx);
            return;
        }
        if self.clone_at(key).is_some() {
            // The notice says so. There is nothing yet that an agent could work on.
            return;
        }
        let draft = draft_of(&mut self.drafts, key);
        if !draft.awaited.is_empty() {
            // It goes out as soon as these pictures are here.
            draft.is_eager = true;
            return;
        }
        let has_failed = draft.files.iter().any(|attached| matches!(attached.progress, Progress::Failed(_)));
        if text.encode_utf16().count() > LONGEST_TEXT {
            self.complain(key, Problem::new("The prompt is too long", "It can have at most 120,000 characters."), cx);
            return;
        }
        if has_failed {
            let reason = "Try again with the failed ones, or remove them.";
            self.complain(key, Problem::new("Some attachments are missing", reason), cx);
            return;
        }
        let model = self.model(key);
        let (thread, target) = match key {
            Some(thread) => {
                let is_steer = self.view_of(key).read(cx).action() == Action::Stop;
                (thread.clone(), Target::Thread { is_steer })
            }
            None => {
                let Some(project) = self.project().cloned() else {
                    self.pick_project(window, cx);
                    return;
                };
                let Some(workspace) = self.workspace() else {
                    // It goes out as soon as the server has said how threads start here.
                    draft_of(&mut self.drafts, key).is_eager = true;
                    return;
                };
                let files = draft_of(&mut self.drafts, key)
                    .files
                    .iter()
                    .map(|attached| (attached.file.kind, &*attached.file.name));
                let target = Target::New {
                    project: project.id.clone(),
                    title: title(&text, files.collect::<Vec<(Kind, &str)>>()),
                    workspace,
                    runtime_mode: self.models.runtime_mode(&project),
                };
                // Terminals opened on the new-thread page belong to the thread that this makes.
                (self.new_thread.clone(), target)
            }
        };
        let Some(model) = model else {
            let reason = "T3 Code has no model that is ready.";
            self.complain(key, Problem::new("Couldn't send the prompt", reason), cx);
            return;
        };
        let draft = draft_of(&mut self.drafts, key);
        let attachments = draft.files.iter().map(|attached| attached.id.clone()).collect();
        let references = draft.references.clone();
        let prompt = Prompt { id: new_id(), thread, text, attachments, references, model, target };
        draft.sending = Some(prompt.id.clone());
        draft.problem = None;
        draft.editor.clone().update(cx, |editor, _| editor.set_locked(true));
        self.client.send(Command::Send(prompt.into()));
        self.fit_composer(cx);
        cx.notify();
    }

    /// Sends the prompts that only waited for something from the server.
    pub(super) fn send_if_ready(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let eager: Vec<_> =
            self.drafts.iter().filter(|(_, draft)| draft.is_eager).map(|(key, _)| key.clone()).collect();
        for key in eager {
            self.submit(&key, window, cx);
        }
    }

    /// The server took a prompt, or did not.
    pub(super) fn sent(
        &mut self,
        prompt: &Prompt,
        result: Result<(), String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let is_new = matches!(prompt.target, Target::New { .. });
        let key = (!is_new).then(|| prompt.thread.clone());
        let Some(draft) = self.drafts.get_mut(&key).filter(|draft| draft.sending.as_ref() == Some(&prompt.id)) else {
            return;
        };
        draft.sending = None;
        // By now, the user may be typing somewhere else.
        let has_keys = draft.editor.read(cx).is_focused(window);
        let focused = window.focused(cx).filter(|_| !has_keys);
        draft.editor.clone().update(cx, |editor, _| editor.set_locked(false));
        if let Err(reason) = result {
            self.complain(&key, Problem::new("Couldn't send the prompt", reason), cx);
            return;
        }
        self.last_model = Some(prompt.model.clone());
        self.drafts.remove(&key);
        if is_new {
            // What was the page for this thread is the thread now.
            self.history.replace(&None, &Some(prompt.thread.clone()));
            self.follow_history(cx);
            // The next new thread gets an id of its own.
            self.new_thread = new_id();
        }
        if key == self.open {
            if is_new {
                self.new_project = None;
                self.show(Some(prompt.thread.clone()), window, cx);
            } else {
                self.open_editor(window, cx);
                if let Some(focused) = focused {
                    window.focus(&focused, cx);
                }
                self.thread.update(cx, |thread, cx| thread.show_end(cx));
            }
        } else if self.is_side_chat(&key) {
            self.ensure_draft(&key, window, cx);
            self.fit_editor(window, cx);
            if has_keys {
                self.focus_prompt(&key, window, cx);
            }
            self.side_chat.thread.update(cx, |thread, cx| thread.show_end(cx));
        } else {
            // The user went on to something else.
            self.tell_sidebar(cx);
        }
        cx.notify();
    }

    fn toggle_models(&mut self, key: &Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        if matches!(self.overlay, Some(Overlay::Models(..))) {
            self.close_overlay(window, cx);
        } else if self.drafts.get(key).is_some_and(|draft| draft.sending.is_none()) {
            self.open_models(key.clone(), window, cx);
        }
    }

    pub(super) fn set_model(&mut self, key: &Option<Id>, model: ModelSelection, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(key) {
            draft.model = Some(model);
            cx.notify();
        }
    }
}

/// The draft of a prompt that is being looked at, which nothing else can take away meanwhile.
fn draft_of<'a>(drafts: &'a mut FxHashMap<Option<Id>, Draft>, key: &Option<Id>) -> &'a mut Draft {
    drafts.get_mut(key).expect("only a prompt with a draft is sent")
}
