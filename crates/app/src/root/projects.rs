//! Adds projects, and follows the repositories that are being cloned for them.

use std::sync::Arc;

use gpui::{AppContext, Context, Div, EntityId, SharedString, StatefulInteractiveElement, Window};
use r3code_core::{
    add_project::{Answer, Ask, Cloning, Created, Phase, path},
    client::Command,
    model::{Id, new_id},
    sidebar::last_open_in,
};

use super::{Overlay, Root, drafts::Problem};
use crate::{
    add_project::{AddProject, Addition, Publisher},
    assets::Icon,
    composer::{self, OnPress, Press, Tone},
};

/// A project that the server is adding.
pub struct Adding {
    /// The dialog that it comes from. If it is still there at the end, the project opens.
    dialog: EntityId,
    ask: Ask,
    publisher: Option<Publisher>,
    /// Set once the server has added it. Then it only has to show up in the list.
    done: Option<Id>,
    /// Why it has no first commit.
    commit_error: Option<Arc<str>>,
}

impl Root {
    pub(super) fn open_add_project(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let here = self.current_project().filter(|project| !self.models.is_scratch(project));
        let here = here.map(|project| project.workspace_root.clone());
        let (client, setup, sites) = (self.client.clone(), self.setup.clone(), self.sites.clone());
        let dialog = cx.new(|cx| AddProject::new(client, setup, sites, here, window, cx));
        cx.subscribe_in(&dialog, window, Self::dismiss).detach();
        cx.subscribe_in(&dialog, window, |this, dialog, addition: &Addition, window, cx| {
            this.add_project(dialog.entity_id(), addition, window, cx);
        })
        .detach();
        self.show_overlay(Overlay::AddProject(dialog), cx);
    }

    fn add_project(&mut self, dialog: EntityId, addition: &Addition, window: &mut Window, cx: &mut Context<Self>) {
        let mut adding = Adding { dialog, ask: Ask::Sites, publisher: None, done: None, commit_error: None };
        adding.ask = match addition {
            Addition::New { name, publisher } => {
                adding.publisher = publisher.clone();
                Ask::Create(name.clone())
            }
            Addition::Clone { url, folder } => {
                Ask::Clone { project: new_id(), url: url.clone(), folder: folder.clone() }
            }
            Addition::Folder(folder) => {
                let mut projects = self.shell.projects.iter();
                match projects.find(|project| path::is_same(&project.workspace_root, folder)) {
                    Some(known) if known.archived_at.is_some() => Ask::Unarchive(known.id.clone()),
                    Some(known) => {
                        adding.done = Some(known.id.clone());
                        self.adding.push(adding);
                        return self.open_added(window, cx);
                    }
                    None => Ask::Add { project: new_id(), folder: folder.clone() },
                }
            }
        };
        self.client.send(Command::Ask(adding.ask.clone()));
        self.adding.push(adding);
    }

    /// The server has answered something about projects.
    pub(super) fn answered(
        &mut self,
        ask: &Ask,
        answer: Result<Answer, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let dialog = if let Some(Overlay::AddProject(dialog)) = &self.overlay { Some(dialog.clone()) } else { None };
        let title = match ask {
            Ask::Sites => {
                if let Ok(Answer::Sites(sites)) = answer {
                    self.sites = sites.clone();
                    if let Some(dialog) = dialog {
                        dialog.update(cx, |dialog, cx| dialog.set_sites(sites, cx));
                    }
                }
                return;
            }
            Ask::Folders { .. } | Ask::Repository { .. } => {
                if let Some(dialog) = dialog {
                    dialog.update(cx, |dialog, cx| dialog.answer(ask, &answer, window, cx));
                }
                return;
            }
            Ask::Create(_) | Ask::Add { .. } | Ask::Unarchive(_) | Ask::Clone { .. } => {
                return self.added(ask, answer, window, cx);
            }
            Ask::Remove(project) => {
                if answer.is_ok() && self.new_project.as_ref() == Some(project) {
                    self.new_project = None;
                    self.follow_project();
                }
                "Failed to remove project".into()
            }
            Ask::CancelClone(_) => "Couldn't cancel the clone".into(),
            Ask::RetryClone(_) => "Couldn't clone again".into(),
            Ask::Publish { provider, .. } => {
                let provider = r3code_core::add_project::Provider::find(provider);
                let label = provider.map_or("new", |provider| provider.label);
                SharedString::from(format!("Could not create the {label} repository"))
            }
        };
        if let Err(reason) = answer {
            self.complain(&self.open.clone(), Problem::new(title, reason), cx);
        }
        self.fit_composer(cx);
    }

    fn added(&mut self, ask: &Ask, answer: Result<Answer, String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(index) = self.adding.iter().position(|adding| adding.ask == *ask) else { return };
        let reason = match (ask, answer) {
            (_, Ok(Answer::Created(Created { project, folder, commit_error }))) => {
                let adding = &mut self.adding[index];
                adding.done = Some(project);
                adding.commit_error = commit_error;
                if let Some(publisher) = adding.publisher.take() {
                    let repository = publisher.repository(&folder).into();
                    let provider = publisher.provider.kind;
                    self.client.send(Command::Ask(Ask::Publish { folder, provider, repository }));
                }
                return self.open_added(window, cx);
            }
            (Ask::Add { project, .. } | Ask::Clone { project, .. } | Ask::Unarchive(project), Ok(_)) => {
                self.adding[index].done = Some(project.clone());
                return self.open_added(window, cx);
            }
            (_, Ok(_)) => "The answer was not understood".to_owned(),
            (_, Err(reason)) => reason,
        };
        let title = match ask {
            Ask::Create(_) => "Could not create the project",
            Ask::Clone { .. } => "Clone failed",
            _ => "Failed to add project",
        };
        let adding = self.adding.remove(index);
        match &self.overlay {
            Some(Overlay::AddProject(dialog)) if dialog.entity_id() == adding.dialog => {
                dialog.update(cx, |dialog, cx| dialog.fail(title, reason, cx));
            }
            _ => self.complain(&self.open.clone(), Problem::new(title, reason), cx),
        }
    }

    /// Opens the projects that were added, as soon as the server lists them.
    pub(super) fn open_added(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_listed = |adding: &Adding| {
            let project = adding.done.as_ref().and_then(|id| self.shell.project(id));
            project.is_some_and(|project| project.archived_at.is_none())
        };
        let Some(index) = self.adding.iter().position(is_listed) else { return };
        let Adding { dialog, done, commit_error, .. } = self.adding.remove(index);
        let Some(project) = done else { return };
        // Someone who has closed the dialog is doing something else by now.
        if matches!(&self.overlay, Some(Overlay::AddProject(open)) if open.entity_id() == dialog) {
            self.close_overlay(window, cx);
            match last_open_in(&self.shell, &project).map(|thread| thread.id.clone()) {
                Some(thread) => self.open(Some(thread), window, cx),
                None => self.start_in(Some(project), window, cx),
            }
        }
        if let Some(reason) = commit_error {
            let problem = Problem::new("Created without a first commit", SharedString::new(reason));
            self.complain(&self.open.clone(), problem, cx);
        }
    }

    pub(super) fn set_clones(&mut self, clones: Arc<[Cloning]>, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.clones, clones);
        for clone in before.iter().filter(|clone| clone.phase != Phase::Done) {
            if self.unfinished_clone(&clone.project).is_some() {
                continue;
            }
            // What was known about the folder was true while it was empty.
            if let Some(folder) = self.shell.project(&clone.project).map(|project| project.workspace_root.clone()) {
                self.checkouts.remove(&folder);
                self.asked_checkout.take_if(|asked| *asked == folder);
                self.images.update(cx, |images, _| images.look_for_favicon(&folder));
            }
        }
        self.follow_project();
        self.fit_composer(cx);
    }

    fn unfinished_clone(&self, project: &Id) -> Option<&Cloning> {
        self.clones.iter().find(|clone| clone.project == *project && clone.phase != Phase::Done)
    }

    /// The clone that has to be done before an agent can work here.
    pub(super) fn clone_here(&self) -> Option<&Cloning> {
        if self.clones.is_empty() {
            return None;
        }
        self.unfinished_clone(&self.current_project()?.id)
    }

    /// The one that keeps this prompt from being sent. Side chats have nothing to do with it.
    pub(super) fn clone_at(&self, key: &Option<Id>) -> Option<&Cloning> {
        self.clone_here().filter(|_| *key == self.open)
    }

    pub(super) fn clone_notice(&self, clone: &Cloning, on_press: &OnPress) -> Div {
        let button = |id, label, press: Press| {
            let on_press = on_press.clone();
            composer::notice_button(id, label).on_click(move |_, window, cx| on_press(&press, window, cx))
        };
        let name = clone.name();
        let retry = || button("retry-clone", "Retry", Press::RetryClone);
        let remove = || button("remove-project", "Remove project", Press::RemoveProject);
        let (tone, title, actions) = match clone.phase {
            Phase::Failed => (Tone::Problem, format!("Failed to clone {name}"), vec![remove(), retry()]),
            Phase::Cancelled => (Tone::Warning, format!("Cancelled cloning {name}"), vec![remove(), retry()]),
            Phase::Running | Phase::Done => {
                let cancel = button("cancel-clone", "Cancel", Press::CancelClone);
                (Tone::Busy, format!("Cloning {name}"), vec![cancel])
            }
        };
        composer::notice(self.column.width, (tone, Icon::Download), title.into(), clone.about().into(), actions)
    }

    pub(super) fn ask_about_clone(&self, ask: impl Fn(Id) -> Ask) {
        if let Some(clone) = self.clone_here() {
            self.client.send(Command::Ask(ask(clone.project.clone())));
        }
    }
}
