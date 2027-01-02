//! Choosing who is asked for a review, and which labels there are. What was chosen is sent once
//! the list closes.

use std::{collections::BTreeMap, sync::Arc, time::Duration};

use gpui::{
    AnyElement, Bounds, Context, Div, InteractiveElement, IntoElement, KeyDownEvent, MouseButton, ParentElement,
    Pixels, Point, SharedString, StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px,
};
use r3code_core::pull_request::{
    Part,
    change::{Asked, Kind, MOST_AT_ONCE},
    model::{Candidates, LabelCandidate, ReviewerCandidate, ReviewerKind},
};

use super::{
    Popup, PullRequestView,
    fields::Field,
    parts::{self, AVATAR},
};
use crate::{
    assets::{Icon, icon},
    editor::EDGE,
    theme::{fade, theme},
    ui,
};

const WIDTH: f32 = 288.;
const HIGHEST: f32 = 288.;
/// How long the user has to stop typing before the host is asked.
const PAUSE: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choosing {
    Reviewers,
    Labels,
}

/// Something in the list.
#[derive(Clone, Debug, PartialEq)]
enum Candidate {
    Person(ReviewerCandidate),
    Label(LabelCandidate),
}

impl Candidate {
    /// Tells it from all others.
    fn key(&self) -> Arc<str> {
        match self {
            Self::Person(person) => format!("{}:{}", person.kind.as_str(), person.id).into(),
            Self::Label(label) => label.label.name.clone(),
        }
    }

    /// Whether the host has it chosen already.
    fn is_set(&self) -> bool {
        match self {
            Self::Person(person) => person.is_requested,
            Self::Label(label) => label.is_applied,
        }
    }

    fn matches(&self, query: &str) -> bool {
        let has = |text: &str| text.to_lowercase().contains(query);
        match self {
            Self::Person(person) => has(&person.actor.login) || person.actor.name.as_deref().is_some_and(has),
            Self::Label(label) => has(&label.label.name) || label.label.description.as_deref().is_some_and(has),
        }
    }
}

/// Whom the host found, and whether there are more, or why it could not look.
type Found = Result<(Vec<Candidate>, bool), SharedString>;

pub struct Picker {
    choosing: Choosing,
    at: Point<Pixels>,
    /// What the host listed first.
    listed: Option<Vec<Candidate>>,
    /// Whether the host has more than it listed.
    is_truncated: bool,
    /// What the host found last, for which query.
    found: Option<(Arc<str>, Found)>,
    failure: Option<SharedString>,
    query: Arc<str>,
    wait: Option<Task<()>>,
    /// What the user chose differently from the host, in an order that stays.
    changed: BTreeMap<Arc<str>, (Candidate, bool)>,
    /// The row that the keys are on.
    active: usize,
}

impl Picker {
    fn is_chosen(&self, candidate: &Candidate) -> bool {
        self.changed.get(&candidate.key()).map_or(candidate.is_set(), |(_, is_chosen)| *is_chosen)
    }

    fn toggle(&mut self, candidate: &Candidate) {
        let (key, is_chosen) = (candidate.key(), !self.is_chosen(candidate));
        if is_chosen == candidate.is_set() {
            self.changed.remove(&key);
        } else {
            self.changed.insert(key, (candidate.clone(), is_chosen));
        }
    }

    /// The rows that match what was typed. Whom the host found stays, because it knows more, such
    /// as people's addresses.
    fn shown(&self) -> Vec<Candidate> {
        let query = self.query.trim().to_lowercase();
        let mut shown: Vec<Candidate> =
            self.listed.iter().flatten().filter(|candidate| candidate.matches(&query)).cloned().collect();
        if let Some((found_for, Ok((found, _)))) = &self.found
            && **found_for == *self.query.trim()
        {
            let known: Vec<Arc<str>> = shown.iter().map(Candidate::key).collect();
            shown.extend(found.iter().filter(|candidate| !known.contains(&candidate.key())).cloned());
        }
        shown
    }

    /// Whether the host still has to say who matches.
    fn is_searching(&self, can_search: bool) -> bool {
        let query = self.query.trim();
        let is_answered = self.found.as_ref().is_some_and(|(found_for, _)| **found_for == *query);
        can_search && self.is_truncated && !query.is_empty() && !is_answered
    }

    /// Why someone may be missing.
    fn note(&self, can_search: bool) -> Option<String> {
        if !self.is_truncated {
            return None;
        }
        if self.choosing == Choosing::Labels {
            return Some("This repository has more labels than are listed here. Apply the rest on the host.".into());
        }
        if !can_search {
            let text =
                "This repository has more people with access than are listed here. Ask for the rest on the host.";
            return Some(text.into());
        }
        if self.query.trim().is_empty() {
            let text = "This repository has more people with access than are listed here. Search to find them.";
            return Some(text.into());
        }
        match &self.found {
            Some((found_for, result)) if **found_for == *self.query.trim() => match result {
                Ok((_, true)) => {
                    Some("More people match than the host returned. Keep typing to narrow it down.".into())
                }
                Ok(_) => None,
                Err(reason) => {
                    Some(format!("Only the people already listed are matched: the host search failed. {reason}"))
                }
            },
            _ => None,
        }
    }

    /// What closing the list asks of the host, one after the other.
    fn changes(self) -> Vec<Kind> {
        let of = |is_chosen: bool| {
            let changed = self.changed.values().filter(move |(_, chosen)| *chosen == is_chosen);
            changed.map(|(candidate, _)| candidate).collect::<Vec<_>>()
        };
        let kinds = |is_chosen: bool| {
            let all = of(is_chosen);
            let batches = all.chunks(MOST_AT_ONCE).map(move |batch| kind(batch, is_chosen));
            batches.collect::<Vec<_>>()
        };
        // A host that only keeps one reviewer can take the new one once the old one is gone.
        match self.choosing {
            Choosing::Reviewers => [kinds(false), kinds(true)].concat(),
            Choosing::Labels => [kinds(true), kinds(false)].concat(),
        }
    }
}

fn kind(batch: &[&Candidate], is_chosen: bool) -> Kind {
    let people = batch.iter().filter_map(|candidate| match candidate {
        Candidate::Person(person) => {
            Some(Asked { id: person.id.clone(), kind: person.kind, login: person.actor.login.clone() })
        }
        Candidate::Label(_) => None,
    });
    let names = batch.iter().filter_map(|candidate| match candidate {
        Candidate::Label(label) => Some(label.label.name.clone()),
        Candidate::Person(_) => None,
    });
    match batch.first() {
        Some(Candidate::Label(_)) => Kind::Labels { names: names.collect(), is_applied: is_chosen },
        _ => Kind::Reviewers { people: people.collect(), is_requested: is_chosen },
    }
}

impl PullRequestView {
    fn can_search_people(&self) -> bool {
        self.detail.as_ref().is_some_and(|detail| detail.capabilities.reviewers.search_candidates)
    }

    /// The button behind the reviewers or the labels that opens the list.
    pub(super) fn picker_button(&self, choosing: Choosing, is_allowed: bool, cx: &mut Context<Self>) -> Div {
        let (id, symbol, tip, denied) = match choosing {
            Choosing::Reviewers => (
                "choose-reviewers",
                Icon::UserPlus,
                "Request a review",
                "Asking someone to review needs write access on this repository",
            ),
            Choosing::Labels => {
                ("choose-labels", Icon::Tag, "Change labels", "Changing labels needs triage access on this repository")
            }
        };
        let button = ui::icon_button(id, symbol, 24., 14., theme().muted);
        if !is_allowed {
            return div().child(ui::tipped(button.opacity(0.64), denied));
        }
        let is_open = matches!(self.popup, Some(Popup::Picker(open)) if open == choosing);
        let button = button.when(is_open, |button| button.bg(theme().accent));
        let open = cx.listener(move |this, at: &Bounds<Pixels>, window, cx| {
            this.open_picker(choosing, at.bottom_left(), window, cx);
        });
        let button = parts::opener(button, open);
        div().child(if is_open { button } else { ui::tipped(button, tip) })
    }

    fn open_picker(&mut self, choosing: Choosing, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.picker = Some(Picker {
            choosing,
            at,
            listed: None,
            is_truncated: false,
            found: None,
            failure: None,
            query: "".into(),
            wait: None,
            changed: BTreeMap::new(),
            active: 0,
        });
        self.load(match choosing {
            Choosing::Reviewers => Part::Reviewers { query: None },
            Choosing::Labels => Part::Labels,
        });
        self.fields.remove(&Field::Search);
        self.open_field(Field::Search, "", window, cx);
        self.popup = Some(Popup::Picker(choosing));
        cx.notify();
    }

    /// The list closes, and the host hears what was chosen.
    pub(super) fn finish_picking(&mut self, cx: &mut Context<Self>) {
        self.fields.remove(&Field::Search);
        if let Some(picker) = self.picker.take() {
            self.queue.extend(picker.changes());
            self.send_next(cx);
        }
    }

    /// Sends the next of the changes that wait for each other.
    pub(super) fn send_next(&mut self, cx: &mut Context<Self>) {
        if !self.queue.is_empty() && !self.is_changing_choices() {
            let next = self.queue.remove(0);
            self.change(next, cx);
        }
    }

    /// Whether the host still thinks about the last choice. What it took waits only to be read again.
    fn is_changing_choices(&self) -> bool {
        self.pending.iter().any(|pending| !pending.is_done && pending.change.kind.is_choice())
    }

    pub(super) fn set_reviewers(&mut self, query: Option<&Arc<str>>, list: &Candidates<ReviewerCandidate>) {
        let candidates: Vec<Candidate> = list.candidates.iter().cloned().map(Candidate::Person).collect();
        let Some(picker) = self.picker.as_mut().filter(|picker| picker.choosing == Choosing::Reviewers) else { return };
        match query {
            Some(query) => picker.found = Some((query.clone(), Ok((candidates, list.is_truncated)))),
            None => (picker.listed, picker.is_truncated) = (Some(candidates), list.is_truncated),
        }
    }

    pub(super) fn set_labels(&mut self, list: &Candidates<LabelCandidate>) {
        if let Some(picker) = self.picker.as_mut().filter(|picker| picker.choosing == Choosing::Labels) {
            picker.listed = Some(list.candidates.iter().cloned().map(Candidate::Label).collect());
            picker.is_truncated = list.is_truncated;
        }
    }

    pub(super) fn could_not_list(&mut self, query: Option<&Arc<str>>, reason: SharedString) {
        if let Some(picker) = &mut self.picker {
            match query {
                Some(query) => picker.found = Some((query.clone(), Err(reason))),
                None => picker.failure = Some(reason),
            }
        }
    }

    /// Notices that the user typed in the list's field, and asks the host once they pause.
    pub(super) fn searched(&mut self, cx: &mut Context<Self>) {
        let query: Arc<str> = self.written(&Field::Search, cx).into();
        let can_search = self.can_search_people();
        let Some(picker) = &mut self.picker else { return };
        if picker.query == query {
            return;
        }
        (picker.query, picker.active, picker.wait) = (query, 0, None);
        if picker.choosing == Choosing::Reviewers && picker.is_searching(can_search) {
            picker.wait = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(PAUSE).await;
                _ = this.update(cx, |this, _| {
                    let query = this.picker.as_ref().map(|picker| Arc::from(picker.query.trim()));
                    if query.is_some() {
                        this.load(Part::Reviewers { query });
                    }
                });
            }));
        }
        cx.notify();
    }

    /// The keys that move through the list. Returns whether it was one of them.
    pub(super) fn picker_key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) -> bool {
        let Some(picker) = &mut self.picker else { return false };
        let shown = picker.shown();
        let count = shown.len().max(1);
        match event.keystroke.key.as_str() {
            "down" => picker.active = (picker.active + 1) % count,
            "up" => picker.active = (picker.active + count - 1) % count,
            "enter" => {
                if let Some(candidate) = shown.get(picker.active) {
                    picker.toggle(candidate);
                }
            }
            _ => return false,
        }
        cx.notify();
        true
    }

    /// The list itself, and where it hangs.
    pub(super) fn picker(&self, cx: &mut Context<Self>) -> Option<(Point<Pixels>, Div)> {
        let picker = self.picker.as_ref()?;
        let can_search = self.can_search_people();
        let hint = match picker.choosing {
            Choosing::Reviewers => "Search people with access",
            Choosing::Labels => "Search labels",
        };
        let field = self.fields.get(&Field::Search)?;
        let is_empty = picker.query.is_empty();
        let hint = ui::cut_off(hint).absolute().top(px(EDGE)).left(px(EDGE)).right(px(EDGE)).text_color(theme().muted);
        let search = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .px(px(12.))
            .py(px(4.))
            .border_b_1()
            .border_color(theme().border)
            .text_size(px(14.))
            .line_height(px(crate::text::BODY_LINE))
            .child(icon(Icon::Search, 14., theme().muted).flex_none())
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h(px(crate::text::BODY_LINE + 2. * EDGE))
                    .when(is_empty, |field| field.child(hint))
                    .child(field.clone()),
            );
        let shown = picker.shown();
        let is_waiting = picker.listed.is_none() || (shown.is_empty() && picker.is_searching(can_search));
        let rows: Vec<AnyElement> = if let Some(reason) = &picker.failure {
            let text = match picker.choosing {
                Choosing::Reviewers => "The people with access could not be read.",
                Choosing::Labels => "The labels could not be read.",
            };
            vec![note(format!("{text} {reason}")).into_any_element()]
        } else if is_waiting {
            (0..4).map(|index| ghost(index).into_any_element()).collect()
        } else if shown.is_empty() {
            let text = match (picker.choosing, is_empty) {
                (Choosing::Reviewers, true) => "Nobody else has access to this repository.",
                (Choosing::Reviewers, false) => "Nobody with access matches that.",
                (Choosing::Labels, true) => "This repository has no labels.",
                (Choosing::Labels, false) => "No label matches that.",
            };
            vec![note(text.into()).into_any_element()]
        } else {
            let rows = shown.iter().enumerate();
            rows.map(|(index, candidate)| self.candidate(picker, index, candidate, cx)).collect()
        };
        let more = picker.note(can_search).filter(|_| picker.failure.is_none() && !is_waiting).map(note);
        let list = div()
            .id("candidates")
            .max_h(px(HIGHEST))
            .overflow_y_scroll()
            .p(px(4.))
            .text_size(px(14.))
            .line_height(px(20.))
            .children(rows)
            .children(more);
        Some((picker.at, parts::popover(WIDTH).child(search).child(list)))
    }

    fn candidate(&self, picker: &Picker, index: usize, candidate: &Candidate, cx: &mut Context<Self>) -> AnyElement {
        let is_chosen = picker.is_chosen(candidate);
        let content = match candidate {
            Candidate::Person(person) => div()
                .flex()
                .flex_1()
                .min_w_0()
                .items_center()
                .gap(px(6.))
                .child(self.avatar(Some(&person.actor), AVATAR, false, cx))
                .child(ui::cut_off(parts::login(Some(&person.actor))).flex_1().font_weight(gpui::FontWeight::MEDIUM))
                .when(person.kind == ReviewerKind::Team, |row| {
                    row.child(parts::muted("team").flex_none().text_size(px(12.)))
                }),
            Candidate::Label(label) => {
                let chip = parts::label(("label-choice", index), &label.label);
                div().flex().flex_1().min_w_0().items_center().child(chip)
            }
        };
        let chosen = candidate.clone();
        div()
            .id(("candidate", index))
            .flex()
            .items_center()
            .gap(px(8.))
            .min_h(px(28.))
            .px(px(8.))
            .py(px(4.))
            .rounded(px(theme().round(4.)))
            .cursor_pointer()
            .when(index == picker.active, |row| row.bg(theme().accent))
            .child(content)
            .children(is_chosen.then(|| icon(Icon::Check, 14., theme().foreground).flex_none()))
            .on_mouse_move(cx.listener(move |this, _, _, cx| {
                if let Some(picker) = this.picker.as_mut().filter(|picker| picker.active != index) {
                    picker.active = index;
                    cx.notify();
                }
            }))
            // The field keeps the keys.
            .on_mouse_down(MouseButton::Left, |_, window, cx| {
                window.prevent_default();
                cx.stop_propagation();
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(picker) = &mut this.picker {
                    picker.toggle(&chosen);
                    cx.notify();
                }
            }))
            .into_any_element()
    }
}

fn note(text: String) -> Div {
    parts::muted(text).p(px(8.)).text_size(px(12.)).line_height(px(16.))
}

/// Stands in for a row that is on its way.
fn ghost(index: usize) -> Div {
    let back = fade(theme().foreground, 0.06);
    let width = [120., 88., 144., 104.][index % 4];
    div()
        .flex()
        .items_center()
        .gap(px(6.))
        .h(px(28.))
        .px(px(8.))
        .child(div().size(px(AVATAR)).rounded(px(theme().circle(AVATAR))).bg(back))
        .child(div().w(px(width)).h(px(12.)).rounded(px(theme().round(4.))).bg(back))
}

#[cfg(test)]
mod tests {
    use r3code_core::pull_request::model::Actor;

    use super::*;

    fn person(login: &str, is_requested: bool) -> Candidate {
        let actor = Actor { login: login.into(), ..Actor::default() };
        Candidate::Person(ReviewerCandidate { actor, id: login.into(), kind: ReviewerKind::User, is_requested })
    }

    fn picker(listed: Vec<Candidate>, is_truncated: bool) -> Picker {
        Picker {
            choosing: Choosing::Reviewers,
            at: Point::default(),
            listed: Some(listed),
            is_truncated,
            found: None,
            failure: None,
            query: "".into(),
            wait: None,
            changed: BTreeMap::new(),
            active: 0,
        }
    }

    #[test]
    fn only_what_is_different_is_sent() {
        let (ada, grace, leo) = (person("ada", true), person("grace", false), person("leo", false));
        let mut picker = picker(vec![ada.clone(), grace.clone(), leo.clone()], false);
        for candidate in [&ada, &grace, &leo, &leo] {
            picker.toggle(candidate);
        }
        assert!(!picker.is_chosen(&ada) && picker.is_chosen(&grace) && !picker.is_chosen(&leo));
        let names = |kind: &Kind| match kind {
            Kind::Reviewers { people, is_requested } => (people[0].login.to_string(), *is_requested),
            other => panic!("{other:?}"),
        };
        let changes: Vec<_> = picker.changes().iter().map(names).collect();
        assert_eq!(changes, [("ada".to_owned(), false), ("grace".to_owned(), true)], "who goes makes room first");
    }

    #[test]
    fn whom_the_host_finds_comes_after_the_known_ones() {
        let mut picker = picker(vec![person("ada", false), person("grace", false)], true);
        assert_eq!(picker.shown().len(), 2);
        picker.query = "gra".into();
        assert!(picker.is_searching(true) && !picker.is_searching(false));
        picker.found = Some(("gra".into(), Ok((vec![person("grace", false), person("mona", false)], false))));
        assert_eq!(picker.shown(), [person("grace", false), person("mona", false)]);
        assert!(!picker.is_searching(true));
        picker.query = "grac".into();
        assert_eq!(picker.shown(), [person("grace", false)], "the answer was to another question");
    }

    #[test]
    fn many_changes_go_in_batches() {
        let people: Vec<Candidate> = (0..30).map(|index| person(&format!("user{index}"), false)).collect();
        let mut picker = picker(people.clone(), false);
        people.iter().for_each(|person| picker.toggle(person));
        assert_eq!(picker.changes().len(), 2);
    }
}
