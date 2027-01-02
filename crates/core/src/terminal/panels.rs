//! How a thread arranges its terminals, in the drawer below it and in the panel next to it, and the
//! files, side chats and pull requests that the panel has, too.

use std::{mem, sync::Arc};

use rustc_hash::FxHashSet;

use super::free_id;
use crate::{
    model::Id,
    pull_request::{Reference, Target},
};

/// More don't fit next to each other.
pub const MOST_IN_GROUP: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Split {
    #[default]
    SideBySide,
    Stacked,
}

/// Terminals that show at the same time, in one tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub terminals: Vec<Id>,
    pub split: Split,
}

/// What a tab shows, or a part of one.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Page {
    Terminal(Id),
    /// The files of the folder that the thread works in.
    Explorer,
    /// One of these files, or one from elsewhere with its whole path.
    File(Arc<str>),
    /// Another conversation, by the id of its thread.
    SideChat(Id),
    PullRequest(Arc<Reference>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tab {
    Terminals(Group),
    Explorer,
    File {
        path: Arc<str>,
        /// Otherwise the next file that the user looks at takes its place.
        is_kept: bool,
    },
    SideChat(Id),
    PullRequest(Target),
}

impl Tab {
    fn has(&self, page: &Page) -> bool {
        match (self, page) {
            (Self::Terminals(group), Page::Terminal(terminal)) => group.terminals.contains(terminal),
            (Self::Explorer, Page::Explorer) => true,
            (Self::File { path, .. }, Page::File(file)) => path == file,
            (Self::SideChat(chat), Page::SideChat(known)) => chat == known,
            (Self::PullRequest(target), Page::PullRequest(reference)) => target.reference == *reference,
            _ => false,
        }
    }

    /// What shows first in it.
    pub fn first(&self) -> Option<Page> {
        match self {
            Self::Terminals(group) => group.terminals.first().cloned().map(Page::Terminal),
            Self::Explorer => Some(Page::Explorer),
            Self::File { path, .. } => Some(Page::File(path.clone())),
            Self::SideChat(chat) => Some(Page::SideChat(chat.clone())),
            Self::PullRequest(target) => Some(Page::PullRequest(target.reference.clone())),
        }
    }

    /// Everything that it shows.
    pub fn pages(&self) -> Vec<Page> {
        match self {
            Self::Terminals(group) => group.terminals.iter().cloned().map(Page::Terminal).collect(),
            other => other.first().into_iter().collect(),
        }
    }
}

/// Tabs, of which one shows. The drawer only has terminals in them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    tabs: Vec<Tab>,
    /// What was used last. Without it, there are no tabs.
    active: Option<Page>,
}

impl Layout {
    pub fn tabs(&self) -> &[Tab] {
        &self.tabs
    }

    /// The tabs that have terminals.
    pub fn groups(&self) -> impl Iterator<Item = &Group> {
        self.tabs.iter().filter_map(|tab| match tab {
            Tab::Terminals(group) => Some(group),
            _ => None,
        })
    }

    pub fn active(&self) -> Option<&Page> {
        self.active.as_ref()
    }

    pub fn active_terminal(&self) -> Option<&Id> {
        match &self.active {
            Some(Page::Terminal(terminal)) => Some(terminal),
            _ => None,
        }
    }

    /// The terminals that show at the same time, if any do.
    pub fn active_group(&self) -> Option<&Group> {
        match self.tabs.get(self.tab_of(self.active.as_ref()?)?) {
            Some(Tab::Terminals(group)) => Some(group),
            _ => None,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    pub fn terminals(&self) -> impl Iterator<Item = &Id> {
        self.groups().flat_map(|group| &group.terminals)
    }

    /// The files that have a tab.
    pub fn files(&self) -> impl Iterator<Item = &Arc<str>> {
        self.tabs.iter().filter_map(|tab| match tab {
            Tab::File { path, .. } => Some(path),
            _ => None,
        })
    }

    /// The side chats that have a tab.
    pub fn side_chats(&self) -> impl Iterator<Item = &Id> {
        self.tabs.iter().filter_map(|tab| match tab {
            Tab::SideChat(chat) => Some(chat),
            _ => None,
        })
    }

    /// The pull requests that have a tab.
    pub fn pull_requests(&self) -> impl Iterator<Item = &Target> {
        self.tabs.iter().filter_map(|tab| match tab {
            Tab::PullRequest(target) => Some(target),
            _ => None,
        })
    }

    /// The pull request that shows.
    pub fn active_pull_request(&self) -> Option<&Target> {
        let Some(Page::PullRequest(active)) = &self.active else { return None };
        self.pull_requests().find(|target| target.reference == *active)
    }

    pub fn has(&self, terminal: &str) -> bool {
        self.terminals().any(|known| &**known == terminal)
    }

    /// Where the tab is that has a page.
    pub fn tab_of(&self, page: &Page) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.has(page))
    }

    fn group_of(&mut self, terminal: &str) -> Option<(usize, &mut Group)> {
        self.tabs.iter_mut().enumerate().find_map(|(index, tab)| match tab {
            Tab::Terminals(group) if group.terminals.iter().any(|known| &**known == terminal) => Some((index, group)),
            _ => None,
        })
    }

    pub fn activate(&mut self, page: &Page) {
        if self.tab_of(page).is_some() {
            self.active = Some(page.clone());
        }
    }

    /// Goes to the next terminal or the one before, and from the last one to the first.
    pub fn step(&mut self, is_forward: bool) {
        let all: Vec<&Id> = self.terminals().collect();
        let Some(index) = all.iter().position(|known| Some(*known) == self.active_terminal()) else { return };
        let step = if is_forward { 1 } else { all.len() - 1 };
        self.active = Some(Page::Terminal(all[(index + step) % all.len()].clone()));
    }

    /// Adds a terminal with a tab of its own, and shows it.
    fn add(&mut self, terminal: Id) {
        self.tabs.push(Tab::Terminals(Group { terminals: vec![terminal.clone()], split: Split::default() }));
        self.active = Some(Page::Terminal(terminal));
    }

    /// Shows the files of the folder, without one in particular.
    pub fn open_explorer(&mut self) {
        if self.tab_of(&Page::Explorer).is_none() {
            self.tabs.push(Tab::Explorer);
        }
        self.active = Some(Page::Explorer);
    }

    /// Shows a file. One that the user only looks at takes the place of the one before. The
    /// explorer needs no tab of its own anymore, as it is next to the file.
    pub fn open_file(&mut self, path: &Arc<str>, is_kept: bool) {
        let page = Page::File(path.clone());
        let tab = Tab::File { path: path.clone(), is_kept };
        let explorer = self.tab_of(&Page::Explorer);
        let preview = self.tabs.iter().position(|tab| matches!(tab, Tab::File { is_kept: false, .. }));
        match (self.tab_of(&page), preview.filter(|_| !is_kept), explorer) {
            (Some(index), ..) => {
                if let Tab::File { is_kept: known, .. } = &mut self.tabs[index] {
                    *known |= is_kept;
                }
            }
            (None, Some(index), _) | (None, None, Some(index)) => self.tabs[index] = tab,
            (None, None, None) => self.tabs.push(tab),
        }
        self.tabs.retain(|tab| *tab != Tab::Explorer);
        self.active = Some(page);
    }

    fn open_side_chat(&mut self, chat: &Id) {
        let page = Page::SideChat(chat.clone());
        if self.tab_of(&page).is_none() {
            self.tabs.push(Tab::SideChat(chat.clone()));
        }
        self.active = Some(page);
    }

    /// Shows a pull request. It gets a tab if it has none yet.
    pub fn open_pull_request(&mut self, target: Target) {
        let page = Page::PullRequest(target.reference.clone());
        if self.tab_of(&page).is_none() {
            self.tabs.push(Tab::PullRequest(target));
        }
        self.active = Some(page);
    }

    /// Keeps the tab of a file when the next one opens.
    pub fn keep(&mut self, path: &str) {
        for tab in &mut self.tabs {
            if let Tab::File { path: known, is_kept } = tab {
                *is_kept |= **known == *path;
            }
        }
    }

    pub fn can_split(&self) -> bool {
        self.active_group().is_some_and(|group| group.terminals.len() < MOST_IN_GROUP)
    }

    /// Adds a terminal behind the active one. Without room there, nothing happens.
    fn split(&mut self, terminal: Id, split: Split) -> bool {
        if !self.can_split() {
            return false;
        }
        let Some(active) = self.active_terminal().cloned() else { return false };
        let Some((_, group)) = self.group_of(&active) else { return false };
        let behind = group.terminals.iter().position(|known| *known == active).map_or(0, |place| place + 1);
        group.terminals.insert(behind, terminal.clone());
        group.split = split;
        self.active = Some(Page::Terminal(terminal));
        true
    }

    /// Whatever is next to a terminal that goes is active then.
    fn remove(&mut self, terminal: &str) {
        let Some((index, group)) = self.group_of(terminal) else { return };
        let place = group.terminals.iter().position(|known| &**known == terminal).unwrap_or(0);
        group.terminals.remove(place);
        let next = group.terminals.get(place).or(group.terminals.last()).cloned();
        match next {
            Some(next) if self.active_terminal().is_some_and(|active| &**active == terminal) => {
                self.active = Some(Page::Terminal(next));
            }
            Some(_) => {}
            None => self.remove_tab(index),
        }
    }

    /// Whatever is next to a tab that goes shows then.
    fn remove_tab(&mut self, index: usize) {
        let tab = self.tabs.remove(index);
        // The terminals of the tab may already be gone.
        if self.active.as_ref().is_some_and(|active| tab.has(active) || self.tab_of(active).is_none()) {
            self.active = self.tabs.get(index).or(self.tabs.last()).and_then(Tab::first);
        }
    }

    /// Takes the tab of a file, a side chat, a pull request or the explorer away. A side chat itself
    /// stays.
    pub fn close(&mut self, page: &Page) {
        if let Some(index) = self.tab_of(page).filter(|index| !matches!(self.tabs[*index], Tab::Terminals(_))) {
            self.remove_tab(index);
        }
    }
}

/// Where a terminal is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    /// Below the thread.
    Drawer,
    /// Next to the thread.
    Panel,
}

/// What a thread has open around it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Panels {
    pub is_drawer_open: bool,
    pub is_panel_open: bool,
    /// Whether the panel takes the place of the thread.
    pub is_maximized: bool,
    /// Whether the user closed the details card next to the thread.
    is_card_closed: bool,
    /// Whether the card lies over the thread, for lack of room next to it.
    is_card_raised: bool,
    drawer: Layout,
    panel: Layout,
    /// Those the server listed last.
    listed: FxHashSet<Id>,
    /// Those that were closed, but that the server may still list for a moment.
    closed: FxHashSet<Id>,
}

impl Panels {
    pub fn layout(&self, side: Side) -> &Layout {
        match side {
            Side::Drawer => &self.drawer,
            Side::Panel => &self.panel,
        }
    }

    pub fn layout_mut(&mut self, side: Side) -> &mut Layout {
        match side {
            Side::Drawer => &mut self.drawer,
            Side::Panel => &mut self.panel,
        }
    }

    pub fn is_open(&self, side: Side) -> bool {
        match side {
            Side::Drawer => self.is_drawer_open,
            Side::Panel => self.is_panel_open,
        }
    }

    /// Whether the details card shows. Next to the thread it does until the user closes it, and
    /// over the thread only once the user asks for it.
    pub fn shows_card(&self, has_room: bool) -> bool {
        if has_room { !self.is_card_closed } else { self.is_card_raised }
    }

    pub fn toggle_card(&mut self, has_room: bool) {
        if has_room {
            self.is_card_closed = !self.is_card_closed;
        } else {
            self.is_card_raised = !self.is_card_raised;
        }
    }

    /// Takes the card away if it lies over the thread. Returns whether it did.
    pub fn lower_card(&mut self) -> bool {
        mem::take(&mut self.is_card_raised)
    }

    /// A card that lies over the thread moves next to it as soon as there is room.
    pub fn settle_card(&mut self, has_room: bool) {
        if has_room && self.lower_card() {
            self.is_card_closed = false;
        }
    }

    pub fn side_of(&self, terminal: &str) -> Option<Side> {
        [Side::Drawer, Side::Panel].into_iter().find(|side| self.layout(*side).has(terminal))
    }

    /// The terminals that the user can see.
    pub fn shown(&self) -> impl Iterator<Item = &Id> {
        let sides = [Side::Drawer, Side::Panel].into_iter().filter(|side| self.is_open(*side));
        sides.filter_map(|side| self.layout(side).active_group()).flat_map(|group| &group.terminals)
    }

    /// The side chat that the user can see.
    pub fn shown_side_chat(&self) -> Option<&Id> {
        match self.panel.active()? {
            Page::SideChat(chat) if self.is_panel_open => Some(chat),
            _ => None,
        }
    }

    /// Opens the panel with a side chat in it.
    pub fn show_side_chat(&mut self, chat: &Id) {
        self.panel.open_side_chat(chat);
        self.open_panel();
    }

    fn free_id(&self) -> Id {
        let known = self.drawer.terminals().chain(self.panel.terminals()).chain(&self.listed).chain(&self.closed);
        free_id(known.map(|id| &**id))
    }

    /// Opens the drawer, with a terminal in it, or closes it.
    pub fn toggle_drawer(&mut self) {
        self.is_drawer_open = !self.is_drawer_open;
        if self.is_drawer_open && self.drawer.is_empty() {
            self.add(Side::Drawer);
        }
    }

    pub fn toggle_panel(&mut self) {
        if self.is_panel_open {
            self.is_panel_open = false;
        } else {
            self.open_panel();
        }
        self.is_maximized = false;
    }

    /// The card would only cover what opens next to it.
    pub fn open_panel(&mut self) {
        self.is_panel_open = true;
        self.is_card_raised = false;
    }

    /// Adds a terminal, and opens what it is in.
    pub fn add(&mut self, side: Side) -> Id {
        let terminal = self.free_id();
        self.layout_mut(side).add(terminal.clone());
        match side {
            Side::Drawer => self.is_drawer_open = true,
            Side::Panel => self.open_panel(),
        }
        terminal
    }

    /// Adds a terminal to the group that shows. `None` when that is full.
    pub fn split(&mut self, side: Side, split: Split) -> Option<Id> {
        let terminal = self.free_id();
        self.layout_mut(side).split(terminal.clone(), split).then_some(terminal)
    }

    /// Takes a terminal away. The drawer closes with its last one. The panel stays, because it has
    /// more to offer than terminals.
    pub fn close(&mut self, terminal: &Id) {
        self.forget(terminal);
        self.closed.insert(terminal.clone());
    }

    fn forget(&mut self, terminal: &str) {
        self.drawer.remove(terminal);
        self.panel.remove(terminal);
        self.is_drawer_open &= !self.drawer.is_empty();
    }

    /// Follows the server's list. Terminals from elsewhere go to the drawer. Returns those that are
    /// gone.
    pub fn follow(&mut self, listed: Vec<Id>) -> Vec<Id> {
        let listed: FxHashSet<Id> = listed.into_iter().collect();
        let before = mem::replace(&mut self.listed, listed);
        self.closed.retain(|terminal| self.listed.contains(terminal) || !before.contains(terminal));
        let is_new = |terminal: &&Id| self.side_of(terminal).is_none() && !self.closed.contains(*terminal);
        let mut new: Vec<Id> = self.listed.iter().filter(is_new).cloned().collect();
        new.sort_by(|one, other| (one.len(), one).cmp(&(other.len(), other)));
        for terminal in new {
            let active = self.drawer.active.clone();
            self.drawer.add(terminal);
            // It does not take the place of what the user looks at.
            self.drawer.active = active.or(self.drawer.active.take());
        }
        // Those that the server never listed have only just been opened.
        let gone: Vec<Id> = before.into_iter().filter(|terminal| !self.listed.contains(terminal)).collect();
        for terminal in &gone {
            self.forget(terminal);
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(layout: &Layout) -> Vec<Vec<&str>> {
        layout.groups().map(|group| group.terminals.iter().map(|id| &**id).collect()).collect()
    }

    fn ids(names: &[&str]) -> Vec<Id> {
        names.iter().map(|&name| name.into()).collect()
    }

    #[test]
    fn the_drawer_opens_with_a_terminal_and_closes_with_its_last_one() {
        let mut panels = Panels::default();
        panels.toggle_drawer();
        assert!(panels.is_drawer_open);
        assert_eq!(names(&panels.drawer), [["term-1"]]);
        panels.toggle_drawer();
        assert_eq!(panels.shown().count(), 0);
        panels.toggle_drawer();
        assert_eq!(names(&panels.drawer), [["term-1"]], "it is still there");
        panels.close(&"term-1".into());
        assert!(!panels.is_drawer_open && panels.drawer.is_empty());
    }

    #[test]
    fn the_panel_stays_without_terminals() {
        let mut panels = Panels::default();
        panels.toggle_panel();
        assert!(panels.is_panel_open && panels.panel.is_empty());
        let first = panels.add(Side::Panel);
        panels.add(Side::Panel);
        assert_eq!(names(&panels.panel), [["term-1"], ["term-2"]]);
        assert_eq!(panels.shown().map(|id| &**id).collect::<Vec<_>>(), ["term-2"]);
        panels.layout_mut(Side::Panel).activate(&Page::Terminal(first.clone()));
        panels.close(&"term-1".into());
        assert_eq!(panels.panel.active_terminal().map(|id| &**id), Some("term-2"));
        panels.close(&"term-2".into());
        assert!(panels.is_panel_open);
    }

    #[test]
    fn the_card_closes_next_to_the_thread_and_opens_over_it() {
        let mut panels = Panels::default();
        assert!(panels.shows_card(true) && !panels.shows_card(false));
        panels.toggle_card(false);
        assert!(panels.shows_card(false));
        assert!(panels.lower_card() && !panels.lower_card());
        assert!(panels.shows_card(true), "that is another choice");
        panels.toggle_card(true);
        assert!(!panels.shows_card(true));
        // What the user just opened stays when the window gets wider.
        panels.toggle_card(false);
        panels.settle_card(false);
        assert!(panels.shows_card(false) && !panels.shows_card(true));
        panels.settle_card(true);
        assert!(panels.shows_card(true) && !panels.shows_card(false));
        panels.toggle_card(false);
        panels.toggle_panel();
        assert!(!panels.shows_card(false), "the panel opened instead");
        panels.toggle_card(false);
        panels.show_side_chat(&"chat".into());
        assert!(!panels.shows_card(false), "and so does a side chat");
    }

    #[test]
    fn terminals_split_behind_the_active_one() {
        let mut panels = Panels::default();
        assert_eq!(panels.split(Side::Drawer, Split::Stacked), None, "there is nothing to split");
        let first = panels.add(Side::Drawer);
        panels.split(Side::Drawer, Split::SideBySide);
        panels.layout_mut(Side::Drawer).activate(&Page::Terminal(first.clone()));
        panels.split(Side::Drawer, Split::Stacked);
        panels.split(Side::Drawer, Split::Stacked);
        assert_eq!(names(&panels.drawer), [["term-1", "term-3", "term-4", "term-2"]]);
        assert_eq!(panels.drawer.active_group().unwrap().split, Split::Stacked);
        assert!(!panels.drawer.can_split());
        assert_eq!(panels.split(Side::Drawer, Split::Stacked), None);
        panels.close(&"term-4".into());
        assert_eq!(panels.drawer.active_terminal().map(|id| &**id), Some("term-2"));
        panels.layout_mut(Side::Drawer).step(true);
        assert_eq!(panels.drawer.active_terminal().map(|id| &**id), Some("term-1"));
        panels.layout_mut(Side::Drawer).step(false);
        assert_eq!(panels.drawer.active_terminal().map(|id| &**id), Some("term-2"));
    }

    #[test]
    fn terminals_from_elsewhere_go_to_the_drawer() {
        let mut panels = Panels::default();
        let mine = panels.add(Side::Panel);
        assert!(panels.follow(ids(&["term-10", "term-2"])).is_empty(), "the own one is not listed yet");
        assert_eq!(names(&panels.drawer), [["term-2"], ["term-10"]]);
        assert!(!panels.is_drawer_open, "nobody asked for it");
        assert_eq!(panels.drawer.active_terminal().map(|id| &**id), Some("term-2"));
        panels.follow(ids(&["term-1", "term-2", "term-10"]));
        assert_eq!(names(&panels.panel), [["term-1"]]);
        assert_eq!(panels.follow(ids(&["term-2", "term-10"])), [mine]);
        assert!(panels.panel.is_empty());
    }

    #[test]
    fn side_chats_are_tabs_among_the_others() {
        let mut panels = Panels::default();
        let terminal = panels.add(Side::Panel);
        for chat in ["chat", "other", "chat"] {
            panels.show_side_chat(&chat.into());
        }
        assert_eq!(files(&panels.panel), ["terminals", "chat", "other"]);
        assert_eq!((panels.shown().count(), panels.shown_side_chat().map(|id| &**id)), (0, Some("chat")));
        assert_eq!(panels.split(Side::Panel, Split::Stacked), None, "there is no terminal to split");
        // The server's terminals have nothing to do with them.
        panels.follow(ids(&["term-1"]));
        assert_eq!(panels.follow(Vec::new()), [terminal]);
        panels.panel.close(&Page::SideChat("chat".into()));
        assert_eq!(panels.shown_side_chat().map(|id| &**id), Some("other"));
        panels.toggle_panel();
        assert_eq!(panels.shown_side_chat(), None);
        assert_eq!(panels.panel.side_chats().count(), 1);
    }

    #[test]
    fn closed_terminals_do_not_come_back() {
        let mut panels = Panels::default();
        panels.toggle_drawer();
        panels.follow(ids(&["term-1"]));
        panels.close(&"term-1".into());
        panels.follow(ids(&["term-1", "term-2"]));
        assert_eq!(names(&panels.drawer), [["term-2"]]);
        assert_eq!(&*panels.add(Side::Drawer), "term-3", "the first one is still on its way out");
        panels.follow(ids(&["term-2", "term-3"]));
        assert_eq!(&*panels.add(Side::Drawer), "term-1");
    }

    /// The files with a tab. Those that are not kept have a question mark.
    fn files(layout: &Layout) -> Vec<String> {
        let name = |tab: &Tab| match tab {
            Tab::Terminals(_) => "terminals".to_owned(),
            Tab::Explorer => "explorer".to_owned(),
            Tab::File { path, is_kept } => format!("{path}{}", if *is_kept { "" } else { "?" }),
            Tab::SideChat(chat) => chat.to_string(),
            Tab::PullRequest(target) => format!("#{}", target.reference.number),
        };
        layout.tabs().iter().map(name).collect()
    }

    fn file(path: &str) -> Page {
        Page::File(path.into())
    }

    #[test]
    fn a_file_takes_the_place_of_the_one_before_unless_that_is_kept() {
        let mut layout = Layout::default();
        layout.open_explorer();
        layout.open_explorer();
        assert_eq!(files(&layout), ["explorer"]);
        layout.open_file(&"a".into(), false);
        assert_eq!(files(&layout), ["a?"], "the explorer is next to it now");
        layout.open_file(&"b".into(), false);
        assert_eq!(files(&layout), ["b?"]);
        layout.open_file(&"b".into(), true);
        layout.open_file(&"c".into(), false);
        layout.open_file(&"d".into(), true);
        assert_eq!(files(&layout), ["b", "c?", "d"]);
        layout.open_file(&"b".into(), false);
        assert_eq!((files(&layout), layout.active()), (vec!["b".into(), "c?".into(), "d".into()], Some(&file("b"))));
        layout.open_file(&"e".into(), false);
        assert_eq!(files(&layout), ["b", "e?", "d"]);
    }

    #[test]
    fn files_and_terminals_share_the_panel() {
        let mut panels = Panels::default();
        let terminal = Page::Terminal(panels.add(Side::Panel));
        let layout = panels.layout_mut(Side::Panel);
        layout.open_file(&"a".into(), true);
        assert!(!layout.can_split() && layout.active_group().is_none());
        layout.step(true);
        assert_eq!(layout.active(), Some(&file("a")), "there is no next terminal");
        layout.close(&terminal);
        assert_eq!(files(layout), ["terminals", "a"], "terminals end in another way");
        layout.open_file(&"b".into(), true);
        layout.close(&file("a"));
        assert_eq!(layout.active(), Some(&file("b")), "what shows stays");
        layout.close(&file("b"));
        assert_eq!(layout.active(), Some(&terminal));
        layout.open_file(&"a".into(), true);
        layout.activate(&terminal);
        assert_eq!(panels.shown().count(), 1);
        panels.close(&"term-1".into());
        assert_eq!(panels.layout(Side::Panel).active(), Some(&file("a")));
        panels.layout_mut(Side::Panel).close(&file("a"));
        assert!(panels.layout(Side::Panel).is_empty() && panels.layout(Side::Panel).active().is_none());
        assert!(panels.is_panel_open);
    }

    fn pull_request(number: u64) -> Target {
        let reference = Reference { project_id: "p".into(), host: None, repository: "o/r".into(), number };
        Target { reference: Arc::new(reference), url: None }
    }

    #[test]
    fn a_pull_request_has_one_tab_among_the_others() {
        let mut panels = Panels::default();
        let terminal = Page::Terminal(panels.add(Side::Panel));
        let layout = panels.layout_mut(Side::Panel);
        for number in [1, 2, 1] {
            layout.open_pull_request(pull_request(number));
        }
        assert_eq!(files(layout), ["terminals", "#1", "#2"]);
        assert_eq!(layout.active_pull_request(), Some(&pull_request(1)));
        assert_eq!(panels.shown().count(), 0, "the pull request covers the terminal");
        let layout = panels.layout_mut(Side::Panel);
        layout.close(&Page::PullRequest(pull_request(1).reference));
        assert_eq!(layout.active_pull_request(), Some(&pull_request(2)), "what is next to it");
        layout.close(&Page::PullRequest(pull_request(2).reference));
        assert_eq!((layout.active(), layout.active_pull_request()), (Some(&terminal), None));
    }
}
