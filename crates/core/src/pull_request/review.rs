//! What the user wrote about a pull request and did not send yet.

use std::sync::Arc;

use super::{
    change::{Kind, LineComment},
    model::Verdict,
};

/// A review that is being written. It waits until the user submits it.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Review {
    pub comments: Vec<LineComment>,
}

impl Review {
    /// Turns it into the request that submits it. Without a word, only an approval makes sense.
    pub fn submit(&self, verdict: Verdict, body: &str, head: Option<Arc<str>>) -> Option<Kind> {
        let body = body.trim_end();
        let is_empty = body.trim().is_empty();
        let says_something = match verdict {
            Verdict::Approve => true,
            _ => !is_empty || !self.comments.is_empty(),
        };
        let body = if is_empty { "" } else { body };
        says_something.then(|| Kind::Review { verdict, body: body.into(), comments: self.comments.clone(), head })
    }
}

#[cfg(test)]
mod tests {
    use super::super::diff::Line;
    use super::*;

    #[test]
    fn a_review_has_to_say_something() {
        let mut review = Review::default();
        assert!(review.submit(Verdict::Comment, " \n", None).is_none());
        assert!(review.submit(Verdict::RequestChanges, "", None).is_none());
        assert!(review.submit(Verdict::Approve, "", None).is_some());
        assert!(review.submit(Verdict::Comment, "Nice", None).is_some());
        review.comments.push(LineComment {
            path: "a".into(),
            old_path: None,
            line: Line { old: None, new: Some(1) },
            body: "b".into(),
        });
        assert!(review.submit(Verdict::Comment, "", None).is_some());
    }
}
