//! The pull requests in the panel: which of them shows, and what their pages can't do by themselves.

use std::sync::Arc;

use gpui::{AppContext, Context, Entity, Hsla, Window};
use r3code_core::{
    model::Id,
    pull_request::{Reference, Target},
    sidebar::shown_pull_request,
    terminal::panels::{Page, Side},
};

use super::{Overlay, Root, panels::PanelPlace};
use crate::{
    assets::Icon,
    confirm::{Confirm, Confirmed},
    menu::Choice,
    panes::Act,
    pull_request::{PullRequestView, Wish},
    right_panel::Surface,
    theme::theme,
    ui,
};

impl Root {
    /// The pull request that the panel offers for the open thread.
    pub(super) fn pull_request(&self) -> Option<Target> {
        Target::of(self.shell.thread(self.open.as_ref()?)?)
    }

    pub(super) fn open_pull_request(&mut self, target: Target, window: &mut Window, cx: &mut Context<Self>) {
        self.around.chosen = None;
        let panels = self.panels_mut();
        panels.is_panel_open = true;
        panels.layout_mut(Side::Panel).open_pull_request(target);
        self.arrange(window, cx);
        self.focus_panel(window, cx);
    }

    /// Opens the pull request that a row in the sidebar names, next to its thread.
    pub(super) fn open_pull_request_of(&mut self, thread: &Id, window: &mut Window, cx: &mut Context<Self>) {
        self.open(Some(thread.clone()), window, cx);
        self.act(&Act::Open(Surface::PullRequest), window, cx);
    }

    /// Takes the tabs of pull requests away. What was written for them is gone then.
    pub(super) fn close_pull_requests(&mut self, pages: &[Page], window: &mut Window, cx: &mut Context<Self>) {
        let layout = self.panels_mut().layout_mut(Side::Panel);
        let had_shown = layout.active().is_some_and(|active| pages.contains(active));
        for page in pages {
            layout.close(page);
        }
        self.arrange(window, cx);
        if had_shown {
            self.focus_panel(window, cx);
        }
    }

    /// The page that the user can see.
    pub(super) fn shown_pull_request(&self) -> Option<&Entity<PullRequestView>> {
        let Some(Page::PullRequest(reference)) = self.panel_page() else { return None };
        self.around.pull_requests.get(reference)
    }

    pub(super) fn pull_request_view(&self, reference: &Arc<Reference>) -> Option<Entity<PullRequestView>> {
        self.around.pull_requests.get(reference).cloned()
    }

    pub(super) fn pull_request_views(&self) -> Vec<Entity<PullRequestView>> {
        self.around.pull_requests.values().cloned().collect()
    }

    /// Makes sure that the pull request that shows has a page that stays current, and that the
    /// others don't ask the server for anything.
    pub(super) fn arrange_pull_requests(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_known = |reference: &Arc<Reference>| {
            let mut tabs = self.around.panels.values().flat_map(|panels| panels.layout(Side::Panel).pull_requests());
            tabs.any(|target| target.reference == *reference)
        };
        let gone: Vec<_> = self.around.pull_requests.keys().filter(|known| !is_known(known)).cloned().collect();
        for reference in &gone {
            self.around.pull_requests.remove(reference);
        }
        let panels = self.panels().filter(|panels| panels.is_panel_open);
        let shown = panels.and_then(|panels| panels.layout(Side::Panel).active_pull_request()).cloned();
        if let Some(target) = &shown
            && !self.around.pull_requests.contains_key(&target.reference)
        {
            let folder = self.shell.project(&target.reference.project_id).map(|project| project.workspace_root.clone());
            let (client, images, preferences) =
                (self.client.clone(), self.images.clone(), self.preferences.pull_requests);
            let view = cx.new(|cx| PullRequestView::new(client, images, target.clone(), folder, preferences, cx));
            cx.subscribe_in(&view, window, Self::grant).detach();
            self.around.pull_requests.insert(target.reference.clone(), view);
        }
        for (reference, view) in &self.around.pull_requests {
            let is_shown = shown.as_ref().is_some_and(|target| target.reference == *reference);
            view.update(cx, |view, cx| view.set_shown(is_shown, cx));
        }
    }

    /// Tells the page how much room it has.
    pub(super) fn fit_pull_request(&self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(view) = self.shown_pull_request() else { return };
        /// The line between the panel and the thread.
        const EDGE: f32 = 1.;
        let width = match self.panel_place(window) {
            Some(PanelPlace::Beside(width) | PanelPlace::Sheet(width)) => width - EDGE,
            Some(PanelPlace::Maximized) => f32::from(window.viewport_size().width) - self.docked_width(),
            None => return,
        };
        view.update(cx, |view, cx| view.set_width(width, window, cx));
    }

    /// Does what a pull request's page can't do by itself.
    fn grant(&mut self, view: &Entity<PullRequestView>, wish: &Wish, window: &mut Window, cx: &mut Context<Self>) {
        match wish {
            Wish::Menu { at, groups } => {
                let view = view.clone();
                let choose = move |_: &mut Self, choice: &Choice, window: &mut Window, cx: &mut Context<Self>| {
                    if let Choice::PullRequest(pick) = choice {
                        view.update(cx, |view, cx| view.pick(*pick, window, cx));
                    }
                };
                self.open_menu(*at, groups.clone(), choose, window, cx);
            }
            Wish::Gallery(gallery) => self.view(self.open.clone(), gallery, window, cx),
            Wish::Prompt(prompt) => self.add_to_prompt(prompt, window, cx),
            Wish::Prefer(preferences) => {
                self.preferences.pull_requests = *preferences;
                // If that fails, only the next start has those from before.
                _ = self.preferences.store();
                for other in self.pull_request_views() {
                    other.update(cx, |other, cx| other.set_preferences(*preferences, cx));
                }
            }
            Wish::Confirm { question, note, then } => {
                let confirm = cx.new(|cx| Confirm::new(question.clone(), note.clone(), window, cx));
                cx.subscribe_in(&confirm, window, Self::dismiss).detach();
                let (view, then) = (view.clone(), then.clone());
                cx.subscribe_in(&confirm, window, move |this, _, _: &Confirmed, window, cx| {
                    this.close_overlay(window, cx);
                    view.update(cx, |view, cx| view.change(then.clone(), cx));
                })
                .detach();
                self.show_overlay(Overlay::Confirm(confirm), cx);
            }
        }
    }

    /// Hands something over to the thread's agent, below what is written already.
    fn add_to_prompt(&mut self, prompt: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.covers_prompt(window) {
            // The user has to see what they are about to send.
            let panels = self.panels_mut();
            if panels.is_maximized {
                panels.is_maximized = false
            } else {
                panels.is_panel_open = false
            }
            self.arrange(window, cx);
        }
        self.draft().editor.clone().update(cx, |editor, cx| {
            let text = r3code_core::pull_request::handoff::appended(editor.draft().text(), prompt);
            editor.set_text(&text, window, cx);
            editor.focus(window, cx);
        });
    }

    /// The icon and the colour of a pull request. Its page knows its state better than the list of
    /// threads does.
    pub(super) fn pull_request_look(&self, reference: &Reference, cx: &gpui::App) -> (Icon, Hsla) {
        let view = self.around.pull_requests.get(reference);
        let known = view.and_then(|view| view.read(cx).look());
        known.unwrap_or_else(|| {
            let link = |thread: &Arc<r3code_core::model::ThreadShell>| {
                let target = Target::of(thread).filter(|target| *target.reference == *reference);
                target.and_then(|_| shown_pull_request(thread)).map(ui::pull_request_look)
            };
            let open = self.open.as_ref().and_then(|id| self.shell.thread(id));
            open.and_then(link).unwrap_or((Icon::PullRequest, theme().muted))
        })
    }
}
