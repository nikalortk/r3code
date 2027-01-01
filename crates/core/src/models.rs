//! What models are called, how hard they think, and which one a new thread starts with.

use std::sync::Arc;

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::Value;

use crate::model::{ModelOption, ModelSelection, Project, lenient, nullable};

/// Options that say how hard a model thinks. Every provider has its own.
const REASONING: [&str; 8] = [
    "reasoningEffort",
    "effort",
    "reasoning",
    "variant",
    "reasoning_effort",
    "thinking_level",
    "thought_level",
    "thinking",
];
/// Leaves the variant to the provider.
const DEFAULT_VARIANT: &str = "t3:default";
/// How fast a model answers, either as a switch or as one of several tiers.
const FAST: &str = "fastMode";
const TIER: &str = "serviceTier";
/// Lets the agent plan its work as a workflow of many agents.
const WORKFLOWS: &str = "ultracode";
const FULL_ACCESS: &str = "full-access";

/// The models of every provider, as the server lists them, and what the user prefers.
#[derive(Debug, Default)]
pub struct Models {
    providers: Vec<Provider>,
    settings: Settings,
    /// The folder of threads that belong to no project, if the server has one.
    scratch: Option<Arc<str>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Provider {
    #[serde(rename = "instanceId")]
    pub id: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub driver: Arc<str>,
    #[serde(default)]
    display_name: Option<Arc<str>>,
    #[serde(default = "yes")]
    enabled: bool,
    #[serde(default = "yes")]
    installed: bool,
    #[serde(default)]
    status: Option<Box<str>>,
    #[serde(default)]
    availability: Option<Box<str>>,
    #[serde(default)]
    message: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    pub models: Vec<Model>,
}

fn yes() -> bool {
    true
}

impl Provider {
    pub fn name(&self) -> &Arc<str> {
        self.display_name.as_ref().unwrap_or(&self.id)
    }

    /// Whether threads can run on it now.
    pub fn is_ready(&self) -> bool {
        self.enabled
            && self.installed
            && !self.models.is_empty()
            && !matches!(self.status.as_deref(), Some("error" | "disabled"))
            && self.availability.as_deref() != Some("unavailable")
    }

    /// Why nothing can run on it.
    pub fn problem(&self) -> Option<&Arc<str>> {
        self.message.as_ref().filter(|_| !self.is_ready())
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Model {
    pub slug: Arc<str>,
    pub name: Arc<str>,
    #[serde(default)]
    short_name: Option<Arc<str>>,
    /// Who runs the model, for providers that only pass prompts on.
    #[serde(default)]
    pub sub_provider: Option<Arc<str>>,
    #[serde(default)]
    badge: Option<Box<str>>,
    /// Older models only show when the user asks for them.
    #[serde(default, deserialize_with = "nullable")]
    pub is_legacy: bool,
    #[serde(default, deserialize_with = "nullable")]
    is_default: bool,
    #[serde(default, deserialize_with = "nullable")]
    capabilities: Capabilities,
}

impl Model {
    pub fn is_new(&self) -> bool {
        self.badge.as_deref() == Some("new")
    }

    /// What there is room for on a button.
    pub fn short_name(&self) -> &str {
        match &self.short_name {
            Some(name) => name,
            None => self.name.strip_prefix("Claude ").unwrap_or(&self.name),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Capabilities {
    #[serde(deserialize_with = "nullable")]
    option_descriptors: Vec<Choice>,
}

/// Something about a model that can be chosen.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub id: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub label: Arc<str>,
    #[serde(default)]
    role: Option<Box<str>>,
    #[serde(default)]
    current_value: Value,
    #[serde(default)]
    options: Vec<Level>,
    /// Levels that are words in the prompt instead of options.
    #[serde(default, deserialize_with = "nullable")]
    prompt_injected_values: Vec<Box<str>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Level {
    pub id: Arc<str>,
    pub label: Arc<str>,
    #[serde(default)]
    pub is_default: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    #[serde(deserialize_with = "nullable")]
    favorites: Vec<Favorite>,
    #[serde(deserialize_with = "nullable")]
    provider_model_preferences: FxHashMap<Arc<str>, Preferences>,
    #[serde(deserialize_with = "nullable")]
    new_worktrees_start_from_origin: bool,
    /// Whether what projects had chosen for themselves moved to the overrides.
    #[serde(deserialize_with = "nullable")]
    project_settings_folded: bool,
    #[serde(deserialize_with = "nullable")]
    project_settings_overrides: FxHashMap<Arc<str>, Defaults>,
    #[serde(flatten)]
    defaults: Defaults,
}

#[derive(Debug, Deserialize)]
struct Favorite {
    provider: Arc<str>,
    model: Arc<str>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Preferences {
    hidden_models: Vec<Arc<str>>,
    model_order: Vec<Arc<str>>,
}

/// What new threads start with, for all projects or for one.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Defaults {
    default_model_selection: Option<ModelSelection>,
    default_thread_env_mode: Option<Box<str>>,
    default_runtime_mode: Option<Arc<str>>,
}

/// How a button describes the chosen model.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Label {
    pub name: String,
    pub effort: Option<String>,
    pub is_fast: bool,
    /// Whether the agent may plan its work as a workflow of many agents.
    pub has_workflows: bool,
    pub context: Option<String>,
}

/// Everything about a chosen model that can be changed.
#[derive(Debug, Default)]
pub struct Controls<'a> {
    pub effort: Option<Menu<'a>>,
    /// Such as the size of the context.
    pub others: Vec<Menu<'a>>,
    pub speed: Option<Menu<'a>>,
    pub switches: Vec<Switch<'a>>,
    pub workflows: Option<Switch<'a>>,
}

/// A choice between a few levels.
#[derive(Debug)]
pub struct Menu<'a> {
    pub choice: &'a Choice,
    pub levels: Vec<Entry>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub label: Arc<str>,
    pub is_default: bool,
    pub is_chosen: bool,
    /// What to set the choice to.
    pub value: Value,
}

#[derive(Debug)]
pub struct Switch<'a> {
    pub choice: &'a Choice,
    pub is_on: bool,
}

impl Models {
    /// Reads the server's configuration.
    pub fn parse(raw: &str) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Configuration {
            providers: Vec<Provider>,
            #[serde(default, deserialize_with = "lenient")]
            settings: Option<Settings>,
            #[serde(default)]
            scratch_workspace_root: Option<Arc<str>>,
        }
        let Configuration { mut providers, settings, scratch_workspace_root: scratch } = serde_json::from_str(raw)?;
        let settings = settings.unwrap_or_default();
        for provider in &mut providers {
            let Some(preferences) = settings.provider_model_preferences.get(&provider.id) else { continue };
            provider.models.retain(|model| !preferences.hidden_models.contains(&model.slug));
            let place = |model: &Model| preferences.model_order.iter().position(|slug| *slug == model.slug);
            provider.models.sort_by_key(|model| place(model).unwrap_or(usize::MAX));
        }
        Ok(Self { providers, settings, scratch })
    }

    /// Whether the server has said what there is.
    pub fn is_known(&self) -> bool {
        !self.providers.is_empty()
    }

    /// Whether threads can do without a project.
    pub fn has_scratch(&self) -> bool {
        self.scratch.is_some()
    }

    /// Whether a project only stands in for having none.
    pub fn is_scratch(&self, project: &Project) -> bool {
        let trimmed = |path: &Arc<str>| path.trim_end_matches('/').to_owned();
        self.scratch.as_ref().is_some_and(|scratch| trimmed(scratch) == trimmed(&project.workspace_root))
    }

    /// Those the user has not turned off.
    pub fn providers(&self) -> impl Iterator<Item = &Provider> {
        self.providers.iter().filter(|provider| provider.enabled)
    }

    pub fn provider(&self, id: &str) -> Option<&Provider> {
        self.providers.iter().find(|provider| *provider.id == *id)
    }

    /// Whether a model that was used elsewhere is here, too.
    pub fn has(&self, selection: &ModelSelection) -> bool {
        self.find(selection).is_some()
    }

    fn find(&self, selection: &ModelSelection) -> Option<&Model> {
        self.provider(&selection.instance_id)?.models.iter().find(|model| model.slug == selection.model)
    }

    pub fn is_favorite(&self, provider: &Provider, model: &Model) -> bool {
        self.settings.favorites.iter().any(|known| known.provider == provider.id && known.model == model.slug)
    }

    /// Describes a chosen model as well as possible, also when no provider lists it.
    pub fn label(&self, selection: &ModelSelection) -> Label {
        let Some(model) = self.find(selection) else {
            let effort = selection.options.iter().find(|option| REASONING.contains(&&*option.id));
            let effort = effort.and_then(|option| option.value.as_str()).map(effort_name);
            return Label { name: model_name(&selection.model), effort, ..Label::default() };
        };
        let choices = &model.capabilities.option_descriptors;
        let is_on = |id: &str| choices.iter().any(|choice| *choice.id == *id && choice.is_on(selection));
        let effort = choices.iter().find(|choice| choice.is_reasoning() && !choice.options.is_empty());
        let context = choices.iter().find(|choice| &*choice.id == "contextWindow");
        let tier = choices.iter().find(|choice| &*choice.id == TIER);
        Label {
            name: model.short_name().to_owned(),
            effort: effort.and_then(|choice| choice.label(selection)),
            is_fast: is_on(FAST) || tier.and_then(|tier| tier.level(selection)).is_some_and(is_fast_tier),
            has_workflows: is_on(WORKFLOWS),
            context: context.and_then(|choice| choice.label(selection)),
        }
    }

    /// What can be changed about a chosen model.
    pub fn controls(&self, selection: &ModelSelection) -> Controls<'_> {
        let mut controls = Controls::default();
        let Some(model) = self.find(selection) else { return controls };
        for choice in &model.capabilities.option_descriptors {
            if choice.options.is_empty() {
                let switch = Switch { choice, is_on: choice.is_on(selection) };
                match &*choice.id {
                    FAST => {
                        let entry = |label: &str, value: bool| Entry {
                            label: label.into(),
                            is_default: !value,
                            is_chosen: value == switch.is_on,
                            value: value.into(),
                        };
                        controls.speed =
                            Some(Menu { choice, levels: vec![entry("Standard", false), entry("Fast", true)] });
                    }
                    WORKFLOWS => controls.workflows = Some(switch),
                    _ => controls.switches.push(switch),
                }
                continue;
            }
            let menu = Menu { choice, levels: choice.entries(selection) };
            if &*choice.id == TIER && choice.options.iter().any(is_fast_tier) {
                controls.speed = Some(menu);
            } else if controls.effort.is_none() && choice.is_reasoning() {
                controls.effort = Some(menu);
            } else {
                controls.others.push(menu);
            }
        }
        controls
    }

    /// Chooses another model. Options stay as they are if the new model has them too.
    pub fn choose(&self, provider: &Provider, model: &Model, before: Option<&ModelSelection>) -> ModelSelection {
        let choices = &model.capabilities.option_descriptors;
        let fits = |option: &&ModelOption| {
            let choice = choices.iter().find(|choice| choice.id == option.id);
            choice.is_some_and(|choice| match option.value.as_str() {
                Some(id) => choice.options.iter().any(|level| *level.id == *id),
                None => choice.options.is_empty() && option.value.is_boolean(),
            })
        };
        let options = before.map(|before| before.options.iter().filter(fits).cloned().collect()).unwrap_or_default();
        ModelSelection { instance_id: provider.id.clone(), model: model.slug.clone(), options }
    }

    /// The model a new thread starts with: the project's own, or else everyone's, or else the
    /// one that was used last, or else the first there is.
    pub fn first_choice(&self, project: Option<&Project>, last: Option<&ModelSelection>) -> Option<ModelSelection> {
        let is_there = |selection: &&ModelSelection| {
            // Before the server's list is here, nothing is known to be missing.
            self.providers.is_empty() || self.provider(&selection.instance_id).is_some_and(Provider::is_ready)
        };
        let own = project.and_then(|project| self.settings.project_settings_overrides.get(&project.id));
        let own = own.and_then(|own| own.default_model_selection.as_ref());
        let older = project.filter(|_| !self.settings.project_settings_folded);
        let older = older.and_then(|project| project.default_model_selection.as_ref());
        let general = self.settings.defaults.default_model_selection.as_ref();
        let known = [own, older, general, last].into_iter().flatten().find(is_there).cloned();
        known.or_else(|| {
            let provider = self.providers().find(|provider| provider.is_ready())?;
            let model = provider.models.iter().find(|model| model.is_default).or(provider.models.first())?;
            Some(self.choose(provider, model, None))
        })
    }

    /// Whether a new thread gets a worktree of its own. `file` is what the project's own
    /// settings file says.
    pub fn prefers_worktree(&self, project: &Project, file: Option<bool>) -> bool {
        let own = self.settings.project_settings_overrides.get(&project.id);
        let own = own.and_then(|own| own.default_thread_env_mode.as_deref());
        let older = project.default_thread_env_mode.as_deref().filter(|_| !self.settings.project_settings_folded);
        let general = self.settings.defaults.default_thread_env_mode.as_deref();
        match own.or(older).or(general) {
            Some(mode) => mode == "worktree",
            None => file.unwrap_or(false),
        }
    }

    /// Whether new worktrees start from what others see of a branch, instead of from its state
    /// on this computer.
    pub fn starts_from_origin(&self) -> bool {
        self.settings.new_worktrees_start_from_origin
    }

    /// What agents in a new thread may do without asking.
    pub fn runtime_mode(&self, project: &Project) -> Arc<str> {
        let own = self.settings.project_settings_overrides.get(&project.id);
        let own = own.and_then(|own| own.default_runtime_mode.as_ref());
        own.or(self.settings.defaults.default_runtime_mode.as_ref()).cloned().unwrap_or_else(|| FULL_ACCESS.into())
    }

    /// Finds models by words in their name or their provider's name. The best come first.
    pub fn search(&self, query: &str) -> Vec<(&Provider, &Model)> {
        let query = query.trim().to_lowercase();
        let words: Vec<&str> = query.split_whitespace().collect();
        let mut found: Vec<(u32, &Provider, &Model)> = Vec::new();
        for provider in self.providers().filter(|provider| provider.is_ready()) {
            for model in &provider.models {
                let score: Option<u32> = words.iter().map(|word| rate(word, provider, model)).sum();
                let Some(mut score) = score else { continue };
                if model.name.to_lowercase() == query {
                    score = 0;
                }
                if !self.is_favorite(provider, model) {
                    score += 24;
                }
                found.push((score, provider, model));
            }
        }
        found.sort_by_key(|(score, ..)| *score);
        found.into_iter().map(|(_, provider, model)| (provider, model)).collect()
    }
}

/// How well a word describes a model. Less is better, and `None` means not at all.
fn rate(word: &str, provider: &Provider, model: &Model) -> Option<u32> {
    let sub_provider = model.sub_provider.as_deref().unwrap_or_default();
    let fields = [&*model.name, model.short_name(), sub_provider, &*provider.driver, &**provider.name(), &*model.slug];
    let rated = fields.iter().zip(0..).filter_map(|(field, place)| {
        let field = field.to_lowercase();
        let found = field.find(word)?;
        let begins_word = found == 0 || !field[..found].ends_with(char::is_alphanumeric);
        Some(
            place * 10
                + if found == 0 {
                    0
                } else if begins_word {
                    2
                } else {
                    6
                },
        )
    });
    rated.min()
}

fn is_fast_tier(level: &Level) -> bool {
    matches!(&*level.id, "fast" | "priority" | "ultrafast") || matches!(&*level.label, "Fast" | "Ultrafast")
}

impl Choice {
    fn is_reasoning(&self) -> bool {
        self.role.as_deref() == Some("reasoning") || REASONING.contains(&&*self.id)
    }

    fn chosen<'a>(&'a self, selection: &'a ModelSelection) -> &'a Value {
        selection
            .options
            .iter()
            .find(|option| *option.id == *self.id)
            .map_or(&self.current_value, |option| &option.value)
    }

    fn is_on(&self, selection: &ModelSelection) -> bool {
        self.chosen(selection).as_bool() == Some(true)
    }

    /// The chosen level, or the one that counts without a choice.
    fn level(&self, selection: &ModelSelection) -> Option<&Level> {
        match self.chosen(selection).as_str() {
            Some(id) => self.options.iter().find(|level| *level.id == *id),
            None => {
                let default = (&*self.id == "variant").then_some(DEFAULT_VARIANT);
                self.options.iter().find(|level| default.map_or(level.is_default, |default| *level.id == *default))
            }
        }
    }

    /// The name of the level, also of one that is not in the list.
    fn label(&self, selection: &ModelSelection) -> Option<String> {
        let unknown = || self.chosen(selection).as_str().map(effort_name);
        self.level(selection).map(|level| level.label.to_string()).or_else(unknown)
    }

    fn entries(&self, selection: &ModelSelection) -> Vec<Entry> {
        let chosen = self.level(selection).map(|level| &level.id);
        let levels = self.options.iter().filter(|level| {
            let is_word = self.prompt_injected_values.iter().any(|value| **value == *level.id);
            !is_word || chosen == Some(&level.id)
        });
        let entry = |level: &Level| Entry {
            label: level.label.clone(),
            is_default: level.is_default,
            is_chosen: chosen == Some(&level.id),
            value: (*level.id).into(),
        };
        levels.map(entry).collect()
    }
}

impl ModelSelection {
    /// The same model with another option.
    pub fn with(&self, id: &Arc<str>, value: Value) -> Self {
        let mut selection = self.clone();
        match selection.options.iter_mut().find(|option| option.id == *id) {
            Some(option) => option.value = value,
            None => selection.options.push(ModelOption { id: id.clone(), value }),
        }
        selection
    }
}

/// Reads as "Opus 5.6" for `claude-opus-5-6` and "GPT-5.5 Codex" for `gpt-5.5-codex`.
pub fn model_name(slug: &str) -> String {
    let slug = slug.rsplit('/').next().unwrap_or(slug);
    let slug = slug.split('[').next().unwrap_or(slug);
    let slug = slug.strip_prefix("claude-").unwrap_or(slug);
    let mut words: Vec<String> = Vec::new();
    for part in slug.split('-').filter(|part| !part.is_empty()) {
        let is_version = part.chars().all(|c| c.is_ascii_digit() || c == '.');
        match words.last_mut() {
            // Release dates are not part of the name.
            _ if is_version && part.len() >= 6 => {}
            Some(last) if last == "GPT" => last.push_str(&format!("-{part}")),
            Some(last) if is_version && last.ends_with(|c: char| c.is_ascii_digit()) => {
                last.push_str(&format!(".{part}"))
            }
            _ if part == "gpt" => words.push("GPT".into()),
            _ => {
                let mut letters = part.chars();
                words.push(letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default());
            }
        }
    }
    words.join(" ")
}

/// Reads as "Extra High" for `xhigh`.
pub fn effort_name(value: &str) -> String {
    match value {
        "xhigh" => "Extra High".into(),
        "default" => "Default".into(),
        _ => {
            let mut letters = value.chars();
            letters.next().map(|c| c.to_uppercase().chain(letters).collect()).unwrap_or_default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn selection(model: &str, options: &str) -> ModelSelection {
        serde_json::from_str(&format!(r#"{{"instanceId":"claude","model":"{model}","options":{options}}}"#)).unwrap()
    }

    #[test]
    fn listed_models_know_their_defaults() {
        let models = Models::parse(
            r#"{"cwd":"/","providers":[{"instanceId":"other"},{"instanceId":"claude","driver":"claudeAgent","models":[
                {"slug":"claude-opus-5-6","name":"Claude Opus 5.6","capabilities":{"optionDescriptors":[
                    {"id":"effort","type":"select","options":[{"id":"medium","label":"Medium","isDefault":true},{"id":"max","label":"Max"}]},
                    {"id":"contextWindow","type":"select","options":[{"id":"200k","label":"200k"},{"id":"1m","label":"1M","isDefault":true}]},
                    {"id":"fastMode","type":"boolean"},{"id":"ultracode","type":"boolean"}]}},
                {"slug":"pickle","name":"Large Pickle","shortName":"Pickle","capabilities":{"optionDescriptors":[
                    {"id":"variant","type":"select","currentValue":"t3:default",
                        "options":[{"id":"t3:default","label":"Default"},{"id":"high","label":"High","isDefault":true}]}]}},
                {"slug":"plain","name":"Plain","capabilities":null}]}]}"#,
        )
        .unwrap();
        let label = |model, options| {
            let Label { name, effort, is_fast, has_workflows, context } = models.label(&selection(model, options));
            (name, effort.unwrap_or_default(), context.unwrap_or_default(), is_fast, has_workflows)
        };
        let expected = |name: &str, effort: &str, context: &str| {
            (name.to_owned(), effort.to_owned(), context.to_owned(), false, false)
        };
        assert_eq!(label("claude-opus-5-6", "null"), expected("Opus 5.6", "Medium", "1M"));
        assert_eq!(label("claude-opus-5-6", r#"[{"id":"effort","value":"max"}]"#), expected("Opus 5.6", "Max", "1M"));
        assert_eq!(label("claude-opus-5-6", r#"[{"id":"effort","value":"xhigh"}]"#).1, "Extra High");
        let (.., is_fast, has_workflows) = label("claude-opus-5-6", r#"[{"id":"fastMode","value":true}]"#);
        assert!(is_fast && !has_workflows);
        assert_eq!(label("pickle", "[]"), expected("Pickle", "Default", ""));
        assert_eq!(label("plain", "[]"), expected("Plain", "", ""));
        assert_eq!(label("claude-haiku-5-5", r#"[{"id":"effort","value":"low"}]"#), expected("Haiku 5.5", "Low", ""));
    }

    #[test]
    fn names_models() {
        assert_eq!(model_name("claude-opus-5-6"), "Opus 5.6");
        assert_eq!(model_name("claude-haiku-5-5-20260101"), "Haiku 5.5");
        assert_eq!(model_name("claude-opus-5-6[1m]"), "Opus 5.6");
        assert_eq!(model_name("gpt-5.5-codex"), "GPT-5.5 Codex");
        assert_eq!(model_name("anthropic/claude-sonnet-5-6"), "Sonnet 5.6");
        assert_eq!(effort_name("xhigh"), "Extra High");
        assert_eq!(effort_name("max"), "Max");
    }

    fn configuration() -> Models {
        Models::parse(
            r#"{"providers":[
                {"instanceId":"codex","driver":"codex","displayName":"Codex","enabled":true,"installed":false,"status":"error","message":"Not installed","models":[]},
                {"instanceId":"claude","driver":"claudeAgent","displayName":"Claude","enabled":true,"installed":true,"status":"ready","models":[
                    {"slug":"sonnet","name":"Claude Sonnet 5.6","capabilities":{"optionDescriptors":[
                        {"id":"effort","label":"Reasoning","type":"select","promptInjectedValues":["ultrathink"],"options":[
                            {"id":"low","label":"Low"},{"id":"high","label":"High","isDefault":true},{"id":"ultrathink","label":"Ultrathink"}]}]}},
                    {"slug":"secret","name":"Secret"},
                    {"slug":"opus","name":"Claude Opus 5.6","badge":"new","isDefault":true,"capabilities":{"optionDescriptors":[
                        {"id":"effort","label":"Reasoning","type":"select","options":[{"id":"high","label":"High","isDefault":true},{"id":"max","label":"Max"}]},
                        {"id":"contextWindow","label":"Context","type":"select","options":[{"id":"1m","label":"1M","isDefault":true}]},
                        {"id":"ultracode","label":"Ultracode","type":"boolean"},{"id":"fastMode","label":"Fast","type":"boolean"},
                        {"id":"thinkaloud","label":"Think aloud","type":"boolean","currentValue":true}]}}]},
                {"instanceId":"open","driver":"opencode","displayName":"OpenCode","status":"ready","models":[
                    {"slug":"opus-x","name":"Opus X","subProvider":"Zen","capabilities":{"optionDescriptors":[
                        {"id":"serviceTier","label":"Tier","type":"select","options":[{"id":"default","label":"Standard","isDefault":true},{"id":"priority","label":"Fast"}]}]}}]},
                {"instanceId":"off","driver":"pi","enabled":false,"models":[{"slug":"opus-off","name":"Opus Off"}]}],
              "scratchWorkspaceRoot":"/home/scratch","settings":{"favorites":[{"provider":"open","model":"opus-x"}],
                "providerModelPreferences":{"claude":{"hiddenModels":["secret"],"modelOrder":["opus"]}},
                "newWorktreesStartFromOrigin":true,"projectSettingsFolded":true,"defaultRuntimeMode":"auto","defaultModelSelection":null,"defaultThreadEnvMode":null,
                "projectSettingsOverrides":{"own":{"defaultThreadEnvMode":"worktree","defaultRuntimeMode":"approval-required",
                    "defaultModelSelection":{"instanceId":"claude","model":"sonnet"}}}}}"#,
        )
        .unwrap()
    }

    fn project(id: &str) -> Project {
        serde_json::from_str(&format!(
            r#"{{"id":"{id}","title":"P","defaultThreadEnvMode":"worktree","defaultModelSelection":{{"instanceId":"open","model":"opus-x"}}}}"#
        ))
        .unwrap()
    }

    #[test]
    fn providers_keep_the_users_order() {
        let models = configuration();
        let shown: Vec<_> = models.providers().map(|provider| (&*provider.id, provider.is_ready())).collect();
        assert_eq!(shown, [("codex", false), ("claude", true), ("open", true)]);
        assert_eq!(models.provider("codex").unwrap().problem().map(|problem| &**problem), Some("Not installed"));
        let claude = models.provider("claude").unwrap();
        let slugs: Vec<&str> = claude.models.iter().map(|model| &*model.slug).collect();
        assert_eq!(slugs, ["opus", "sonnet"]);
        assert!(claude.models[0].is_new() && !claude.models[1].is_new());
    }

    #[test]
    fn models_are_found_by_what_people_type() {
        let models = configuration();
        let search = |query: &str| -> Vec<String> {
            models.search(query).into_iter().map(|(_, model)| model.slug.to_string()).collect()
        };
        // Favorites go first, but not before a better match.
        assert_eq!(search("opus"), ["opus-x", "opus"]);
        assert_eq!(search("Claude Opus 5.6"), ["opus"]);
        assert_eq!(search("5.6 claude"), ["opus", "sonnet"]);
        assert_eq!(search("zen"), ["opus-x"]);
        assert!(search("opus llama").is_empty());
    }

    #[test]
    fn options_survive_a_change_of_model_if_they_can() {
        let models = configuration();
        let claude = models.provider("claude").unwrap();
        let [opus, sonnet] = &claude.models[..] else { panic!("two models") };
        let max = models
            .choose(claude, opus, None)
            .with(&"effort".into(), "max".into())
            .with(&"fastMode".into(), true.into());
        assert_eq!(models.label(&max).effort.as_deref(), Some("Max"));
        assert_eq!(models.choose(claude, sonnet, Some(&max)).options, []);
        let high = max.with(&"effort".into(), "high".into());
        assert_eq!(models.choose(claude, sonnet, Some(&high)).options.len(), 1);

        let controls = models.controls(&max);
        let effort = controls.effort.unwrap();
        assert_eq!((&*effort.choice.label, effort.levels.len()), ("Reasoning", 2));
        assert!(effort.levels[0].is_default && effort.levels[1].is_chosen);
        assert!(controls.speed.unwrap().levels[1].is_chosen);
        assert_eq!(controls.workflows.map(|switch| switch.is_on), Some(false));
        assert_eq!((controls.others.len(), controls.switches[0].is_on), (1, true));
        // Words that go into the prompt are no level.
        let sonnet = models.choose(claude, sonnet, None);
        assert_eq!(models.controls(&sonnet).effort.unwrap().levels.len(), 2);

        let open = models.provider("open").unwrap();
        let slow = models.choose(open, &open.models[0], None);
        assert!(!models.label(&slow).is_fast);
        assert!(models.label(&slow.with(&"serviceTier".into(), "priority".into())).is_fast);
    }

    #[test]
    fn new_threads_start_as_the_settings_say() {
        let models = configuration();
        let start = |project, last| models.first_choice(project, last).map(|selection| selection.model.to_string());
        let (own, other) = (project("own"), project("other"));
        let last = selection("opus", "[]");
        assert_eq!(start(Some(&own), Some(&last)).as_deref(), Some("sonnet"));
        // Its own choice moved to the overrides, where it no longer is.
        assert_eq!(start(Some(&other), Some(&last)).as_deref(), Some("opus"));
        // Codex is not there, so the first model that works is used.
        let gone = ModelSelection { instance_id: "codex".into(), ..last.clone() };
        assert_eq!(start(None, Some(&gone)).as_deref(), Some("opus"));
        assert_eq!(Models::default().first_choice(None, Some(&gone)), Some(gone));
        assert_eq!(Models::default().first_choice(None, None), None);

        assert!(models.prefers_worktree(&own, Some(false)));
        assert!(!models.prefers_worktree(&other, None) && models.prefers_worktree(&other, Some(true)));
        assert_eq!((&*models.runtime_mode(&own), &*models.runtime_mode(&other)), ("approval-required", "auto"));
        assert!(models.starts_from_origin());
        let scratch = Project { workspace_root: "/home/scratch/".into(), ..own.clone() };
        assert!(models.is_scratch(&scratch) && !models.is_scratch(&own));
        assert_eq!(&*Models::default().runtime_mode(&own), "full-access");
    }
}
