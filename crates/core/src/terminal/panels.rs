//! How a thread arranges its terminals, in the drawer below it and in the panel next to it, and its
//! side chats, which are only in the panel.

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

/// What is in a group. A terminal's id can't be mistaken for a side chat's.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Terminals,
    /// It is always alone.
    SideChat,
}

/// Terminals that show at the same time, or a side chat.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub kind: Kind,
    pub members: Vec<Id>,
    pub split: Split,
}

/// Groups, of which one shows.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Layout {
    groups: Vec<Group>,
    /// What was used last. Without it, there are no groups.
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

    fn of_kind(&self, kind: Kind) -> impl Iterator<Item = &Id> {
        self.groups.iter().filter(move |group| group.kind == kind).flat_map(|group| &group.members)
    }

    pub fn terminals(&self) -> impl Iterator<Item = &Id> {
        self.of_kind(Kind::Terminals)
    }

    pub fn has(&self, member: &str) -> bool {
        self.group_of(member).is_some()
    }

    fn group_of(&self, member: &str) -> Option<usize> {
        self.groups.iter().position(|group| group.members.iter().any(|known| &**known == member))
    }

    pub fn kind_of(&self, member: &str) -> Option<Kind> {
        Some(self.groups[self.group_of(member)?].kind)
    }

    pub fn activate(&mut self, member: &Id) {
        if self.has(member) {
            self.active = Some(member.clone());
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
    fn add(&mut self, kind: Kind, member: Id) {
        self.groups.push(Group { kind, members: vec![member.clone()], split: Split::default() });
        self.active = Some(member);
    }

    pub fn can_split(&self) -> bool {
        self.active_group().is_some_and(|group| group.kind == Kind::Terminals && group.members.len() < MOST_IN_GROUP)
    }

    /// Adds a terminal behind the active one. Without room there, nothing happens.
    fn split(&mut self, terminal: Id, split: Split) -> bool {
        if !self.can_split() {
            return false;
        }
        let Some(active) = self.active.replace(terminal.clone()) else { return false };
        let Some(index) = self.group_of(&active) else { return false };
        let group = &mut self.groups[index];
        let behind = group.members.iter().position(|known| *known == active).map_or(0, |place| place + 1);
        group.members.insert(behind, terminal);
        group.split = split;
        true
    }

    /// Whatever is next to something that goes is active then.
    fn remove(&mut self, member: &str) {
        let Some(index) = self.group_of(member) else { return };
        let group = &mut self.groups[index];
        let place = group.members.iter().position(|known| &**known == member).unwrap_or(0);
        group.members.remove(place);
        let mut next = group.members.get(place).or(group.members.last()).cloned();
        if group.members.is_empty() {
            self.groups.remove(index);
            let neighbor = self.groups.get(index).or(self.groups.last());
            next = neighbor.and_then(|group| group.members.first()).cloned();
        }
        if self.active.as_deref() == Some(member) {
            self.active = next;
        }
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

    pub fn side_of(&self, member: &str) -> Option<Side> {
        [Side::Drawer, Side::Panel].into_iter().find(|side| self.layout(*side).has(member))
    }

    fn shown_of(&self, kind: Kind) -> impl Iterator<Item = &Id> {
        let sides = [Side::Drawer, Side::Panel].into_iter().filter(|side| self.is_open(*side));
        let groups = sides.filter_map(|side| self.layout(side).active_group());
        groups.filter(move |group| group.kind == kind).flat_map(|group| &group.members)
    }

    /// The terminals that the user can see.
    pub fn shown(&self) -> impl Iterator<Item = &Id> {
        self.shown_of(Kind::Terminals)
    }

    /// The side chat that the user can see.
    pub fn shown_side_chat(&self) -> Option<&Id> {
        self.shown_of(Kind::SideChat).next()
    }

    pub fn side_chats(&self) -> impl Iterator<Item = &Id> {
        self.panel.of_kind(Kind::SideChat)
    }

    /// Opens the panel with a side chat in it.
    pub fn show_side_chat(&mut self, side_chat: &Id) {
        if !self.panel.has(side_chat) {
            self.panel.add(Kind::SideChat, side_chat.clone());
        }
        self.panel.activate(side_chat);
        self.is_panel_open = true;
    }

    /// Takes a side chat's tab away. The chat itself stays.
    pub fn close_side_chat(&mut self, side_chat: &str) {
        self.panel.remove(side_chat);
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
        self.layout_mut(side).add(Kind::Terminals, terminal.clone());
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
            self.drawer.add(Kind::Terminals, terminal);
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
        layout.groups().iter().map(|group| group.members.iter().map(|id| &**id).collect()).collect()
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
    fn side_chats_are_tabs_among_the_terminals() {
        let mut panels = Panels::default();
        let terminal = panels.add(Side::Panel);
        panels.show_side_chat(&"chat".into());
        panels.show_side_chat(&"other".into());
        panels.show_side_chat(&"chat".into());
        assert_eq!(names(&panels.panel), [["term-1"], ["chat"], ["other"]]);
        assert_eq!((panels.shown().count(), panels.shown_side_chat().map(|id| &**id)), (0, Some("chat")));
        assert_eq!(panels.panel.kind_of("chat"), Some(Kind::SideChat));
        assert_eq!(panels.split(Side::Panel, Split::Stacked), None, "there is no terminal to split");
        // The server's terminals have nothing to do with them.
        panels.follow(ids(&["term-1"]));
        assert_eq!(panels.follow(Vec::new()), [terminal]);
        assert_eq!(names(&panels.panel), [["chat"], ["other"]]);
        panels.close_side_chat("chat");
        assert_eq!(panels.shown_side_chat().map(|id| &**id), Some("other"));
        panels.toggle_panel();
        assert_eq!(panels.shown_side_chat(), None);
        assert_eq!(panels.side_chats().count(), 1);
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
