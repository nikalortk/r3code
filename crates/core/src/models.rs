//! What models are called, and how hard they think.

use std::sync::Arc;

use rustc_hash::FxHashMap;
use serde::Deserialize;
use serde_json::Value;

use crate::model::{ModelSelection, nullable};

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

/// The models of every provider, as the server lists them.
#[derive(Debug, Default)]
pub struct Models(FxHashMap<Arc<str>, Vec<Model>>);

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Model {
    slug: Box<str>,
    name: Box<str>,
    short_name: Option<Box<str>>,
    #[serde(default, deserialize_with = "nullable")]
    capabilities: Capabilities,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Capabilities {
    option_descriptors: Vec<Choice>,
}

/// Something about a model that can be chosen.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Choice {
    id: Box<str>,
    #[serde(default)]
    current_value: Value,
    #[serde(default)]
    options: Vec<Level>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Level {
    id: Box<str>,
    label: Box<str>,
    #[serde(default)]
    is_default: bool,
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

impl Models {
    /// Reads the server's configuration.
    pub fn parse(raw: &str) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        struct Configuration {
            providers: Vec<Provider>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Provider {
            instance_id: Arc<str>,
            #[serde(default)]
            models: Vec<Model>,
        }
        let configuration: Configuration = serde_json::from_str(raw)?;
        Ok(Self(configuration.providers.into_iter().map(|provider| (provider.instance_id, provider.models)).collect()))
    }

    /// Describes a chosen model as well as possible, also when no provider lists it.
    pub fn label(&self, selection: &ModelSelection) -> Label {
        let models = self.0.get(&selection.instance_id);
        let Some(model) = models.and_then(|models| models.iter().find(|model| *model.slug == *selection.model)) else {
            let effort = selection.options.iter().find(|option| REASONING.contains(&&*option.id));
            let effort = effort.and_then(|option| option.value.as_str()).map(effort_name);
            return Label { name: model_name(&selection.model), effort, ..Label::default() };
        };
        let choices = &model.capabilities.option_descriptors;
        let is_on = |id: &str| {
            let choice = choices.iter().find(|choice| *choice.id == *id);
            choice.is_some_and(|choice| choice.chosen(selection).as_bool() == Some(true))
        };
        let effort = choices.iter().find(|choice| REASONING.contains(&&*choice.id) && !choice.options.is_empty());
        let context = choices.iter().find(|choice| &*choice.id == "contextWindow");
        Label {
            name: match &model.short_name {
                Some(name) => name.to_string(),
                None => model.name.strip_prefix("Claude ").unwrap_or(&model.name).to_owned(),
            },
            effort: effort.and_then(|choice| choice.label(selection)),
            is_fast: is_on("fastMode"),
            has_workflows: is_on("ultracode"),
            context: context.and_then(|choice| choice.label(selection)),
        }
    }
}

impl Choice {
    fn chosen<'a>(&'a self, selection: &'a ModelSelection) -> &'a Value {
        selection
            .options
            .iter()
            .find(|option| *option.id == *self.id)
            .map_or(&self.current_value, |option| &option.value)
    }

    /// The name of the chosen level, or of the one that counts without a choice.
    fn label(&self, selection: &ModelSelection) -> Option<String> {
        let level = match self.chosen(selection).as_str() {
            Some(id) => match self.options.iter().find(|level| *level.id == *id) {
                Some(level) => level,
                None => return Some(effort_name(id)),
            },
            None => {
                let default = (&*self.id == "variant").then_some(DEFAULT_VARIANT);
                self.options.iter().find(|level| default.map_or(level.is_default, |default| *level.id == *default))?
            }
        };
        Some(level.label.to_string())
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
}
