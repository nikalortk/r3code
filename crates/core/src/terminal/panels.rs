//! How a thread arranges its terminals: in the drawer below it, and in the panel next to it.

use std::mem;

use rustc_hash::FxHashSet;

use super::free_id;
use crate::model::Id;

/// More don't fit next to each other.
pub const MOST_IN_GROUP: usize = 4;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Split {
    #[default]
    SideBySide,
    Stacked,
}

/// Terminals that show at the same time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub terminals: Vec<Id>,
    pub split: Split,
}

/// Groups of terminals, of which one shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    groups: Vec<Group>,
    /// The terminal that was used last. Without one, there are no groups.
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
        self.groups.iter().flat_map(|group| &group.terminals)
    }

    pub fn has(&self, terminal: &str) -> bool {
        self.terminals().any(|known| &**known == terminal)
    }

    fn group_of(&self, terminal: &str) -> Option<usize> {
        self.groups.iter().position(|group| group.terminals.iter().any(|known| &**known == terminal))
    }

    pub fn activate(&mut self, terminal: &Id) {
        if self.has(terminal) {
            self.active = Some(terminal.clone());
        }
    }

    /// Goes to the next terminal or the one before, and from the last one to the first.
    pub fn step(&mut self, is_forward: bool) {
        let all: Vec<&Id> = self.terminals().collect();
        let Some(index) = all.iter().position(|known| Some(*known) == self.active.as_ref()) else { return };
        let step = if is_forward { 1 } else { all.len() - 1 };
        self.active = Some(all[(index + step) % all.len()].clone());
    }

    /// Adds a terminal with a group of its own, and shows it.
    fn add(&mut self, terminal: Id) {
        self.groups.push(Group { terminals: vec![terminal.clone()], split: Split::default() });
        self.active = Some(terminal);
    }

    pub fn can_split(&self) -> bool {
        self.active_group().is_some_and(|group| group.terminals.len() < MOST_IN_GROUP)
    }

    /// Adds a terminal behind the active one. Without room there, nothing happens.
    fn split(&mut self, terminal: Id, split: Split) -> bool {
        if !self.can_split() {
            return false;
        }
        let Some(active) = self.active.replace(terminal.clone()) else { return false };
        let Some(index) = self.group_of(&active) else { return false };
        let group = &mut self.groups[index];
        let behind = group.terminals.iter().position(|known| *known == active).map_or(0, |place| place + 1);
        group.terminals.insert(behind, terminal);
        group.split = split;
        true
    }

    /// Whatever is next to a terminal that goes is active then.
    fn remove(&mut self, terminal: &str) {
        let Some(index) = self.group_of(terminal) else { return };
        let group = &mut self.groups[index];
        let place = group.terminals.iter().position(|known| &**known == terminal).unwrap_or(0);
        group.terminals.remove(place);
        let mut next = group.terminals.get(place).or(group.terminals.last()).cloned();
        if group.terminals.is_empty() {
            self.groups.remove(index);
            let neighbor = self.groups.get(index).or(self.groups.last());
            next = neighbor.and_then(|group| group.terminals.first()).cloned();
        }
        if self.active.as_deref() == Some(terminal) {
            self.active = next;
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

    pub fn side_of(&self, terminal: &str) -> Option<Side> {
        [Side::Drawer, Side::Panel].into_iter().find(|side| self.layout(*side).has(terminal))
    }

    /// The terminals that the user can see.
    pub fn shown(&self) -> impl Iterator<Item = &Id> {
        let sides = [Side::Drawer, Side::Panel].into_iter().filter(|side| self.is_open(*side));
        sides.filter_map(|side| self.layout(side).active_group()).flat_map(|group| &group.terminals)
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
        self.is_panel_open = !self.is_panel_open;
        self.is_maximized = false;
    }

    /// Adds a terminal, and opens what it is in.
    pub fn add(&mut self, side: Side) -> Id {
        let terminal = self.free_id();
        self.layout_mut(side).add(terminal.clone());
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
        layout.groups().iter().map(|group| group.terminals.iter().map(|id| &**id).collect()).collect()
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
}
