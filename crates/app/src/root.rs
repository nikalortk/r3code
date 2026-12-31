//! The window: the sidebar and either a thread or the page that starts one.

use std::{sync::Arc, time::Duration};

use gpui::{
    AnyView, App, AppContext, Context, DismissEvent, Div, Entity, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, StyleRefinement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::{
    client::{Changes, Client, Command, Connection, Update, Updates},
    model::{Environment, Id, Project, ThreadShell},
    models::Models,
    raster,
    shell::Shell,
    sidebar::{Rest, written_last},
    time::Ts,
};
use rustc_hash::FxHashMap;

use crate::{
    art::Artwork,
    composer::{self, Action, Model, composer},
    details,
    editor::Editor,
    header::{self, header},
    images::{Images, Picture},
    landing::landing,
    look::Look,
    sidebar::{self, DraftCard, SidebarEvent, SidebarView},
    theme::{Fonts, theme},
    thread::{COMPOSER_MARGIN, ThreadView},
    ui,
    viewer::{Gallery, Viewer},
};

/// Most connections are back before anyone needs to know that they were gone.
const PATIENCE: Duration = Duration::from_secs(2);

/// A connection that is gone.
struct Offline {
    reason: SharedString,
    is_shown: bool,
    _wait: Task<()>,
}

pub struct Root {
    client: Client,
    images: Entity<Images>,
    sidebar: Entity<SidebarView>,
    thread: Entity<ThreadView>,
    /// A picture of the thread that was opened.
    viewer: Option<Entity<Viewer>>,
    shell: Arc<Shell>,
    environment: Option<Arc<Environment>>,
    models: Arc<Models>,
    offline: Option<Offline>,
    /// The open thread. Without one, there is the page for a new thread.
    open: Option<Id>,
    /// What is being written to each thread, and to the new one.
    editors: FxHashMap<Option<Id>, Entity<Editor>>,
    /// The new thread gets the project and model of this one.
    example: Option<Arc<ThreadShell>>,
    /// What changed in the folders of the threads that were open so far.
    changes: FxHashMap<Arc<str>, Changes>,
    /// The folder whose changes were asked for last, and when the latest run in it had ended.
    asked: Option<(Arc<str>, Option<Ts>)>,
    column: Column,
    look: Look,
    /// The sky on the send button.
    sky: Option<Picture>,
    /// The scale that the artwork is drawn for, unless it has to be drawn again.
    art_scale: Option<f32>,
    _drawing: Task<()>,
}

impl Root {
    pub fn new(
        client: Client,
        mut updates: Updates,
        open: Option<Id>,
        mut look: Look,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let images = cx.new(|_| Images::new(client.clone()));
        let sidebar = cx.new(|cx| SidebarView::new(images.clone(), cx));
        let thread = cx.new(|cx| ThreadView::new(client.clone(), images.clone(), cx));
        cx.subscribe_in(&sidebar, window, |this, _, event, window, cx| match event {
            SidebarEvent::Open(id) => this.open(Some(id.clone()), window, cx),
            SidebarEvent::OpenDraft => this.open(None, window, cx),
        })
        .detach();
        cx.subscribe_in(&thread, window, |this, _, gallery: &Gallery, window, cx| this.view(gallery, window, cx))
            .detach();
        cx.observe_window_activation(window, |this, window, cx| {
            this.sidebar.update(cx, |sidebar, cx| sidebar.visit(window, cx));
            this.follow_shell(cx);
        })
        .detach();
        cx.observe_window_bounds(window, |this, window, cx| this.fit_column(window, cx)).detach();
        cx.observe_window_appearance(window, |this, window, cx| {
            if this.look.set_system(window.appearance()) {
                this.change_look(window, cx);
            }
        })
        .detach();
        if let Some(mut choices) = look.later() {
            cx.spawn_in(window, async move |this, cx| {
                while let Some(choice) = choices.recv().await {
                    let change = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                        this.look.choose(choice);
                        this.change_look(window, cx);
                    };
                    if this.update_in(cx, change).is_err() {
                        return;
                    }
                }
            })
            .detach();
        }
        let mut root = Self {
            client,
            images,
            sidebar,
            thread,
            viewer: None,
            shell: Arc::default(),
            environment: None,
            models: Arc::default(),
            offline: None,
            open: None,
            editors: FxHashMap::default(),
            example: None,
            changes: FxHashMap::default(),
            asked: None,
            column: Column::default(),
            sky: None,
            art_scale: None,
            _drawing: Task::ready(()),
            look,
        };
        root.open(open, window, cx);
        root.fit_column(window, cx);
        // The server is often faster than the window. Its answers show in the first frame then.
        root.handle_ready(&mut updates, window, cx);
        cx.spawn_in(window, async move |this, cx| {
            while let Some(first) = updates.next().await {
                let handled = this.update_in(cx, |this, window, cx| {
                    this.handle(first, window, cx);
                    this.handle_ready(&mut updates, window, cx);
                });
                if handled.is_err() {
                    return;
                }
            }
        })
        .detach();
        root
    }

    /// Everything that is ready shows in the same frame.
    fn handle_ready(&mut self, updates: &mut Updates, window: &mut Window, cx: &mut Context<Self>) {
        while let Some(update) = updates.ready() {
            self.handle(update, window, cx);
        }
    }

    fn handle(&mut self, update: Update, window: &mut Window, cx: &mut Context<Self>) {
        match update {
            Update::Connection(Connection::Online(environment)) => {
                self.set_offline(None, cx);
                self.sidebar.update(cx, |sidebar, cx| sidebar.set_environment(environment.clone(), cx));
                self.environment = Some(environment);
            }
            Update::Connection(Connection::Offline(reason)) => self.set_offline(Some(reason.into()), cx),
            Update::Shell(shell) => {
                self.sidebar.update(cx, |sidebar, cx| sidebar.set_shell(shell.clone(), window, cx));
                self.shell = shell;
                if self.example.is_none() {
                    self.example = written_last(&self.shell).cloned();
                }
                self.follow_shell(cx);
            }
            Update::Thread(update) => self.thread.update(cx, |thread, cx| thread.update(update, cx)),
            Update::Image(request, pixels) => {
                self.images.update(cx, |images, cx| images.insert(request, pixels, window, cx));
            }
            Update::Changes { folder, changes } => {
                match changes {
                    Some(changes) => self.changes.insert(folder, changes),
                    None => self.changes.remove(&folder),
                };
            }
            Update::Models(models) => self.models = models,
            Update::Item { item, content, .. } => {
                self.thread.update(cx, |thread, cx| thread.set_content(&item, content, cx))
            }
        }
        cx.notify();
    }

    fn set_offline(&mut self, reason: Option<SharedString>, cx: &mut Context<Self>) {
        match (reason, &mut self.offline) {
            (Some(reason), Some(offline)) => offline.reason = reason,
            (Some(reason), offline) => {
                let wait = cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(PATIENCE).await;
                    _ = this.update(cx, |this, cx| this.show_notice(true, cx));
                });
                *offline = Some(Offline { reason, is_shown: false, _wait: wait });
            }
            (None, offline) => {
                *offline = None;
                self.show_notice(false, cx);
            }
        }
    }

    fn show_notice(&mut self, is_shown: bool, cx: &mut Context<Self>) {
        if let Some(offline) = &mut self.offline {
            offline.is_shown = is_shown;
        }
        self.fit_composer(cx);
        cx.notify();
    }

    /// Finds the place for the thread's column in the window.
    fn fit_column(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let viewport = window.viewport_size();
        let column = Column::new((viewport.width - sidebar::width(window)).into(), viewport.height.into());
        if self.column != column {
            self.column = column;
            self.thread.update(cx, |thread, cx| thread.set_column(column.left, column.width, cx));
            self.fit_editor(window, cx);
            cx.notify();
        }
    }

    fn fit_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let width = composer::text_width(self.column.width);
        self.editor().clone().update(cx, |editor, cx| editor.set_width(width, window, cx));
        self.fit_composer(cx);
    }

    /// Tells the open thread how much room the composer needs.
    fn fit_composer(&mut self, cx: &mut Context<Self>) {
        let notice = if self.offline.as_ref().is_some_and(|offline| offline.is_shown) { composer::NOTICE } else { 0. };
        let height = composer::height(self.editor().read(cx)) + notice;
        self.thread.update(cx, |thread, cx| thread.set_composer(height, cx));
    }

    fn editor(&self) -> &Entity<Editor> {
        &self.editors[&self.open]
    }

    /// Says that the connection is gone.
    fn notice(&self) -> Option<Div> {
        let offline = self.offline.as_ref().filter(|offline| offline.is_shown)?;
        let title = match &self.environment {
            Some(environment) => format!("{} is reconnecting", environment.label).into(),
            None => "Connecting to T3 Code".into(),
        };
        let client = self.client.clone();
        let retry =
            composer::notice_button("reconnect", "Retry now").on_click(move |_, _, _| client.send(Command::Reconnect));
        Some(composer::notice(self.column.width, title, offline.reason.clone(), retry))
    }

    fn open(&mut self, id: Option<Id>, window: &mut Window, cx: &mut Context<Self>) {
        // What is already open stays as it is. The client would not send it again.
        if self.open == id
            && let Some(editor) = self.editors.get(&id)
        {
            editor.clone().update(cx, |editor, cx| editor.focus(window, cx));
            return;
        }
        self.client.send(Command::Open(id.clone()));
        self.thread.update(cx, |thread, cx| thread.show(id.clone(), cx));
        self.open = id;
        self.asked = None;
        self.open_editor(window, cx);
        self.sidebar.update(cx, |sidebar, cx| sidebar.set_open(self.open.clone(), window, cx));
        self.follow_shell(cx);
        cx.notify();
    }

    fn view(&mut self, gallery: &Gallery, window: &mut Window, cx: &mut Context<Self>) {
        let viewer = cx.new(|cx| Viewer::new(self.images.clone(), gallery.clone(), window, cx));
        cx.subscribe_in(&viewer, window, |this, _, _: &DismissEvent, window, cx| {
            this.viewer = None;
            this.editor().clone().update(cx, |editor, cx| editor.focus(window, cx));
            cx.notify();
        })
        .detach();
        self.viewer = Some(viewer);
        cx.notify();
    }

    /// Goes on with what was already written to the open thread.
    fn open_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.editors.retain(|_, editor| !editor.read(cx).draft().is_blank());
        let draft = self.editors.get(&None).map(|editor| {
            let project = self.example.as_ref().and_then(|thread| self.project_of(thread)).cloned();
            let text = editor.read(cx).draft().text().trim().lines().next().unwrap_or_default();
            DraftCard { project, text: SharedString::new(text) }
        });
        if draft.is_none() {
            self.example = written_last(&self.shell).cloned();
        }
        let unsent = self.editors.keys().flatten().cloned().collect();
        self.sidebar.update(cx, |sidebar, _| sidebar.set_drafts(draft, unsent));
        if !self.editors.contains_key(&self.open) {
            let editor = cx.new(|cx| Editor::new(window, cx));
            cx.observe(&editor, |this, _, cx| this.fit_composer(cx)).detach();
            self.editors.insert(self.open.clone(), editor);
        }
        self.editor().clone().update(cx, |editor, cx| editor.focus(window, cx));
        self.fit_editor(window, cx);
    }

    /// Tells the open thread what the list of threads knows about it.
    fn follow_shell(&mut self, cx: &mut Context<Self>) {
        let shell = self.open.as_ref().and_then(|id| self.shell.thread(id));
        let folder = self.open.as_ref().and_then(|id| self.shell.folder(id)).cloned();
        let rest = shell.and_then(|thread| Rest::of(thread, self.sidebar.read(cx).visits(), Ts::now()));
        let changed = folder.clone().map(|folder| (folder, shell.and_then(|thread| thread.latest_run_completed_at)));
        self.thread.update(cx, |thread, cx| {
            thread.set_folder(folder, cx);
            thread.set_rest(rest, cx);
        });
        if self.asked != changed {
            if let Some((folder, _)) = &changed {
                self.client.send(Command::LoadChanges(folder.clone()));
            }
            self.asked = changed;
        }
    }

    /// Draws everything again, because T3 Code or the system has another look now.
    fn change_look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.look.apply(cx);
        // Pictures and laid out text have their colors in them.
        self.art_scale = None;
        self.images.update(cx, |images, _| images.forget_monograms(window));
        self.thread.update(cx, |thread, cx| thread.lay_out_again(cx));
        for editor in self.editors.values() {
            editor.update(cx, |editor, cx| editor.lay_out_again(window, cx));
        }
        self.fit_composer(cx);
        cx.refresh_windows();
    }

    /// Draws the artwork for the screen's exact pixels.
    fn draw_art(&mut self, scale: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.art_scale = Some(scale);
        let artwork = Artwork::new(theme());
        let art = cx.background_spawn(async move {
            let draw = |svg: &str, width: f32| {
                let pixels = raster::draw(svg.as_bytes(), |size| (width * scale).round() / size.0).ok()?;
                Picture::new(pixels)
            };
            let sidebar = sidebar::Art {
                forge: artwork.forge.and_then(|svg| draw(&svg, sidebar::FORGE.0)),
                logo: draw(&artwork.logo, sidebar::LOGO.0),
                grain: draw(&artwork.grain, sidebar::GRAIN),
            };
            (sidebar, artwork.button.and_then(|svg| draw(&svg, composer::SEND)))
        });
        // Only the last drawings count.
        self._drawing = cx.spawn_in(window, async move |this, cx| {
            let (sidebar_art, sky) = art.await;
            _ = this.update_in(cx, |this, window, cx| {
                let old = this.sidebar.update(cx, |sidebar, cx| sidebar.set_art(sidebar_art, cx));
                let old_sky = std::mem::replace(&mut this.sky, sky);
                for picture in [old.forge, old.logo, old.grain, old_sky].into_iter().flatten() {
                    _ = window.drop_image(picture.image);
                }
                cx.notify();
            });
        });
    }

    fn project_of(&self, thread: &ThreadShell) -> Option<&Arc<Project>> {
        self.shell.project(thread.project_id.as_deref()?)
    }

    fn composer(&self, model: &Model, action: Action, window: &Window, cx: &App) -> Div {
        let editor = self.editor();
        let action = if editor.read(cx).draft().is_blank() { action } else { action.with_text() };
        composer(self.column.width, editor, model, action, self.sky.as_ref(), self.notice(), window, cx)
    }

    fn thread_page(&self, page: Div, id: &Id, window: &Window, cx: &mut Context<Self>) -> Div {
        let shell = self.shell.thread(id);
        let project = shell.and_then(|thread| self.project_of(thread));
        let title = shell.map(|thread| ui::shared(&thread.title)).unwrap_or_default();
        let model = shell.map(|thread| Model::of(thread, &self.models)).unwrap_or_default();
        let composer = self.composer(&model, self.thread.read(cx).action(), window, cx);
        page.child(header(project, title, self.column.has_card, &self.images, window, cx))
            .child(div().absolute().top(px(header::HEIGHT)).bottom_0().left_0().right_0().child(kept(&self.thread)))
            .child(composer.absolute().left(px(self.column.left)).bottom(px(COMPOSER_MARGIN)))
            .when_some(shell.filter(|_| self.column.has_card), |page, thread| {
                let changes = self.shell.folder(id).and_then(|folder| self.changes.get(folder));
                page.child(details::thread_card(
                    thread,
                    project,
                    &self.shell,
                    self.environment.as_ref(),
                    changes,
                    Fonts::get(cx),
                ))
            })
    }

    fn landing_page(&self, page: Div, window: &Window, cx: &mut Context<Self>) -> Div {
        let Column { left, width, has_card } = self.column;
        let project = self.example.as_ref().and_then(|thread| self.project_of(thread));
        let model = self.example.as_ref().map(|thread| Model::of(thread, &self.models)).unwrap_or_default();
        let landing = landing(width, project, self.composer(&model, Action::Idle, window, cx), window, Fonts::get(cx));
        page.child(landing.left(px(left)))
            .child(header(project, "New thread".into(), has_card, &self.images, window, cx))
            .when(has_card, |page| page.child(details::new_thread_card(self.environment.as_ref())))
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let scale = window.scale_factor();
        if self.art_scale != Some(scale) {
            self.draw_art(scale, window, cx);
        }
        let page = div().relative().flex_1().h_full().min_w_0().overflow_hidden();
        let page = match &self.open {
            Some(id) => self.thread_page(page, &id.clone(), window, cx),
            None => self.landing_page(page, window, cx),
        };
        div()
            .relative()
            .flex()
            .size_full()
            .bg(theme().background)
            .text_color(theme().foreground)
            .font_family(Fonts::get(cx).text.clone())
            .child(div().flex_none().w(sidebar::width(window)).h_full().child(kept(&self.sidebar)))
            .child(page)
            .children(self.viewer.clone())
    }
}

/// Shows a view, and leaves it as it is for as long as nothing in it changes.
fn kept<V: Render>(view: &Entity<V>) -> impl IntoElement + use<V> {
    AnyView::from(view.clone()).cached(StyleRefinement::default().size_full())
}

/// Where a thread's column lies in the space next to the sidebar.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Column {
    pub left: f32,
    pub width: f32,
    /// Whether there is room for the details card.
    pub has_card: bool,
}

impl Column {
    /// The column is in the middle, but moves aside for the card. Without enough room for both,
    /// the column gets a little narrower at first, and then the card goes.
    fn new(available: f32, window_height: f32) -> Self {
        const CARD: f32 = details::WIDTH + details::GAP + 32.;
        const WIDE_ENOUGH: f32 = 640.;
        const NARROWEST: f32 = 240.;
        let edge = if available < 512. { 12. } else { 48. };
        let has_card = available - CARD - edge >= WIDE_ENOUGH && window_height >= details::LOWEST_WINDOW;
        let right = available - if has_card { CARD } else { edge };
        let width = (right - edge).floor().clamp(NARROWEST, composer::WIDTH);
        let left = ((available - width) / 2.).min(right - width).max(edge);
        Self { left, width, has_card }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_column_makes_room_for_the_card() {
        let column = |available, left, width, has_card| {
            assert_eq!(Column::new(available, 900.), Column { left, width, has_card }, "in {available}");
        };
        column(2000., 632., 736., true);
        column(1256., 196., 736., true);
        // Next to the card, the column first gets narrower.
        column(1100., 48., 728., true);
        column(1012., 48., 640., true);
        column(1011., 137.5, 736., false);
        column(600., 48., 504., false);
        column(464., 12., 440., false);
        column(100., 12., 240., false);
        assert!(!Column::new(1256., 200.).has_card);
    }
}
