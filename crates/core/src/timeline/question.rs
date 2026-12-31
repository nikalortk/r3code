//! What the agent asked the user, and what they answered.

use std::sync::Arc;

use serde_json::Value;

use crate::model::{Attachment, Question, QuestionAnswer, UserInputRequest};

/// A question with its answer.
#[derive(Clone, Debug, PartialEq)]
pub struct Answered {
    pub question: Option<Arc<str>>,
    /// Empty when the user only attached files.
    pub answer: String,
    pub files: Vec<Arc<str>>,
}

/// Everything the user answered, in the order it was asked.
pub fn answered(input: &UserInputRequest) -> Vec<Answered> {
    let Some(given) = &input.question_answer else {
        return Vec::new();
    };
    let mut ids: Vec<&str> = Vec::new();
    let known = [&given.question_text_by_id, &given.answers, &given.attachments_by_question_id];
    for id in known.into_iter().filter_map(Value::as_object).flat_map(|fields| fields.keys()) {
        if !ids.contains(&id.as_str()) {
            ids.push(id);
        }
    }
    ids.into_iter()
        .map(|id| {
            let question = input.questions.iter().find(|question| question.id.as_deref() == Some(id));
            let files = files(given, id);
            Answered {
                question: given.question_text_by_id.get(id).and_then(Value::as_str).map(Into::into),
                answer: answer(given.answers.get(id), question, &files),
                files: files.into_iter().map(|file| file.name).collect(),
            }
        })
        .collect()
}

/// All questions in one line.
pub fn questions_line(given: &QuestionAnswer) -> String {
    let questions = given.question_text_by_id.as_object().into_iter().flat_map(|questions| questions.values());
    join(questions.filter_map(Value::as_str).map(one_line), " · ")
}

/// All answers in one line, or the names of the files when that is all there is.
pub fn answers_line(input: &UserInputRequest) -> String {
    let answered = answered(input);
    let answers = join(answered.iter().map(|answered| one_line(&answered.answer)), " · ");
    if answers.is_empty() {
        join(answered.iter().flat_map(|answered| &answered.files).map(|name| one_line(name)), ", ")
    } else {
        answers
    }
}

fn answer(value: Option<&Value>, question: Option<&Question>, files: &[Attachment]) -> String {
    let is_optional_choice = question.is_some_and(|question| question.multi_select && !question.required);
    match value {
        Some(Value::Array(chosen)) if chosen.is_empty() && is_optional_choice => "None selected".into(),
        Some(value) => without_paths(text(value, question), files),
        None => String::new(),
    }
}

fn text(value: &Value, question: Option<&Question>) -> String {
    match value {
        Value::String(value) => {
            let mut options = question.into_iter().flat_map(|question| &question.options);
            let option = options.find(|option| option.value.as_deref() == Some(value));
            option.map_or_else(|| value.trim().to_owned(), |option| option.label.to_string())
        }
        Value::Array(values) => join(values.iter().map(|value| text(value, question)), ", "),
        Value::Object(fields) => fields.get("answers").map(|value| text(value, question)).unwrap_or_default(),
        _ => String::new(),
    }
}

fn files(given: &QuestionAnswer, id: &str) -> Vec<Attachment> {
    let files = given.attachments_by_question_id.get(id);
    files.and_then(|files| serde_json::from_str(&files.to_string()).ok()).unwrap_or_default()
}

/// The server ends an answer with a line for each file, which tells the agent where it is.
fn without_paths(answer: String, files: &[Attachment]) -> String {
    let mut kept = answer.as_str();
    for file in files.iter().rev() {
        let start = kept.rfind('\n').map_or(0, |end| end + 1);
        let line = format!("Attached {} \"{}\": ", file.kind, file.name);
        if !kept[start..].starts_with(&line) {
            return answer;
        }
        kept = kept[..start].trim_end_matches('\n');
    }
    kept.trim_end().trim_end_matches(',').to_owned()
}

fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn join(parts: impl Iterator<Item = String>, separator: &str) -> String {
    parts.filter(|part| !part.is_empty()).collect::<Vec<_>>().join(separator)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(fields: &str) -> UserInputRequest {
        serde_json::from_str(&format!("{{{fields}}}")).unwrap()
    }

    #[test]
    fn answers_name_what_was_chosen() {
        let input = input(
            r#""questions":[
                {"id":"a","question":"Which database?","options":[{"label":"SQLite (Recommended)","value":"sqlite"}]},
                {"id":"b","question":"Which extras?","multiSelect":true,"options":[{"label":"Search"},{"label":"Backups"}]},
                {"id":"c","question":"Anything else?","multiSelect":true,"options":[]}
            ],"questionAnswer":{
                "questionTextById":{"a":"Which database?","b":"Which\n extras?","c":"Anything else?"},
                "answers":{"a":"sqlite","b":["Search","Backups"],"c":[]}
            }"#,
        );
        assert_eq!(
            questions_line(input.question_answer.as_ref().unwrap()),
            "Which database? · Which extras? · Anything else?"
        );
        assert_eq!(answers_line(&input), "SQLite (Recommended) · Search, Backups · None selected");
        assert_eq!(answered(&input)[1].question.as_deref(), Some("Which\n extras?"));
    }

    #[test]
    fn attached_files_show_by_name() {
        let file = r#""attachmentsByQuestionId":{"a":[{"type":"image","id":"id-1","name":"screen.png"}]}"#;
        let answer = |text: &str| {
            let text = serde_json::to_string(text).unwrap();
            input(&format!(
                r#""questionAnswer":{{"questionTextById":{{"a":"Where?"}},"answers":{{"a":{text}}},{file}}}"#
            ))
        };
        let path = r#"Attached image "screen.png": "/files/id-1.png""#;
        assert_eq!(answers_line(&answer(path)), "screen.png");
        assert_eq!(answers_line(&answer(&format!("Top left\n\n{path}"))), "Top left");
        assert_eq!(answers_line(&answer("Attached it")), "Attached it");
        assert_eq!(
            answered(&answer(path))[0],
            Answered { question: Some("Where?".into()), answer: String::new(), files: vec!["screen.png".into()] }
        );
    }
}
