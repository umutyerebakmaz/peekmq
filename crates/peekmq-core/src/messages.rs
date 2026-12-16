//! Publishing a message and reading messages through the Management API.
//!
//! Reading here is the Management UI's "Get messages": the broker consumes
//! each message and requeues it. That sets the redelivered flag and can
//! change the order, so the app warns and asks before calling
//! [`get_messages`]. Side-effect-free peeking (stream offsets, a temporary
//! queue) comes later.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::{Api, segment};
use crate::{ConnectionProfile, CoreError, QueueKey};

/// How a payload is written in the form and sent to the broker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PayloadEncoding {
    /// UTF-8 text, sent as is.
    Text,
    /// Binary data written as Base64.
    Base64,
}

/// What the "Publish message" form collects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutgoingMessage {
    pub vhost: String,
    /// Empty for the default exchange, which routes by queue name.
    pub exchange: String,
    pub routing_key: String,
    pub payload: String,
    pub encoding: PayloadEncoding,
    /// `delivery_mode` 2: written to disk by durable queues.
    pub persistent: bool,
    pub content_type: Option<String>,
    /// `name: value` lines, one header per line.
    pub headers: String,
}

/// Why the publish form cannot be sent yet.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MessageInputError {
    #[error("the payload is not valid Base64")]
    InvalidBase64,
    #[error("header line {0} is not `name: value`")]
    InvalidHeader(usize),
    #[error("choose how many messages to get (1 to {MAX_GET})")]
    InvalidCount,
}

/// The most messages one "Get messages" reads; the Management UI's own form
/// has no limit, but each one is consumed and requeued.
pub const MAX_GET: u32 = 100;

/// Bodies longer than this are cut by the broker before they are sent back.
pub const TRUNCATE_BYTES: usize = 50_000;

impl OutgoingMessage {
    /// Parses the header lines; empty lines are skipped.
    pub fn header_map(&self) -> Result<Map<String, Value>, MessageInputError> {
        let mut headers = Map::new();
        for (ix, line) in self.headers.lines().enumerate() {
            if line.trim().is_empty() {
                continue;
            }
            let (name, value) = line
                .split_once(':')
                .ok_or(MessageInputError::InvalidHeader(ix + 1))?;
            let name = name.trim();
            if name.is_empty() {
                return Err(MessageInputError::InvalidHeader(ix + 1));
            }
            headers.insert(name.to_string(), json!(value.trim()));
        }
        Ok(headers)
    }

    pub fn validate(&self) -> Result<(), MessageInputError> {
        if self.encoding == PayloadEncoding::Base64 && BASE64.decode(self.payload.trim()).is_err() {
            return Err(MessageInputError::InvalidBase64);
        }
        self.header_map().map(drop)
    }

    /// The `POST /api/exchanges/{vhost}/{exchange}/publish` body.
    pub fn body(&self) -> Result<Value, MessageInputError> {
        self.validate()?;
        let mut properties = Map::new();
        properties.insert(
            "delivery_mode".into(),
            json!(if self.persistent { 2 } else { 1 }),
        );
        if let Some(content_type) = self.content_type.as_deref().map(str::trim)
            && !content_type.is_empty()
        {
            properties.insert("content_type".into(), json!(content_type));
        }
        let headers = self.header_map()?;
        if !headers.is_empty() {
            properties.insert("headers".into(), Value::Object(headers));
        }
        let (payload, encoding) = match self.encoding {
            PayloadEncoding::Text => (self.payload.clone(), "string"),
            PayloadEncoding::Base64 => (self.payload.trim().to_string(), "base64"),
        };
        Ok(json!({
            "properties": properties,
            "routing_key": self.routing_key,
            "payload": payload,
            "payload_encoding": encoding,
        }))
    }
}

/// The API names the default exchange `amq.default` in paths.
fn exchange_segment(exchange: &str) -> String {
    if exchange.is_empty() {
        "amq.default".into()
    } else {
        segment(exchange)
    }
}

#[derive(Deserialize)]
struct Routed {
    routed: bool,
}

/// Publishes one message. `Ok(false)` means the broker accepted it but no
/// queue matched, so the message was dropped.
pub async fn publish_message(
    profile: &ConnectionProfile,
    message: &OutgoingMessage,
) -> Result<bool, CoreError> {
    let body = message.body()?;
    let path = format!(
        "exchanges/{}/{}/publish",
        segment(&message.vhost),
        exchange_segment(&message.exchange)
    );
    let routed: Routed = Api::new(profile)?.post_json(&path, &body).await?;
    Ok(routed.routed)
}

/// One message as "Get messages" returned it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadMessage {
    /// The body as text, or Base64 when it is not valid UTF-8.
    pub payload: String,
    pub encoding: PayloadEncoding,
    /// The full body size; `payload` is cut at [`TRUNCATE_BYTES`].
    pub payload_bytes: u64,
    pub redelivered: bool,
    /// Empty for the default exchange.
    pub exchange: String,
    pub routing_key: String,
    /// Messages left in the queue after this one was read.
    pub remaining: u64,
    /// Basic properties other than headers, sorted, as `(name, value)`.
    pub properties: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
}

impl ReadMessage {
    pub fn truncated(&self) -> bool {
        self.payload_bytes as usize > TRUNCATE_BYTES
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiMessage {
    payload: String,
    payload_encoding: String,
    payload_bytes: u64,
    redelivered: bool,
    exchange: String,
    routing_key: String,
    message_count: u64,
    /// An object, or `[]` when the message has no properties.
    properties: Value,
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn read_message(m: ApiMessage) -> ReadMessage {
    let mut properties = Vec::new();
    let mut headers = Vec::new();
    if let Value::Object(map) = m.properties {
        for (name, value) in map {
            match (name.as_str(), value) {
                ("headers", Value::Object(h)) => {
                    headers = h.iter().map(|(k, v)| (k.clone(), show(v))).collect();
                }
                (_, value) => properties.push((name, show(&value))),
            }
        }
    }
    properties.sort();
    headers.sort();
    ReadMessage {
        payload: m.payload,
        encoding: if m.payload_encoding == "base64" {
            PayloadEncoding::Base64
        } else {
            PayloadEncoding::Text
        },
        payload_bytes: m.payload_bytes,
        redelivered: m.redelivered,
        exchange: m.exchange,
        routing_key: m.routing_key,
        remaining: m.message_count,
        properties,
        headers,
    }
}

/// Reads up to `count` messages from the head of the queue.
///
/// **Not side-effect free**: each message is consumed and requeued, which
/// marks it redelivered and may change its position. Ask before calling.
pub async fn get_messages(
    profile: &ConnectionProfile,
    key: &QueueKey,
    count: u32,
) -> Result<Vec<ReadMessage>, CoreError> {
    if !(1..=MAX_GET).contains(&count) {
        return Err(MessageInputError::InvalidCount.into());
    }
    let path = format!("queues/{}/{}/get", segment(&key.vhost), segment(&key.name));
    let body = json!({
        "count": count,
        "ackmode": "ack_requeue_true",
        "encoding": "auto",
        "truncate": TRUNCATE_BYTES,
    });
    let messages: Vec<ApiMessage> = Api::new(profile)?.post_json(&path, &body).await?;
    Ok(messages.into_iter().map(read_message).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(payload: &str) -> OutgoingMessage {
        OutgoingMessage {
            vhost: "/".into(),
            exchange: String::new(),
            routing_key: "orders".into(),
            payload: payload.into(),
            encoding: PayloadEncoding::Text,
            persistent: true,
            content_type: None,
            headers: String::new(),
        }
    }

    #[test]
    fn publish_body_has_only_what_was_set() {
        let mut m = text("{\"id\":1}");
        m.content_type = Some(" application/json ".into());
        m.headers = "x-tenant: acme\n\n trace :  abc ".into();
        assert_eq!(
            m.body().unwrap(),
            json!({
                "properties": {
                    "delivery_mode": 2,
                    "content_type": "application/json",
                    "headers": { "x-tenant": "acme", "trace": "abc" }
                },
                "routing_key": "orders",
                "payload": "{\"id\":1}",
                "payload_encoding": "string"
            })
        );

        let mut transient = text("x");
        transient.persistent = false;
        assert_eq!(
            transient.body().unwrap()["properties"],
            json!({ "delivery_mode": 1 })
        );
    }

    #[test]
    fn rejects_bad_base64_and_headers() {
        let mut m = text("not base64!");
        m.encoding = PayloadEncoding::Base64;
        assert_eq!(m.validate(), Err(MessageInputError::InvalidBase64));
        m.payload = " AAEC/w== ".into();
        assert_eq!(m.body().unwrap()["payload"], json!("AAEC/w=="));

        let mut h = text("x");
        h.headers = "ok: 1\nno colon here".into();
        assert_eq!(h.validate(), Err(MessageInputError::InvalidHeader(2)));
        h.headers = ": value".into();
        assert_eq!(h.validate(), Err(MessageInputError::InvalidHeader(1)));
    }

    #[test]
    fn default_exchange_is_amq_default_in_paths() {
        assert_eq!(exchange_segment(""), "amq.default");
        assert_eq!(exchange_segment("my ex"), "my%20ex");
    }

    #[test]
    fn reads_messages_with_and_without_properties() {
        let with: ApiMessage = serde_json::from_value(json!({
            "payload_bytes": 7, "redelivered": false, "exchange": "", "routing_key": "q1",
            "message_count": 1,
            "properties": {"delivery_mode": 2, "headers": {"a": 1}, "content_type": "application/json"},
            "payload": "{\"x\":1}", "payload_encoding": "string"
        }))
        .unwrap();
        let m = read_message(with);
        assert_eq!(m.encoding, PayloadEncoding::Text);
        assert_eq!(m.remaining, 1);
        assert_eq!(
            m.properties,
            [
                ("content_type".to_string(), "application/json".to_string()),
                ("delivery_mode".to_string(), "2".to_string())
            ]
        );
        assert_eq!(m.headers, [("a".to_string(), "1".to_string())]);
        assert!(!m.truncated());

        // The API sends `"properties": []` when there are none.
        let without: ApiMessage = serde_json::from_value(json!({
            "payload_bytes": 60000, "redelivered": true, "exchange": "", "routing_key": "q1",
            "message_count": 0, "properties": [], "payload": "AAEC/w==", "payload_encoding": "base64"
        }))
        .unwrap();
        let m = read_message(without);
        assert_eq!(m.encoding, PayloadEncoding::Base64);
        assert!(m.properties.is_empty() && m.headers.is_empty());
        assert!(m.redelivered && m.truncated());
    }
}
