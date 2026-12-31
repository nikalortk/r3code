//! The popup that chooses a model, and how it works.

use std::{ops::Range, sync::Arc};

use gpui::{
    AnyElement, AppContext, BoxShadow, Context, DismissEvent, Div, Entity, EventEmitter, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, div, point, prelude::FluentBuilder, px,
    uniform_list,
};
use r3code_core::{
    model::ModelSelection,
    models::{Entry, Menu, Models, Provider, Switch},
};
use serde_json::Value;

use crate::{
    assets::{Icon, icon},
    editor::{self, Editor},
    theme::{fade, theme},
    ui,
};

/// The popup's size, with its border.
pub const WIDTH: f32 = LIST + CONTROLS + 2.;
pub const HEIGHT: f32 = 346. + FOOTER + 2.;
const LIST: f32 = 360.;
const CONTROLS: f32 = 192.;
const FOOTER: f32 = 41.;
const ROW: f32 = 32.;

/// Another model, or the same one with other options.
pub struct Chosen(pub ModelSelection);

/// Which models are listed.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Shelf {
    Favorites,
    Provider(Arc<str>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Row {
    /// The places of a model's provider and of the model in it.
    Model(Arc<str>, usize),
    /// Shows older models, or hides them again.
    Older,
}

pub struct ModelPicker {
    models: Arc<Models>,
    chosen: Option<ModelSelection>,
    /// What the agent may do without asking.
    access: Option<(Icon, SharedString)>,
    shelf: Shelf,
    search: Entity<Editor>,
    query: String,
    shows_older: bool,
    rows: Vec<Row>,
    active: Option<usize>,
    scroll: UniformListScrollHandle,
}

impl EventEmitter<Chosen> for ModelPicker {}
impl EventEmitter<DismissEvent> for ModelPicker {}

impl ModelPicker {
    pub fn new(
        models: Arc<Models>,
        chosen: Option<ModelSelection>,
        access: Option<(Icon, SharedString)>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| Editor::line(window, cx));
        search.update(cx, |search, cx| search.focus(window, cx));
        cx.observe(&search, |this, _, cx| this.search(cx)).detach();
        let own = chosen.as_ref().and_then(|chosen| models.provider(&chosen.instance_id));
        let provider = own.or_else(|| models.providers().find(|provider| provider.is_ready()));
        let shelf = provider.map_or(Shelf::Favorites, |provider| Shelf::Provider(provider.id.clone()));
        let mut picker = Self {
            models,
            chosen,
            access,
            shelf,
            search,
            query: String::new(),
            shows_older: false,
            rows: Vec::new(),
            active: None,
            scroll: UniformListScrollHandle::new(),
        };
        // An older model that is chosen shows from the start.
        picker.shows_older = picker.chosen_model().is_some_and(|(_, model)| model.is_legacy);
        picker.fill();
        if let Some(chosen) = picker.rows.iter().position(|row| picker.is_chosen(row)) {
            picker.scroll.scroll_to_item(chosen, ScrollStrategy::Center);
        }
        picker
    }

    /// The server may list other models while this is open.
    pub fn set_models(&mut self, models: Arc<Models>, cx: &mut Context<Self>) {
        self.models = models;
        self.fill();
        cx.notify();
    }

    fn chosen_model(&self) -> Option<(&Provider, &r3code_core::models::Model)> {
        let chosen = self.chosen.as_ref()?;
        let provider = self.models.provider(&chosen.instance_id)?;
        Some((provider, provider.models.iter().find(|model| model.slug == chosen.model)?))
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).draft().text().trim().to_owned();
        if self.query != query {
            self.active = (!query.is_empty()).then_some(0);
            self.query = query;
            self.fill();
            self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// Works out what the list shows.
    fn fill(&mut self) {
        let place = |provider: &Provider, model: &r3code_core::models::Model| {
            let place = provider.models.iter().position(|other| other.slug == model.slug).unwrap_or_default();
            Row::Model(provider.id.clone(), place)
        };
        self.rows = if !self.query.is_empty() {
            self.models.search(&self.query).into_iter().map(|(provider, model)| place(provider, model)).collect()
        } else {
            match &self.shelf {
                Shelf::Favorites => {
                    let ready = self.models.providers().filter(|provider| provider.is_ready());
                    let all = ready.flat_map(|provider| provider.models.iter().map(move |model| (provider, model)));
                    let favorites = all.filter(|(provider, model)| self.models.is_favorite(provider, model));
                    favorites.map(|(provider, model)| place(provider, model)).collect()
                }
                Shelf::Provider(id) => match self.models.provider(id) {
                    Some(provider) => {
                        let part = |is_legacy| {
                            provider
                                .models
                                .iter()
                                .filter(move |model| model.is_legacy == is_legacy)
                                .map(|model| place(provider, model))
                        };
                        let mut rows: Vec<Row> = part(false).collect();
                        // Without newer models there is nothing to hide them behind.
                        let hides = !rows.is_empty() && part(true).next().is_some();
                        if !hides || self.shows_older {
                            rows.extend(part(true));
                        }
                        rows.extend(hides.then_some(Row::Older));
                        rows
                    }
                    None => Vec::new(),
                },
            }
        };
        self.active = self.active.filter(|_| !self.rows.is_empty()).map(|active| active.min(self.rows.len() - 1));
    }

    fn is_chosen(&self, row: &Row) -> bool {
        let (Row::Model(provider, place), Some(chosen)) = (row, &self.chosen) else { return false };
        let model = self.models.provider(provider).and_then(|provider| provider.models.get(*place));
        chosen.instance_id == *provider && model.is_some_and(|model| model.slug == chosen.model)
    }

    fn pick(&mut self, index: usize, cx: &mut Context<Self>) {
        match self.rows.get(index).cloned() {
            Some(Row::Model(provider, place)) => {
                let Some(provider) = self.models.provider(&provider) else { return };
                let Some(model) = provider.models.get(place) else { return };
                let chosen = self.models.choose(provider, model, self.chosen.as_ref());
                self.set(chosen, cx);
            }
            Some(Row::Older) => {
                self.shows_older = !self.shows_older;
                self.fill();
                cx.notify();
            }
            None => {}
        }
    }

    fn set(&mut self, chosen: ModelSelection, cx: &mut Context<Self>) {
        self.chosen = Some(chosen.clone());
        cx.emit(Chosen(chosen));
        cx.notify();
    }

    fn set_option(&mut self, id: &Arc<str>, value: Value, cx: &mut Context<Self>) {
        if let Some(chosen) = &self.chosen {
            let chosen = chosen.with(id, value);
            self.set(chosen, cx);
        }
    }

    fn show(&mut self, shelf: Shelf, cx: &mut Context<Self>) {
        self.shelf = shelf;
        self.active = None;
        self.fill();
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        cx.notify();
    }

    fn key(&mut self, event: &KeyDownEvent, cx: &mut Context<Self>) {
        if event.keystroke.modifiers.modified() {
            return;
        }
        let count = self.rows.len();
        match &*event.keystroke.key {
            "escape" => cx.emit(DismissEvent),
            "enter" => match self.active {
                Some(active) => self.pick(active, cx),
                None => cx.emit(DismissEvent),
            },
            "up" if count > 0 => {
                self.active = Some(self.active.map_or(count - 1, |active| (active + count - 1) % count))
            }
            "down" if count > 0 => self.active = Some(self.active.map_or(0, |active| (active + 1) % count)),
            _ => return,
        }
        if let Some(active) = self.active {
            self.scroll.scroll_to_item(active, ScrollStrategy::Nearest);
        }
        cx.stop_propagation();
        cx.notify();
    }

    /// The providers, one above the other.
    fn rail(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let is_searching = !self.query.is_empty();
        let button = |shelf: Shelf, id: SharedString, symbol: AnyElement, is_ready: bool| {
            let is_shown = !is_searching && self.shelf == shelf;
            div()
                .relative()
                .flex_none()
                .child(
                    div()
                        .id(id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .h(px(36.))
                        .rounded(px(theme().round(8.)))
                        .child(symbol)
                        .when(is_ready, |button| {
                            let show = cx.listener(move |this, _, _, cx| this.show(shelf.clone(), cx));
                            button
                                .cursor_pointer()
                                .hover(|style| style.bg(fade(theme().foreground, 0.06)))
                                .on_click(show)
                        })
                        .when(!is_ready, |button| button.opacity(0.5)),
                )
                .when(is_shown, |button| {
                    let bar = div().absolute().right_0().top(px(8.)).w(px(3.)).h(px(20.));
                    button.child(bar.rounded_full().bg(theme().primary))
                })
        };
        let star = icon(Icon::StarFilled, 20., theme().foreground).into_any_element();
        let providers = self.models.providers().map(|provider| {
            let symbol = ui::provider_icon(Some(&provider.driver), 20.).into_any_element();
            let id = SharedString::from(format!("provider-{}", provider.id));
            button(Shelf::Provider(provider.id.clone()), id, symbol, provider.is_ready())
        });
        div()
            .id("providers")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(44.))
            .p(px(4.))
            .gap(px(4.))
            .rounded_tl(px(theme().round(11.)))
            .bg(fade(theme().foreground, 0.02))
            .overflow_y_scroll()
            .child(button(Shelf::Favorites, "favorites".into(), star, true))
            .child(div().flex_none().h(px(1.)).bg(fade(theme().border, 0.7)))
            .children(providers)
    }

    fn row(&self, index: usize, cx: &Context<Self>) -> Stateful<Div> {
        let is_active = self.active == Some(index);
        let row = div()
            .id(("model", index))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(ROW))
            .px(px(8.))
            .rounded(px(theme().round(8.)))
            .cursor_pointer()
            .hover(|style| style.bg(fade(theme().foreground, 0.06)))
            .when(is_active, |row| row.bg(fade(theme().foreground, 0.08)))
            .on_click(cx.listener(move |this, _, _, cx| this.pick(index, cx)));
        let (provider, place) = match &self.rows[index] {
            Row::Model(provider, place) => (provider, *place),
            Row::Older => {
                let label = if self.shows_older { "Show less" } else { "Show more" };
                return row.text_color(theme().muted).child(label);
            }
        };
        let Some(provider) = self.models.provider(provider) else { return row };
        let Some(model) = provider.models.get(place) else { return row };
        let is_favorite = self.models.is_favorite(provider, model) && self.shelf != Shelf::Favorites;
        row.child(ui::provider_icon(Some(&provider.driver), 16.))
            .child(ui::cut_off(ui::shared(&model.name)))
            .when(self.is_chosen(&self.rows[index]), |row| row.child(icon(Icon::Check, 14., theme().foreground)))
            .children(model.sub_provider.as_ref().map(|name| {
                let name = ui::cut_off(ui::shared(name)).text_size(px(12.));
                name.text_color(fade(theme().muted, 0.7))
            }))
            .when(model.is_new(), |row| {
                let badge = div().flex_none().px(px(2.)).py(px(1.)).rounded(px(theme().round(4.))).border_1();
                row.child(
                    badge
                        .border_color(fade(theme().link, 0.35))
                        .bg(fade(theme().link, 0.15))
                        .text_color(theme().link)
                        .text_size(px(10.))
                        .line_height(px(10.))
                        .font_weight(FontWeight::BOLD)
                        .child("NEW"),
                )
            })
            .when(is_favorite, |row| {
                row.child(div().flex_1()).child(icon(Icon::StarFilled, 12., fade(theme().muted, 0.7)))
            })
    }

    /// Why there is nothing in the list.
    fn emptiness(&self) -> SharedString {
        match &self.shelf {
            _ if !self.query.is_empty() => "No models found".into(),
            _ if !self.models.is_known() => "Loading models".into(),
            Shelf::Favorites => "No favorites yet".into(),
            Shelf::Provider(id) => {
                let problem = self.models.provider(id).and_then(Provider::problem);
                problem.map_or("No models found".into(), ui::shared)
            }
        }
    }

    fn list(&self, cx: &mut Context<Self>) -> Div {
        let is_blank = self.search.read(cx).draft().text().is_empty();
        let hint = div().absolute().left(px(editor::EDGE)).top(px((36. - 22.75) / 2.)).text_color(theme().muted);
        let search = div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(36.))
            .px(px(8.))
            .border_b_1()
            .border_color(fade(theme().border, 0.7))
            .child(icon(Icon::Search, 16., theme().muted))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .ml(px(4.))
                    .pt(px((36. - 22.75) / 2. - editor::EDGE))
                    .line_height(px(22.75))
                    .when(is_blank, |field| field.child(hint.child("Search models…")))
                    .child(self.search.clone()),
            );
        let rows = cx.processor(|this, range: Range<usize>, _, cx| {
            range.map(|index| div().pb(px(2.)).child(this.row(index, cx))).collect::<Vec<_>>()
        });
        let list = div().flex_1().min_h_0().p(px(4.));
        let list = if self.rows.is_empty() {
            let note = div().size_full().flex().items_center().justify_center().px(px(16.));
            list.child(note.text_color(theme().muted).child(self.emptiness()))
        } else {
            list.child(uniform_list("models", self.rows.len(), rows).track_scroll(&self.scroll).size_full())
        };
        div().flex().flex_col().flex_1().min_w_0().h_full().child(search).child(list)
    }

    /// Levels to choose from, below their name.
    fn menu(&self, menu: &Menu, cx: &Context<Self>) -> Div {
        let levels = menu.levels.iter().enumerate().map(|(index, level)| {
            let Entry { label, is_default, is_chosen, value } = level.clone();
            let id = menu.choice.id.clone();
            option_row(SharedString::from(format!("{id}-{index}")))
                .child(ui::cut_off(ui::shared(&label)).flex_1())
                .when(is_default && !is_chosen, |row| {
                    row.child(div().text_size(px(12.)).text_color(theme().muted).child("Default"))
                })
                .when(is_chosen, |row| row.child(icon(Icon::Check, 14., theme().foreground)))
                .on_click(cx.listener(move |this, _, _, cx| this.set_option(&id, value.clone(), cx)))
        });
        div().flex().flex_col().flex_none().p(px(4.)).children(levels)
    }

    /// What can be changed about the chosen model.
    fn controls(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let controls = self.chosen.as_ref().map(|chosen| self.models.controls(chosen)).unwrap_or_default();
        let name = self.chosen_model().map(|(_, model)| SharedString::from(model.short_name().to_owned()));
        let header = |label: SharedString, name: Option<SharedString>| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .h(px(33.))
                .px(px(12.))
                .text_size(px(12.))
                .text_color(theme().muted)
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(label))
                .children(name.map(ui::cut_off))
        };
        let label = controls.effort.as_ref().map_or("Effort".into(), |effort| ui::shared(&effort.choice.label));
        let divided = || div().flex().flex_col().flex_none().border_t_1().border_color(fade(theme().border, 0.7));
        let has_effort = controls.effort.is_some();
        let has_switches = !controls.switches.is_empty();
        div()
            .id("model-options")
            .flex()
            .flex_col()
            .flex_none()
            .w(px(CONTROLS))
            .h_full()
            .border_l_1()
            .border_color(fade(theme().border, 0.7))
            .rounded_tr(px(theme().round(11.)))
            .bg(fade(theme().foreground, 0.025))
            .overflow_y_scroll()
            .child(header(label, name).border_b_1().border_color(fade(theme().border, 0.7)))
            .children(controls.effort.as_ref().map(|effort| self.menu(effort, cx)))
            .when(!has_effort, |all| {
                all.child(div().px(px(12.)).py(px(8.)).text_color(theme().muted).child("No effort levels"))
            })
            .children(controls.others.iter().map(|other| {
                divided().child(header(ui::shared(&other.choice.label), None)).child(self.menu(other, cx))
            }))
            .when(has_switches, |all| {
                all.child(divided().p(px(4.)).children(controls.switches.iter().map(|switch| self.switch(switch, cx))))
            })
    }

    fn switch(&self, switch: &Switch, cx: &Context<Self>) -> Stateful<Div> {
        let (id, is_on) = (switch.choice.id.clone(), switch.is_on);
        option_row(SharedString::from(format!("switch-{id}")))
            .child(ui::cut_off(ui::shared(&switch.choice.label)).flex_1())
            .when(is_on, |row| row.child(icon(Icon::Check, 14., theme().foreground)))
            .on_click(cx.listener(move |this, _, _, cx| this.set_option(&id, (!is_on).into(), cx)))
    }

    /// How fast the model is, and what the agent may do.
    fn footer(&self, cx: &Context<Self>) -> Div {
        let controls = self.chosen.as_ref().map(|chosen| self.models.controls(chosen)).unwrap_or_default();
        let segment = |id: SharedString, is_on: bool| {
            div()
                .id(id)
                .flex()
                .flex_none()
                .items_center()
                .gap(px(4.))
                .h(px(24.))
                .px(px(8.))
                .rounded(px(theme().round(6.)))
                .cursor_pointer()
                .text_color(if is_on { theme().foreground } else { theme().muted })
                .when(is_on, |segment| segment.bg(fade(theme().foreground, 0.08)))
                .hover(|style| style.text_color(theme().foreground))
        };
        let speed = controls.speed.map(|speed| {
            let id = speed.choice.id.clone();
            let levels = speed.levels.into_iter().enumerate().map(|(index, level)| {
                let id = id.clone();
                let color = if level.is_chosen { theme().foreground } else { theme().muted };
                segment(format!("speed-{index}").into(), level.is_chosen)
                    .when(!level.is_default, |segment| segment.child(icon(Icon::ZapFilled, 12., color)))
                    .child(ui::shared(&level.label))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_option(&id, level.value.clone(), cx)))
            });
            div().flex().flex_none().gap(px(2.)).children(levels)
        });
        let workflows = controls.workflows.map(|Switch { choice, is_on }| {
            let id = choice.id.clone();
            let color = if is_on { theme().foreground } else { theme().muted };
            segment("workflows".into(), is_on)
                .child(icon(Icon::Workflow, 12., color))
                .child(ui::shared(&choice.label))
                .on_click(cx.listener(move |this, _, _, cx| this.set_option(&id, (!is_on).into(), cx)))
        });
        // Nothing can be changed about this yet.
        let access = self.access.clone().map(|(symbol, label)| {
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(px(6.))
                .text_color(theme().muted)
                .child(icon(symbol, 12., theme().muted))
                .child(label)
                .child(icon(Icon::ChevronDown, 12., theme().muted))
        });
        div()
            .flex()
            .flex_none()
            .items_center()
            .h(px(FOOTER))
            .px(px(12.))
            .gap(px(8.))
            .border_t_1()
            .border_color(fade(theme().border, 0.7))
            .text_size(px(12.))
            .line_height(px(16.))
            .children(speed)
            .children(workflows)
            .child(div().flex_1())
            .children(access)
    }
}

impl Render for ModelPicker {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let controls = self.controls(cx).into_any_element();
        let list = self.list(cx);
        div()
            .flex()
            .flex_col()
            .size_full()
            .rounded(px(theme().round(12.)))
            .border_1()
            .border_color(theme().popover_edge)
            .bg(theme().popover)
            .shadow(vec![BoxShadow {
                color: theme().dialog_shadow,
                offset: point(px(0.), px(8.)),
                blur_radius: px(32.),
                spread_radius: px(0.),
                inset: false,
            }])
            .text_size(px(14.))
            .line_height(px(20.))
            .on_key_down(cx.listener(|this, event, _, cx| this.key(event, cx)))
            .child(div().flex().flex_1().min_h_0().child(self.rail(cx)).child(list).child(controls))
            .child(self.footer(cx))
    }
}

fn option_row(id: SharedString) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_none()
        .items_center()
        .gap(px(8.))
        .h(px(ROW))
        .px(px(8.))
        .rounded(px(theme().round(8.)))
        .cursor_pointer()
        .hover(|style| style.bg(fade(theme().foreground, 0.06)))
}
