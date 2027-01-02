//! The dialog that adds a project. It asks where the project comes from first: a new folder, one
//! that is there, or a repository to clone.

use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, AppContext, Context, DismissEvent, Div, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, ParentElement, PathPromptOptions, Render, ScrollStrategy, SharedString,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, prelude::FluentBuilder, px, uniform_list,
};
use r3code_core::{
    add_project::{
        Answer, Ask, Folder, Listing, Provider, Setup, Sites, is_name,
        path::{self, Completion},
        remote,
    },
    client::{Client, Command},
};

use crate::{
    assets::{Icon, Mark, Symbol, icon, symbol},
    dialog::{self, CONTROL},
    editor::Editor,
    theme::{fade, theme},
    ui,
};

const FILES: &str = if cfg!(target_os = "macos") { "Open in Finder" } else { "Open in Files" };
/// Between the list and the edge of the dialog.
const PADDING: f32 = 8.;

/// What the user wants to add. Whoever gets this calls [`AddProject::fail`] if it didn't work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Addition {
    New { name: Arc<str>, publisher: Option<Publisher> },
    Folder(Arc<str>),
    Clone { url: Arc<str>, folder: Arc<str> },
}

/// A site that a new project also gets a repository on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Publisher {
    pub provider: &'static Provider,
    pub owner: Option<String>,
}

impl Publisher {
    /// The repository of a project in this folder.
    pub fn repository(&self, folder: &str) -> String {
        let name = path::last_name(folder);
        self.owner.as_ref().map_or_else(|| name.to_owned(), |owner| format!("{owner}/{name}"))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source {
    Url,
    Site(&'static Provider),
}

impl Source {
    fn symbol(self) -> Symbol {
        match self {
            Self::Url => Symbol::Icon(Icon::Link),
            Self::Site(provider) => site_symbol(provider),
        }
    }
}

/// What the dialog asks for now.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Step {
    Sources,
    New,
    Folder,
    Repository(Source),
    /// Where a clone goes.
    Destination(Repository),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Repository {
    source: Source,
    name: SharedString,
    about: SharedString,
    url: Arc<str>,
    /// The folder that the clone gets, in the one that the user chooses.
    folder: String,
}

/// One line of the list.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    New,
    Folder,
    Url,
    /// With what keeps it from being used, if anything does.
    Site(&'static Provider, Option<SharedString>),
    /// Whether a new project gets a repository on this site.
    Publish(Publisher),
    Existing,
    /// The folder above.
    Up,
    /// A folder, by its place in the listing.
    Enter(usize),
}

pub struct AddProject {
    client: Client,
    setup: Arc<Setup>,
    sites: Arc<Sites>,
    /// The folder of the project that the user is in, for paths that begin with a dot.
    here: Option<Arc<str>>,
    step: Step,
    /// The steps before, with what was written there.
    before: Vec<(Step, String)>,
    field: Entity<Editor>,
    text: String,
    rows: Vec<Row>,
    active: Option<usize>,
    /// What is in the folder that the field names. `None` inside means that it can't be listed,
    /// mostly because it is not there.
    listing: Option<(Arc<str>, Option<Arc<Listing>>)>,
    /// Where the user goes as soon as it is known what is there.
    going: Option<String>,
    publisher: Option<Publisher>,
    /// The question that has to be answered before it can go on.
    lookup: Option<Ask>,
    /// Whether the project is being added.
    is_busy: bool,
    problem: Option<(SharedString, SharedString)>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<Addition> for AddProject {}
impl EventEmitter<DismissEvent> for AddProject {}

impl AddProject {
    pub fn new(
        client: Client,
        setup: Arc<Setup>,
        sites: Arc<Sites>,
        here: Option<Arc<str>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let field = cx.new(|cx| Editor::line(window, cx));
        field.update(cx, |field, cx| field.focus(window, cx));
        cx.observe_in(&field, window, |this, _, window, cx| this.follow_field(window, cx)).detach();
        // The user may have signed in somewhere since the last time.
        client.send(Command::Ask(Ask::Sites));
        let mut dialog = Self {
            client,
            setup,
            sites,
            here,
            step: Step::Sources,
            before: Vec::new(),
            field,
            text: String::new(),
            rows: Vec::new(),
            active: Some(0),
            listing: None,
            going: None,
            publisher: None,
            lookup: None,
            is_busy: false,
            problem: None,
            scroll: UniformListScrollHandle::new(),
        };
        dialog.list();
        dialog
    }

    pub fn set_setup(&mut self, setup: Arc<Setup>, cx: &mut Context<Self>) {
        self.setup = setup;
        self.list_again(cx);
    }

    pub fn set_sites(&mut self, sites: Arc<Sites>, cx: &mut Context<Self>) {
        self.sites = sites;
        self.list_again(cx);
    }

    /// Takes the answer to something that this dialog has asked for.
    pub fn answer(&mut self, ask: &Ask, answer: &Result<Answer, String>, window: &mut Window, cx: &mut Context<Self>) {
        match (ask, answer) {
            (Ask::Folders { folder, .. }, answer) => {
                let listing = if let Ok(Answer::Folders(listing)) = answer { Some(listing.clone()) } else { None };
                let is_next = self.going.as_ref().is_some_and(|going| path::split(going).0 == &**folder);
                if is_next || path::split(&self.text).0 == &**folder {
                    self.listing = Some((folder.clone(), listing));
                }
                if let Some(next) = self.going.take_if(|_| is_next) {
                    self.write(next, window, cx);
                } else {
                    self.list_again(cx);
                }
            }
            (Ask::Repository { .. }, answer) if self.lookup.as_ref() == Some(ask) => {
                self.lookup = None;
                match (answer, &self.step) {
                    (Ok(Answer::Repository(found)), Step::Repository(source)) => {
                        let (name, about) = (ui::shared(&found.name_with_owner), ui::shared(&found.url));
                        self.choose_destination(*source, name, about, found.clone_url().clone(), window, cx);
                    }
                    (Err(reason), _) => self.complain("Repository lookup failed", reason.clone(), cx),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    /// Says why the project was not added. The user can change something and try again.
    pub fn fail(&mut self, title: &'static str, reason: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.is_busy = false;
        self.field.update(cx, |field, _| field.set_locked(false));
        self.complain(title, reason, cx);
    }

    fn complain(&mut self, title: impl Into<SharedString>, reason: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.problem = Some((title.into(), reason.into()));
        cx.notify();
    }

    /// Whether the field is for the path of a folder.
    fn has_path(&self) -> bool {
        matches!(self.step, Step::Folder | Step::Destination(_))
    }

    fn follow_field(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let now = self.field.read(cx).draft().text().to_owned();
        if now == self.text {
            // Only the caret has moved.
            return cx.notify();
        }
        let pasted = if self.has_path() { path::pasted(&self.text, &now) } else { now };
        self.write(pasted, window, cx);
    }

    /// Takes this as what is in the field, and puts it there if it is not.
    fn write(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        self.text = text;
        self.field.update(cx, |field, cx| {
            if field.draft().text() != self.text {
                field.set_text(&self.text, window, cx);
            }
        });
        self.problem = None;
        self.lookup = None;
        self.going = None;
        if self.step == Step::Folder && self.text.is_empty() {
            return self.go_back(window, cx);
        }
        self.list();
        self.active = (self.step == Step::Sources && !self.rows.is_empty()).then_some(0);
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    /// Finds the rows again after something else than the field has changed.
    fn list_again(&mut self, cx: &mut Context<Self>) {
        let active = self.active.and_then(|active| self.rows.get(active)).cloned();
        self.list();
        let same = active.and_then(|active| self.rows.iter().position(|row| is_same(row, &active)));
        let first = (self.step == Step::Sources && !self.rows.is_empty()).then_some(0);
        self.active = same.or(first);
        cx.notify();
    }

    /// Works out what the list shows, and asks for what is missing.
    fn list(&mut self) {
        self.rows = match &self.step {
            Step::Sources => sources(&self.setup, &self.sites, &self.text),
            Step::New => {
                let publishers = self.setup.publishers(&self.sites).into_iter();
                let publishers = publishers.map(|(provider, owner)| Row::Publish(Publisher { provider, owner }));
                publishers.chain([Row::Existing]).collect()
            }
            Step::Repository(_) => Vec::new(),
            Step::Folder | Step::Destination(_) if !self.can_browse() => Vec::new(),
            Step::Folder | Step::Destination(_) => {
                let (folder, typed) = path::split(&self.text);
                if self.listing.as_ref().is_none_or(|(listed, _)| **listed != *folder) {
                    let folder: Arc<str> = folder.into();
                    self.listing = None;
                    self.client.send(Command::Ask(self.folders(folder)));
                }
                // The folder of the clone itself is no search.
                let typed = if self.clone_folder() == Some(typed) { "" } else { typed };
                let up = path::parent(path::split(&self.text).0).map(|_| Row::Up);
                let found = path::matching(self.folders_here(), typed);
                up.into_iter().chain(found.into_iter().map(Row::Enter)).collect()
            }
        };
    }

    fn folders(&self, folder: Arc<str>) -> Ask {
        let here = self.here.clone().filter(|_| path::is_relative(&folder));
        Ask::Folders { folder, here }
    }

    /// Whether the field names a folder that the server can find.
    fn can_browse(&self) -> bool {
        path::is_path(&self.text) && !self.lacks_project()
    }

    fn lacks_project(&self) -> bool {
        self.has_path() && path::is_relative(self.text.trim()) && self.here.is_none()
    }

    fn folders_here(&self) -> &[Folder] {
        let listing = self.listing.as_ref().and_then(|(_, listing)| listing.as_ref());
        listing.map_or(&[], |listing| &listing.folders)
    }

    /// The last part of a clone's folder. It stays when the user goes to another one.
    fn clone_folder(&self) -> Option<&str> {
        match &self.step {
            Step::Destination(repository) => Some(path::last_name(&repository.folder)),
            _ => None,
        }
    }

    /// Whether what the field names is not there yet, so that it will be made.
    fn is_missing(&self) -> bool {
        let Some((_, listing)) = self.listing.as_ref().filter(|_| self.can_browse()) else { return false };
        let typed = path::split(&self.text).1;
        self.active.is_none()
            && if typed.is_empty() { listing.is_none() } else { path::exact(self.folders_here(), typed).is_none() }
    }

    /// The folder that the field names, without anything that only means something here.
    fn named_folder(&self) -> String {
        let listing = self.listing.as_ref().and_then(|(_, listing)| listing.as_ref());
        let typed = path::split(&self.text).1;
        let known = if typed.is_empty() {
            listing.map(|listing| &listing.path)
        } else {
            path::exact(self.folders_here(), typed).map(|folder| &folder.path)
        };
        known.map_or_else(|| self.text.trim().to_owned(), |path| path.to_string())
    }

    fn go(&mut self, step: Step, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let before = std::mem::replace(&mut self.step, step);
        self.before.push((before, std::mem::take(&mut self.text)));
        self.show(text, window, cx);
    }

    /// Shows the step that is chosen now, with this in the field.
    fn show(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.text = text.to_owned();
        self.listing = None;
        self.going = None;
        self.lookup = None;
        self.problem = None;
        self.list();
        self.active = (self.step == Step::Sources && !self.rows.is_empty()).then_some(0);
        self.scroll = UniformListScrollHandle::new();
        self.field.update(cx, |field, cx| field.start_over(text, window, cx));
        cx.notify();
    }

    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // What is being added can't be changed any more, so there is nothing to go back to.
        match self.before.pop().filter(|_| !self.is_busy) {
            Some((step, text)) => {
                self.step = step;
                self.show(&text, window, cx);
            }
            None => cx.emit(DismissEvent),
        }
    }

    fn choose(&mut self, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(row) = self.rows.get(index).cloned().filter(|_| !self.is_busy) else { return };
        match row {
            Row::New => self.go(Step::New, "", window, cx),
            Row::Folder => self.go(Step::Folder, &self.setup.beginning(), window, cx),
            Row::Url => self.go(Step::Repository(Source::Url), "", window, cx),
            Row::Site(provider, None) => self.go(Step::Repository(Source::Site(provider)), "", window, cx),
            Row::Site(_, Some(_)) => {}
            Row::Publish(publisher) => {
                let is_chosen = self.publisher.as_ref() == Some(&publisher);
                self.publisher = (!is_chosen).then_some(publisher);
            }
            Row::Existing => self.go_back(window, cx),
            Row::Up => {
                let folder = path::split(&self.text).0;
                if let Some(parent) = path::parent(folder) {
                    let next = path::below(parent, self.clone_folder().unwrap_or_default());
                    self.browse(next, window, cx);
                }
            }
            Row::Enter(index) => {
                let name = self.folders_here()[index].name.clone();
                self.enter(&name, window, cx);
            }
        }
        cx.notify();
    }

    /// Goes into a folder in the one that shows.
    fn enter(&mut self, name: &str, window: &mut Window, cx: &mut Context<Self>) {
        let folder = path::opened(&path::below(path::split(&self.text).0, name));
        let next = match self.clone_folder() {
            // The user chose the clone's own folder.
            Some(own) if own != name => path::below(&folder, own),
            _ => folder,
        };
        self.browse(next, window, cx);
    }

    /// Goes to another folder once it is known what is in it, so that the list doesn't flicker.
    fn browse(&mut self, next: String, window: &mut Window, cx: &mut Context<Self>) {
        let folder = path::split(&next).0;
        if self.listing.as_ref().is_some_and(|(listed, _)| **listed == *folder) {
            self.write(next, window, cx);
            return;
        }
        self.client.send(Command::Ask(self.folders(folder.into())));
        self.going = Some(next);
    }

    /// Completes the path, as Tab does in a shell.
    fn complete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(active) = self.active {
            return self.choose(active, window, cx);
        }
        let (folder, typed) = path::split(&self.text);
        let folders = self.folders_here();
        let names = self.rows.iter().filter_map(|row| match row {
            Row::Enter(index) => Some(&*folders[*index].name),
            _ => None,
        });
        match path::complete(names, typed) {
            Some(Completion::Enter(name)) => self.enter(&name, window, cx),
            Some(Completion::Extend(name)) if self.step == Step::Folder => {
                self.write(format!("{folder}{name}"), window, cx);
            }
            _ => {}
        }
    }

    fn can_submit(&self) -> bool {
        let is_blank = self.text.trim().is_empty();
        !self.is_busy
            && self.lookup.is_none()
            && match &self.step {
                Step::Sources => false,
                Step::New => is_name(&self.text),
                Step::Repository(_) => !is_blank,
                Step::Folder | Step::Destination(_) => self.can_browse(),
            }
    }

    /// Does what the button in the field says.
    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_submit() {
            return;
        }
        self.problem = None;
        let text: Arc<str> = self.text.trim().into();
        match &self.step {
            Step::Sources => {}
            Step::New => {
                // The account may have gone since it was chosen.
                let publishers = self.setup.publishers(&self.sites);
                let publisher = self.publisher.clone().filter(|chosen| {
                    publishers.iter().any(|(provider, owner)| (*provider, owner) == (chosen.provider, &chosen.owner))
                });
                self.add(Addition::New { name: text, publisher }, cx);
            }
            Step::Folder | Step::Destination(_) => self.submit_folder(&self.named_folder(), cx),
            Step::Repository(source @ Source::Url) => {
                let url = self.sites.clone_url(&text);
                self.choose_destination(*source, ui::shared(&text), url.clone().into(), url.into(), window, cx);
            }
            Step::Repository(Source::Site(provider)) => {
                if provider.kind == "github" && remote::lacks_name(&text) {
                    let reason = "Enter the full owner/repository name.";
                    return self.complain("Repository name incomplete", reason, cx);
                }
                let ask = Ask::Repository { provider: provider.kind, name: text };
                self.client.send(Command::Ask(ask.clone()));
                self.lookup = Some(ask);
            }
        }
        cx.notify();
    }

    /// Adds this folder, or clones into it.
    fn submit_folder(&mut self, folder: &str, cx: &mut Context<Self>) {
        match (path::resolve(folder, self.here.as_deref()), &self.step) {
            (Ok(folder), Step::Destination(repository)) => {
                let url = repository.url.clone();
                self.add(Addition::Clone { url, folder: folder.into() }, cx);
            }
            (Ok(folder), _) => self.add(Addition::Folder(folder.into()), cx),
            (Err(reason), _) => self.complain("Failed to add project", reason, cx),
        }
    }

    fn add(&mut self, addition: Addition, cx: &mut Context<Self>) {
        self.is_busy = true;
        self.field.update(cx, |field, _| field.set_locked(true));
        cx.emit(addition);
        cx.notify();
    }

    fn choose_destination(
        &mut self,
        source: Source,
        name: SharedString,
        about: SharedString,
        url: Arc<str>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let folder = remote::clone_folder(&url, self.setup.nests_clones);
        let text = path::below(&self.setup.beginning(), &folder);
        self.go(Step::Destination(Repository { source, name, about, url, folder }), &text, window, cx);
    }

    /// Lets the user choose a folder with the system's own dialog.
    fn pick_folder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let options =
            PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Choose".into()) };
        let picked = cx.prompt_for_paths(options);
        let step = self.step.clone();
        cx.spawn_in(window, async move |this, cx| {
            let picked = picked.await;
            _ = this.update_in(cx, |this, window, cx| {
                this.field.update(cx, |field, cx| field.focus(window, cx));
                if this.step != step || this.is_busy {
                    return;
                }
                match picked {
                    Ok(Ok(Some(paths))) => {
                        let Some(picked) = paths.first().and_then(|path| path.to_str()) else { return };
                        let folder = match this.clone_folder() {
                            // The user may have chosen the clone's own folder.
                            Some(own) if own != path::last_name(picked) => path::below(picked, own),
                            _ => picked.to_owned(),
                        };
                        this.submit_folder(&folder, cx);
                    }
                    Ok(Err(error)) => {
                        let reason = error.to_string().lines().next().unwrap_or_default().to_owned();
                        this.complain("Couldn't open the folder dialog", reason, cx);
                    }
                    // Nothing was picked.
                    Ok(Ok(None)) | Err(_) => {}
                }
            });
        })
        .detach();
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let modifiers = event.keystroke.modifiers;
        let is_submit = modifiers.secondary(cx) && !modifiers.alt && !modifiers.shift;
        let (key, count) = (&*event.keystroke.key, self.rows.len());
        match key {
            "enter" if is_submit && self.step != Step::Sources => self.submit(window, cx),
            _ if modifiers.modified() => return,
            "escape" => self.go_back(window, cx),
            // The field only leaves this key to us when there is nothing to erase. Someone who
            // holds it down wants to erase the text, and not to leave.
            "backspace" if !event.is_held => self.go_back(window, cx),
            "enter" => match self.active {
                Some(active) => self.choose(active, window, cx),
                None => self.submit(window, cx),
            },
            "tab" => {
                if self.has_path() {
                    self.complete(window, cx);
                }
            }
            "up" | "down" if count > 0 => {
                let active = match (self.active, key) {
                    (None, "up") => count - 1,
                    (None, _) => 0,
                    (Some(active), "up") => (active + count - 1) % count,
                    (Some(active), _) => (active + 1) % count,
                };
                self.active = Some(active);
                self.scroll.scroll_to_item(active, ScrollStrategy::Nearest);
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The button in the field: what it says, and the key for it.
    fn button(&self) -> Option<(&'static str, SharedString)> {
        let label = match &self.step {
            Step::Sources => return None,
            Step::New if self.is_busy => "Creating",
            Step::New => "Create",
            Step::Repository(_) if self.lookup.is_some() => "Working",
            Step::Repository(Source::Url) => "Continue",
            Step::Repository(Source::Site(_)) => "Lookup",
            Step::Folder if self.is_busy => "Adding",
            Step::Folder if self.is_missing() => "Create & Add",
            Step::Folder => "Add",
            Step::Destination(_) if self.is_busy => "Cloning",
            Step::Destination(_) if self.is_missing() => "Create & Clone",
            Step::Destination(_) => "Clone",
        };
        let key = if self.active.is_some() { format!("{CONTROL} Enter").into() } else { "Enter".into() };
        Some((label, key))
    }

    fn hint(&self) -> SharedString {
        match &self.step {
            Step::Sources => "Search...".into(),
            Step::New => "Project name".into(),
            Step::Repository(Source::Url) => "Enter Git clone URL".into(),
            Step::Repository(Source::Site(provider)) => {
                format!("Enter {} repository ({})", provider.list_label, provider.hint).into()
            }
            Step::Folder | Step::Destination(_) => "Enter a path".into(),
        }
    }

    /// What is in the list when it has no rows.
    fn emptiness(&self) -> &'static str {
        match &self.step {
            Step::Sources => "No matching sources.",
            Step::Repository(Source::Url) => "Enter a Git clone URL and press Enter to continue.",
            Step::Repository(Source::Site(_)) => "Enter a repository path and press Enter to look it up.",
            _ if self.lacks_project() => "Relative paths require an active project.",
            Step::Destination(_) => "Choose a destination path and press Enter to clone.",
            _ if !self.can_browse() => "Enter a path that begins with / or ~/.",
            _ if self.is_missing() => "Press Enter to create this folder and add it as a project.",
            _ => "No folders here.",
        }
    }

    fn row(&self, index: usize, cx: &mut Context<Self>) -> AnyElement {
        let is_active = self.active == Some(index);
        let muted = theme().muted;
        let words = || div().flex().flex_col().flex_1().min_w_0();
        let beside = |title: SharedString, about: String| {
            let about = ui::cut_off(about).text_size(px(12.)).text_color(fade(muted, 0.7));
            div()
                .flex()
                .flex_1()
                .items_center()
                .min_w_0()
                .gap(px(8.))
                .child(div().flex_none().child(title))
                .child(about)
        };
        let (symbol_, content, end) = match &self.rows[index] {
            Row::New => {
                let about = "Start a new Git repository from a name".to_owned();
                (Symbol::Icon(Icon::FolderGit), beside("New project".into(), about), None)
            }
            Row::Folder => {
                let content = beside("Local folder".into(), "Browse a folder on disk".to_owned());
                (Symbol::Icon(Icon::FolderPlus), content, None)
            }
            Row::Url => (Source::Url.symbol(), beside("Git URL".into(), "Clone from a remote URL".to_owned()), None),
            Row::Site(provider, problem) => {
                let title = SharedString::from(format!("{} repository", provider.list_label));
                let (content, end) = match problem {
                    None => (beside(title, format!("Clone {} {}", provider.list_label, provider.hint)), None),
                    Some(problem) => {
                        let content = words().child(ui::cut_off(title)).child(dialog::about(problem.clone()));
                        (content.opacity(0.64), Some(setup_note().into_any_element()))
                    }
                };
                (site_symbol(provider), content, end)
            }
            Row::Publish(publisher) => {
                let label = publisher.provider.label;
                let about = match (self.setup.new_folder(&self.text), &publisher.owner) {
                    (Some(folder), _) if !self.text.trim().is_empty() => publisher.repository(&folder),
                    (_, Some(owner)) => owner.clone(),
                    (_, None) => format!("Your {label} account"),
                };
                let title = SharedString::from(format!("Create private repository on {label}"));
                let content = words().child(ui::cut_off(title)).child(dialog::about(about));
                let is_chosen = self.publisher.as_ref() == Some(publisher);
                let check = ui::checkbox(if is_chosen { ui::Check::Yes } else { ui::Check::No });
                (site_symbol(publisher.provider), content, Some(check.into_any_element()))
            }
            Row::Existing => {
                let content = words().child("Add existing project");
                let content = content.child(dialog::about("Open a folder or clone a repository"));
                let end = icon(Icon::ChevronRight, 16., fade(muted, 0.7)).into_any_element();
                (Symbol::Icon(Icon::FolderPlus), content, Some(end))
            }
            Row::Up => (Symbol::Icon(Icon::CornerLeftUp), words().child(".."), None),
            Row::Enter(folder) => {
                let name = ui::shared(&self.folders_here()[*folder].name);
                (Symbol::Icon(Icon::Folder), words().child(ui::cut_off(name)), None)
            }
        };
        let is_usable = !matches!(self.rows[index], Row::Site(_, Some(_)));
        dialog::row(is_active)
            .id(("row", index))
            .w_full()
            .when(is_usable, |row| row.cursor_pointer())
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if this.active != Some(index) {
                    this.active = Some(index);
                    cx.notify();
                }
            }))
            .on_click(cx.listener(move |this, _, window, cx| this.choose(index, window, cx)))
            .child(symbol(symbol_, 16., if is_usable { muted } else { fade(muted, 0.64) }))
            .child(content)
            .children(end)
            .into_any_element()
    }

    /// What is above the list: what the project will be, or what will be cloned.
    fn summary(&self) -> Option<Div> {
        let (label, symbol_, title, about) = match &self.step {
            Step::New => {
                let name = self.text.trim();
                let (title, about) = if name.is_empty() {
                    let root = self.setup.new_projects.as_deref().unwrap_or_default();
                    ("New project".into(), format!("Goes in {root}"))
                } else {
                    (name.to_owned().into(), format!("Creates {}", self.setup.new_folder(name).unwrap_or_default()))
                };
                (None, Symbol::Icon(Icon::FolderGit), title, about.into())
            }
            Step::Destination(Repository { source, name, about, .. }) => {
                (Some("Repository"), source.symbol(), name.clone(), about.clone())
            }
            _ => return None,
        };
        let words = div().flex().flex_col().flex_1().min_w_0();
        let words = words.child(ui::cut_off(title)).child(dialog::about(about));
        let row = dialog::row(false).child(symbol(symbol_, 16., theme().muted)).child(words);
        Some(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .when(label.is_none(), |summary| summary.pt(px(PADDING)))
                .children(label.map(dialog::label))
                .child(div().px(px(PADDING)).child(row)),
        )
    }

    /// The folders, of which there can be a great many.
    fn folder_list(&self, room: f32, cx: &mut Context<Self>) -> Div {
        let rows =
            cx.processor(|this, range: Range<usize>, _, cx| range.map(|index| this.row(index, cx)).collect::<Vec<_>>());
        let label = if self.step == Step::Folder { "Directories" } else { "Select where to clone" };
        let height = (self.rows.len() as f32 * dialog::ROW).min((room - 36. - PADDING).max(dialog::ROW));
        let list = uniform_list("folders", self.rows.len(), rows).track_scroll(&self.scroll).size_full();
        let list = div().flex_none().h(px(height)).mx(px(PADDING)).mb(px(PADDING)).child(list);
        div().flex().flex_col().flex_none().child(dialog::label(label)).child(list)
    }

    fn list_view(&self, room: f32, cx: &mut Context<Self>) -> Div {
        let list = div().flex().flex_col().flex_none().px(px(PADDING)).pb(px(PADDING));
        match &self.step {
            Step::Folder | Step::Destination(_) => {
                if self.can_browse() && self.listing.is_none() {
                    let note = div().px(px(16.)).py(px(12.)).line_height(px(20.)).text_color(theme().muted);
                    return note.child("Loading folders...");
                }
                // With nothing but the way up, it has to be said what Enter does.
                let note = (self.rows.is_empty() || self.step == Step::Folder && self.is_missing())
                    .then(|| dialog::note(self.emptiness()));
                let folders = (!self.rows.is_empty()).then(|| self.folder_list(room, cx));
                div().flex().flex_col().children(folders).children(note)
            }
            _ if self.rows.is_empty() => dialog::note(self.emptiness()),
            Step::New => {
                let rows: Vec<_> = (0..self.rows.len()).map(|index| self.row(index, cx)).collect();
                let has_options = rows.len() > 1;
                let mut rows = rows.into_iter();
                let existing = rows.next_back();
                div()
                    .flex()
                    .flex_col()
                    .when(has_options, |all| all.child(dialog::label("Options")).child(list.children(rows)))
                    .child(
                        div()
                            .px(px(PADDING))
                            .pb(px(PADDING))
                            .when(!has_options, |all| all.pt(px(PADDING)))
                            .children(existing),
                    )
            }
            _ => {
                let rows: Vec<_> = (0..self.rows.len()).map(|index| self.row(index, cx)).collect();
                div().flex().flex_col().child(dialog::label("Sources")).child(list.children(rows))
            }
        }
    }
}

impl Render for AddProject {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let back = dialog::back_button().on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx)));
        let submit = self.button().map(|(label, key)| {
            let can_submit = self.can_submit();
            let label = div().flex().items_center().gap(px(6.)).child(label).child(dialog::keycap(key).h(px(16.)));
            ui::outline_button("submit", label)
                .mr(px(2.))
                .ml(px(8.))
                .pr(px(3.))
                .map(|button| if can_submit { button.cursor_pointer() } else { button.opacity(0.64) })
                .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx)))
        });
        let field = dialog::field(back, &self.field, self.text.is_empty(), self.hint()).children(submit);
        let summary = self.summary();
        let mut room = dialog::highest(window) - dialog::FIELD - dialog::FOOTER - 2.;
        if summary.is_some() {
            room -= if self.step == Step::New { 56. } else { 84. };
        }
        let problem = self.problem.clone().map(|(title, reason)| {
            room -= 60.;
            div()
                .flex()
                .flex_col()
                .flex_none()
                .mx(px(PADDING))
                .mb(px(4.))
                .px(px(8.))
                .py(px(8.))
                .rounded(px(theme().round(8.)))
                .border_1()
                .border_color(theme().problem_edge)
                .bg(theme().problem)
                .line_height(px(20.))
                .child(div().font_weight(FontWeight::MEDIUM).text_color(theme().error).child(title))
                .child(div().text_size(px(12.)).line_height(px(16.)).text_color(theme().muted).child(reason))
        });
        let enter = match (&self.step, self.active.and_then(|active| self.rows.get(active))) {
            (Step::Sources, _) => Some("Select"),
            (Step::New, Some(Row::Publish(_))) => Some("Toggle"),
            (_, Some(_)) => Some("Select"),
            (Step::New, None) => Some("Create"),
            (Step::Repository(Source::Url), None) => Some("Continue"),
            (Step::Repository(Source::Site(_)), None) => Some("Lookup"),
            (Step::Folder | Step::Destination(_), None) => None,
        };
        let files = self.has_path().then(|| {
            div()
                .id("files")
                .text_size(px(12.))
                .line_height(px(20.))
                .cursor_pointer()
                .hover(|style| style.text_color(theme().foreground))
                .on_click(cx.listener(|this, _, window, cx| this.pick_folder(window, cx)))
                .child(FILES)
        });
        let footer = dialog::footer(enter).child(div().flex_1()).children(files);
        let dialog = dialog::dialog(window)
            // A press inside must not reach the backdrop.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(field)
            .children(problem)
            .children(summary)
            .child(self.list_view(room, cx))
            .child(footer);
        dialog::backdrop(window)
            .on_key_down(cx.listener(|this, event, window, cx| this.key(event, window, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|_, _, _, cx| cx.emit(DismissEvent)))
            .child(dialog)
    }
}

/// Whether two rows stand for the same thing, even if more is known about it now.
fn is_same(one: &Row, other: &Row) -> bool {
    match (one, other) {
        (Row::Site(one, _), Row::Site(other, _)) => one == other,
        (Row::Publish(one), Row::Publish(other)) => one.provider == other.provider,
        _ => one == other,
    }
}

/// Where projects can come from. Every word of a search has to be about the source.
fn sources(setup: &Setup, sites: &Sites, query: &str) -> Vec<Row> {
    let query = query.to_lowercase();
    let fits = |terms: &str| {
        let terms = terms.to_lowercase();
        query.split_whitespace().all(|word| terms.contains(word))
    };
    let sites = setup.sources(sites).into_iter().map(|provider| {
        let terms = format!("clone remote repository repo git {} {}", provider.list_label, provider.hint);
        (Row::Site(provider, sites.problem(provider).map(Into::into)), terms)
    });
    let new = (Row::New, "new project create empty repository git init".to_owned());
    let others = [
        (Row::Folder, "local folder directory browse".to_owned()),
        (Row::Url, "clone remote repository repo git url".to_owned()),
    ];
    let new = setup.new_projects.is_some().then_some(new);
    let all = new.into_iter().chain(others).chain(sites);
    all.filter(|(_, terms)| fits(terms)).map(|(row, _)| row).collect()
}

fn site_symbol(provider: &Provider) -> Symbol {
    Symbol::Mark(match provider.kind {
        "github" => Mark::GitHub,
        "gitlab" => Mark::GitLab,
        "bitbucket" | "bitbucket-data-center" => Mark::Bitbucket,
        "cursor-origin" => Mark::Cursor,
        "forgejo" => Mark::Forgejo,
        "tanstack-source" => Mark::TanStack,
        "azure-devops" => Mark::AzureDevOps,
        "gitcafe" => Mark::GitCafe,
        _ => return Symbol::Icon(Icon::Globe),
    })
}

/// Marks a site that the server can't use yet.
fn setup_note() -> Div {
    div()
        .flex_none()
        .px(px(6.))
        .rounded(px(theme().round(6.)))
        .border_1()
        .border_color(theme().warning_edge)
        .bg(theme().warning_surface)
        .text_size(px(12.))
        .line_height(px(18.))
        .text_color(theme().warning)
        .child("Setup Required")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_search_finds_sources_by_what_they_are_for() {
        let setup = Setup::parse(r#"{"newProjectsRoot":"/srv/new"}"#).unwrap();
        let sites = Sites::default();
        let found = |query: &str| sources(&setup, &sites, query);
        assert!(matches!(&*found(""), [Row::New, Row::Folder, Row::Url, Row::Site(_, Some(_))]));
        assert!(matches!(&*found("Clone"), [Row::Url, Row::Site(..)]));
        assert!(matches!(&*found("git new"), [Row::New]));
        assert!(matches!(&*found("browse"), [Row::Folder]));
        assert!(found("unknown").is_empty());
        assert!(!sources(&Setup::default(), &sites, "").contains(&Row::New), "the server can't make projects");
    }

    #[test]
    fn repositories_are_named_after_the_folder() {
        let provider = Provider::find("github").unwrap();
        let publisher = |owner: Option<&str>| Publisher { provider, owner: owner.map(str::to_owned) };
        assert_eq!(publisher(Some("ada")).repository("/srv/new/star-map"), "ada/star-map");
        assert_eq!(publisher(None).repository("/srv/new/star-map/"), "star-map");
    }
}
