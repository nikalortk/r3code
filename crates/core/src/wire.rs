//! Effect RPC over a WebSocket: JSON frames, each one message or an array of them.

use std::borrow::Cow;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;

#[derive(Serialize)]
#[serde(tag = "_tag")]
pub enum ClientMessage<'a, P: Serialize> {
    Request {
        id: &'a str,
        tag: &'a str,
        payload: P,
        headers: [(); 0],
    },
    #[serde(rename_all = "camelCase")]
    Ack {
        request_id: &'a str,
    },
    #[serde(rename_all = "camelCase")]
    Interrupt {
        request_id: &'a str,
    },
    Ping,
}

impl<P: Serialize> ClientMessage<'_, P> {
    pub fn encode(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Encodes the messages that carry no payload.
pub fn control(message: &ClientMessage<'_, ()>) -> String {
    message.encode()
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerMessage<'a> {
    #[serde(rename = "_tag", borrow)]
    pub tag: Cow<'a, str>,
    #[serde(default, borrow)]
    pub request_id: Option<Cow<'a, str>>,
    /// A stream's items.
    #[serde(default, borrow)]
    pub values: Vec<&'a RawValue>,
    #[serde(default, borrow)]
    pub exit: Option<&'a RawValue>,
    #[serde(default, borrow)]
    pub defect: Option<&'a RawValue>,
}

/// Splits one frame into its messages.
pub fn decode(frame: &str) -> serde_json::Result<Vec<ServerMessage<'_>>> {
    if frame.trim_start().starts_with('[') {
        serde_json::from_str(frame)
    } else {
        Ok(vec![serde_json::from_str(frame)?])
    }
}

/// How a request ended.
#[derive(Debug, PartialEq)]
pub enum Exit<'a> {
    Success(Option<&'a str>),
    /// The first failure's tag and message, or what little the server said.
    Failure {
        tag: String,
        message: String,
        /// What kind of failure it was, if the server has names for them.
        kind: Option<String>,
    },
    Interrupted,
}

pub fn decode_exit(exit: &RawValue) -> Exit<'_> {
    #[derive(Deserialize)]
    struct Raw<'a> {
        #[serde(rename = "_tag", borrow)]
        tag: Cow<'a, str>,
        #[serde(default, borrow)]
        value: Option<&'a RawValue>,
        #[serde(default, borrow)]
        cause: Option<&'a RawValue>,
    }
    #[derive(Deserialize)]
    struct Cause {
        #[serde(rename = "_tag")]
        tag: String,
        #[serde(default)]
        error: serde_json::Value,
        #[serde(default)]
        defect: serde_json::Value,
    }
    let Ok(raw) = serde_json::from_str::<Raw>(exit.get()) else {
        let message = "The server's answer was not understood".into();
        return Exit::Failure { tag: "Unreadable".into(), message, kind: None };
    };
    if raw.tag == "Success" {
        return Exit::Success(raw.value.map(RawValue::get));
    }
    let causes = raw.cause.map(RawValue::get).unwrap_or("[]");
    let causes: Vec<Cause> = serde_json::from_str(causes)
        .or_else(|_| serde_json::from_str(causes).map(|cause| vec![cause]))
        .unwrap_or_default();
    let Some(cause) = causes.iter().find(|cause| cause.tag != "Interrupt") else {
        return Exit::Interrupted;
    };
    let detail = if cause.error.is_null() { &cause.defect } else { &cause.error };
    let field = |name: &str| detail.get(name).and_then(|value| value.as_str());
    Exit::Failure {
        tag: field("_tag").unwrap_or(&cause.tag).to_owned(),
        message: field("message")
            .or_else(|| field("detail"))
            .or_else(|| detail.as_str())
            .unwrap_or("The request failed")
            .to_owned(),
        kind: field("failure").map(str::to_owned),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_requests_like_the_effect_client() {
        let request = ClientMessage::Request {
            id: "7",
            tag: "orchestration.subscribeShell",
            payload: serde_json::json!({}),
            headers: [],
        };
        assert_eq!(
            request.encode(),
            r#"{"_tag":"Request","id":"7","tag":"orchestration.subscribeShell","payload":{},"headers":[]}"#
        );
        assert_eq!(control(&ClientMessage::Ack { request_id: "7" }), r#"{"_tag":"Ack","requestId":"7"}"#);
        assert_eq!(control(&ClientMessage::Ping), r#"{"_tag":"Ping"}"#);
    }

    #[test]
    fn decodes_single_and_batched_frames() {
        let one = decode(r#"{"_tag":"Chunk","requestId":"1","values":[{"kind":"synchronized"},2]}"#).unwrap();
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].values[0].get(), r#"{"kind":"synchronized"}"#);
        let batch = decode(r#" [{"_tag":"Pong"},{"_tag":"Exit","requestId":"1","exit":{"_tag":"Success"}}]"#).unwrap();
        assert_eq!(batch[0].tag, "Pong");
        assert_eq!(decode_exit(batch[1].exit.unwrap()), Exit::Success(None));
        assert!(decode("nope").is_err());
    }

    #[test]
    fn reads_failures() {
        let raw = |text: &str| RawValue::from_string(text.into()).unwrap();
        let failure = |tag: &str, message: &str, kind: Option<&str>| Exit::Failure {
            tag: tag.into(),
            message: message.into(),
            kind: kind.map(Into::into),
        };
        let failed = raw(
            r#"{"_tag":"Failure","cause":[{"_tag":"Fail","error":{"_tag":"NotFound","message":"No such thread"}}]}"#,
        );
        assert_eq!(decode_exit(&failed), failure("NotFound", "No such thread", None));
        let failed = raw(
            r#"{"_tag":"Failure","cause":[{"_tag":"Fail","error":{"_tag":"E","failure":"binary_file","message":"No"}}]}"#,
        );
        assert_eq!(decode_exit(&failed), failure("E", "No", Some("binary_file")));
        let interrupted = raw(r#"{"_tag":"Failure","cause":[{"_tag":"Interrupt","fiberId":3}]}"#);
        assert_eq!(decode_exit(&interrupted), Exit::Interrupted);
        let defect = raw(r#"{"_tag":"Failure","cause":[{"_tag":"Die","defect":"boom"}]}"#);
        assert_eq!(decode_exit(&defect), failure("Die", "boom", None));
    }
}
