//! How a thread arranges its terminals, in the drawer below it and in the panel next to it, and its
//! web pages, which only the panel can show.

use std::{mem, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};

use super::free_id;
use crate::{browser, model::Id};

/// More don't fit next to each other.
pub const MOST_IN_GROUP: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Split {
    #[default]
    SideBySide,
    Stacked,
}

/// What shows at the same time: one or more terminals, or a page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub items: Vec<Id>,
    pub split: Split,
    /// Whether its only item is a web page.
    pub is_page: bool,
}

/// Groups of terminals, and pages, of which one shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    groups: Vec<Group>,
    /// The item that was used last. Without one, there are no groups.
    active: Option<Id>,
}

impl Layout {
    pub fn groups(&self) -> &[Group] {
        &self.groups
    }

    pub fn active(&self) -> Option<&Id> {
        self.active.as_ref()
    }

    pub fn active_group(&self) -> Option<&Group> {
        self.groups.get(self.group_of(self.active.as_ref()?)?)
    }

    pub fn is_empty(&self) -> bool {
        self.groups.is_empty()
    }

    pub fn terminals(&self) -> impl Iterator<Item = &Id> {
        self.groups.iter().filter(|group| !group.is_page).flat_map(|group| &group.items)
    }

    fn pages(&self) -> impl Iterator<Item = &Id> {
        self.groups.iter().filter(|group| group.is_page).flat_map(|group| &group.items)
    }

    pub fn has(&self, item: &str) -> bool {
        self.group_of(item).is_some()
    }

    pub fn is_page(&self, item: &str) -> bool {
        self.pages().any(|page| &**page == item)
    }

    fn group_of(&self, item: &str) -> Option<usize> {
        self.groups.iter().position(|group| group.items.iter().any(|known| &**known == item))
    }

    pub fn activate(&mut self, item: &Id) {
        if self.has(item) {
            self.active = Some(item.clone());
        }
    }

    /// Goes to the next terminal or the one before, and from the last one to the first.
    pub fn step(&mut self, is_forward: bool) {
        let all: Vec<&Id> = self.terminals().collect();
        let Some(index) = all.iter().position(|known| Some(*known) == self.active.as_ref()) else { return };
        let step = if is_forward { 1 } else { all.len() - 1 };
        self.active = Some(all[(index + step) % all.len()].clone());
    }

    /// Adds something with a group of its own, and shows it.
    fn add(&mut self, item: Id, is_page: bool) {
        self.groups.push(Group { items: vec![item.clone()], split: Split::default(), is_page });
        self.active = Some(item);
    }

    /// Adds something that does not take the place of what the user looks at.
    fn add_behind(&mut self, item: Id, is_page: bool) {
        let active = self.active.clone();
        self.add(item, is_page);
        self.active = active.or(self.active.take());
    }

    pub fn can_split(&self) -> bool {
        self.active_group().is_some_and(|group| !group.is_page && group.items.len() < MOST_IN_GROUP)
    }

    /// Adds a terminal behind the active one. Without room there, nothing happens.
    fn split(&mut self, terminal: Id, split: Split) -> bool {
        if !self.can_split() {
            return false;
        }
        let Some(active) = self.active.replace(terminal.clone()) else { return false };
        let Some(index) = self.group_of(&active) else { return false };
        let group = &mut self.groups[index];
        let behind = group.items.iter().position(|known| *known == active).map_or(0, |place| place + 1);
        group.items.insert(behind, terminal);
        group.split = split;
        true
    }

    /// Whatever is next to something that goes is active then.
    fn remove(&mut self, item: &str) {
        let Some(index) = self.group_of(item) else { return };
        let group = &mut self.groups[index];
        let place = group.items.iter().position(|known| &**known == item).unwrap_or(0);
        group.items.remove(place);
        let mut next = group.items.get(place).or(group.items.last()).cloned();
        if group.items.is_empty() {
            self.groups.remove(index);
            let neighbor = self.groups.get(index).or(self.groups.last());
            next = neighbor.and_then(|group| group.items.first()).cloned();
        }
        if self.active.as_deref() == Some(item) {
            self.active = next;
        }
    }
}

/// What the server lists of a thread, as far as this app has to know.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Listed {
    last: FxHashSet<Id>,
    /// Those that were closed, but that the server may still list for a moment.
    closed: FxHashSet<Id>,
}

impl Listed {
    /// Returns those that are gone. Those that the server never listed have only just been opened.
    fn follow(&mut self, listed: FxHashSet<Id>) -> Vec<Id> {
        let before = mem::replace(&mut self.last, listed);
        self.closed.retain(|item| self.last.contains(item) || !before.contains(item));
        before.into_iter().filter(|item| !self.last.contains(item)).collect()
    }
}

/// Where something is.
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
    drawer: Layout,
    panel: Layout,
    terminals: Listed,
    /// `None` until the server has listed them once.
    pages: Option<Listed>,
    /// The pages that opened others.
    openers: FxHashMap<Id, Id>,
    /// What was last shown because someone wanted it. Each wish counts once.
    revealed: FxHashMap<Id, Arc<str>>,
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

    pub fn side_of(&self, item: &str) -> Option<Side> {
        [Side::Drawer, Side::Panel].into_iter().find(|side| self.layout(*side).has(item))
    }

    /// The terminals that the user can see.
    pub fn shown(&self) -> impl Iterator<Item = &Id> {
        let sides = [Side::Drawer, Side::Panel].into_iter().filter(|side| self.is_open(*side));
        let groups = sides.filter_map(|side| self.layout(side).active_group());
        groups.filter(|group| !group.is_page).flat_map(|group| &group.items)
    }

    /// The page that the user can see.
    pub fn shown_page(&self) -> Option<&Id> {
        self.panel.active_group().filter(|group| self.is_panel_open && group.is_page)?.items.first()
    }

    fn free_id(&self) -> Id {
        let Listed { last, closed } = &self.terminals;
        let known = self.drawer.terminals().chain(self.panel.terminals()).chain(last).chain(closed);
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
        self.is_panel_open = !self.is_panel_open;
        self.is_maximized = false;
    }

    /// Adds a terminal, and opens what it is in.
    pub fn add(&mut self, side: Side) -> Id {
        let terminal = self.free_id();
        self.layout_mut(side).add(terminal.clone(), false);
        match side {
            Side::Drawer => self.is_drawer_open = true,
            Side::Panel => self.is_panel_open = true,
        }
        terminal
    }

    /// Adds a terminal to the group that shows. `None` when that is full.
    pub fn split(&mut self, side: Side, split: Split) -> Option<Id> {
        let terminal = self.free_id();
        self.layout_mut(side).split(terminal.clone(), split).then_some(terminal)
    }

    /// Shows a page in the panel, which has a tab for it from now on.
    pub fn open_page(&mut self, page: &Id) {
        self.is_panel_open = true;
        if self.panel.has(page) {
            self.panel.activate(page);
        } else {
            self.panel.add(page.clone(), true);
        }
    }

    /// Takes a terminal or a page away. The drawer closes with its last one. The panel stays,
    /// because it has more to offer than what was in it.
    pub fn close(&mut self, item: &Id) {
        let listed = if self.panel.is_page(item) { self.pages.get_or_insert_default() } else { &mut self.terminals };
        listed.closed.insert(item.clone());
        self.forget(item);
    }

    fn forget(&mut self, item: &str) {
        let is_shown_page = self.panel.is_page(item) && self.panel.active.as_deref() == Some(item);
        self.drawer.remove(item);
        self.panel.remove(item);
        self.is_drawer_open &= !self.drawer.is_empty();
        let opener = self.openers.remove(item);
        if is_shown_page {
            // Pages lead back to where the user came from, or at least to another page.
            let is_page = |next: &Id| self.panel.is_page(next);
            let opener = opener.filter(is_page).or_else(|| self.panel.active.clone().filter(is_page));
            if let Some(next) = opener.or_else(|| self.panel.pages().next().cloned()) {
                self.panel.active = Some(next);
            }
        }
    }

    /// Follows the server's list. Terminals from elsewhere go to the drawer. Returns those that are
    /// gone.
    pub fn follow(&mut self, listed: Vec<Id>) -> Vec<Id> {
        let gone = self.terminals.follow(listed.into_iter().collect());
        let Listed { last, closed } = &self.terminals;
        let is_new = |terminal: &&Id| self.side_of(terminal).is_none() && !closed.contains(*terminal);
        let mut new: Vec<Id> = last.iter().filter(is_new).cloned().collect();
        new.sort_by(|one, other| (one.len(), one).cmp(&(other.len(), other)));
        for terminal in new {
            self.drawer.add_behind(terminal, false);
        }
        for terminal in &gone {
            self.forget(terminal);
        }
        gone
    }

    /// Follows the server's list of pages. Those that were opened elsewhere get a tab, too, unless
    /// only an agent needs them. Returns those that are gone.
    pub fn follow_pages(&mut self, tabs: &[browser::Tab]) -> Vec<Id> {
        let is_first = self.pages.is_none();
        let listed = self.pages.get_or_insert_default();
        let gone = listed.follow(tabs.iter().map(|tab| tab.id.clone()).collect());
        let closed = listed.closed.clone();
        for tab in tabs.iter().filter(|tab| !closed.contains(&tab.id)) {
            if let Some(opener) = &tab.opener {
                self.openers.insert(tab.id.clone(), opener.clone());
            }
            if !tab.is_hidden() && !self.panel.has(&tab.id) {
                self.panel.add_behind(tab.id.clone(), true);
            }
            let Some(wish) = &tab.wants_reveal else { continue };
            let is_new = self.revealed.insert(tab.id.clone(), wish.id.clone()).as_ref() != Some(&wish.id);
            // What someone wanted before this app came is over.
            if is_new && wish.is_forced && !is_first {
                self.open_page(&tab.id);
            }
        }
        for page in &gone {
            self.forget(page);
            self.revealed.remove(page);
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(layout: &Layout) -> Vec<Vec<&str>> {
        layout.groups().iter().map(|group| group.items.iter().map(|id| &**id).collect()).collect()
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
        panels.layout_mut(Side::Panel).activate(&first);
        panels.close(&"term-1".into());
        assert_eq!(panels.panel.active().map(|id| &**id), Some("term-2"));
        panels.close(&"term-2".into());
        assert!(panels.is_panel_open);
    }

    #[test]
    fn terminals_split_behind_the_active_one() {
        let mut panels = Panels::default();
        assert_eq!(panels.split(Side::Drawer, Split::Stacked), None, "there is nothing to split");
        let first = panels.add(Side::Drawer);
        panels.split(Side::Drawer, Split::SideBySide);
        panels.layout_mut(Side::Drawer).activate(&first);
        panels.split(Side::Drawer, Split::Stacked);
        panels.split(Side::Drawer, Split::Stacked);
        assert_eq!(names(&panels.drawer), [["term-1", "term-3", "term-4", "term-2"]]);
        assert_eq!(panels.drawer.groups()[0].split, Split::Stacked);
        assert!(!panels.drawer.can_split());
        assert_eq!(panels.split(Side::Drawer, Split::Stacked), None);
        panels.close(&"term-4".into());
        assert_eq!(panels.drawer.active().map(|id| &**id), Some("term-2"));
        panels.layout_mut(Side::Drawer).step(true);
        assert_eq!(panels.drawer.active().map(|id| &**id), Some("term-1"));
        panels.layout_mut(Side::Drawer).step(false);
        assert_eq!(panels.drawer.active().map(|id| &**id), Some("term-2"));
    }

    #[test]
    fn terminals_from_elsewhere_go_to_the_drawer() {
        let mut panels = Panels::default();
        let mine = panels.add(Side::Panel);
        assert!(panels.follow(ids(&["term-10", "term-2"])).is_empty(), "the own one is not listed yet");
        assert_eq!(names(&panels.drawer), [["term-2"], ["term-10"]]);
        assert!(!panels.is_drawer_open, "nobody asked for it");
        assert_eq!(panels.drawer.active().map(|id| &**id), Some("term-2"));
        panels.follow(ids(&["term-1", "term-2", "term-10"]));
        assert_eq!(names(&panels.panel), [["term-1"]]);
        assert_eq!(panels.follow(ids(&["term-2", "term-10"])), [mine]);
        assert!(panels.panel.is_empty());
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

    fn page(id: &str, more: &str) -> browser::Tab {
        let raw = format!(r#"{{"tabId":"{id}","navStatus":{{"_tag":"Idle"}},"runtime":"server"{more}}}"#);
        serde_json::from_str(&raw).unwrap()
    }

    fn active(panels: &Panels) -> Option<&str> {
        panels.panel.active().map(|id| &**id)
    }

    #[test]
    fn pages_share_the_panel_with_terminals() {
        let mut panels = Panels::default();
        panels.add(Side::Panel);
        panels.open_page(&"tab_1".into());
        assert_eq!(names(&panels.panel), [["term-1"], ["tab_1"]]);
        assert_eq!((panels.shown().count(), panels.shown_page().map(|id| &**id)), (0, Some("tab_1")));
        assert!(!panels.panel.can_split(), "only terminals can");
        assert_eq!(panels.split(Side::Panel, Split::Stacked), None);
        assert_eq!(&*panels.add(Side::Panel), "term-2");
        assert!(panels.follow(ids(&["term-1", "term-2"])).is_empty());
        assert!(panels.panel.has("tab_1"), "the list of terminals says nothing about pages");
        panels.open_page(&"tab_1".into());
        assert_eq!(names(&panels.panel).len(), 3, "it has its tab already");
        panels.toggle_panel();
        assert_eq!(panels.shown_page(), None);
    }

    #[test]
    fn pages_from_elsewhere_only_show_when_someone_wants_it() {
        let mut panels = Panels::default();
        let wish = r#","revealRequest":{"id":"1","force":true}"#;
        panels.follow_pages(&[page("old", wish), page("agent", r#","reveal":false"#)]);
        assert_eq!(names(&panels.panel), [["old"]]);
        assert!(!panels.is_panel_open, "that wish is from before");
        panels.follow_pages(&[page("old", wish), page("new", "")]);
        assert_eq!((names(&panels.panel).len(), active(&panels)), (2, Some("old")));
        let new = page("new", r#","revealRequest":{"id":"2","force":true}"#);
        panels.follow_pages(&[page("old", wish), new.clone()]);
        assert_eq!((panels.is_panel_open, active(&panels)), (true, Some("new")));
        panels.toggle_panel();
        panels.follow_pages(&[page("old", wish), new]);
        assert!(!panels.is_panel_open, "each wish counts once");
        assert_eq!(panels.follow_pages(&[page("new", "")]), ids(&["old"]));
    }

    #[test]
    fn closed_pages_lead_back_to_the_one_that_opened_them() {
        let mut panels = Panels::default();
        let tabs = [page("a", ""), page("b", ""), page("c", ""), page("d", r#","openerTabId":"a""#)];
        panels.follow_pages(&tabs);
        panels.open_page(&"d".into());
        panels.add(Side::Panel);
        panels.open_page(&"d".into());
        panels.close(&"d".into());
        assert_eq!(active(&panels), Some("a"));
        panels.follow_pages(&tabs);
        assert!(!panels.panel.has("d"), "the server does not know yet");
        panels.open_page(&"c".into());
        panels.follow_pages(&tabs[..2]);
        assert_eq!(active(&panels), Some("a"), "rather than the terminal next to it");
        panels.close(&"a".into());
        panels.close(&"b".into());
        assert_eq!(active(&panels), Some("term-1"));
    }
}
