//! A message as JSON, for the clipboard and for files.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use serde_json::{Map, Value, json};

use crate::body::{BodyKind, render_body};

/// What is known about one message, borrowed from wherever it was read.
#[derive(Clone, Copy, Debug)]
pub struct MessageExport<'a> {
    /// Position in a stream.
    pub offset: Option<u64>,
    /// Empty for the default exchange.
    pub exchange: &'a str,
    pub routing_key: &'a str,
    pub redelivered: bool,
    pub properties: &'a [(String, String)],
    pub headers: &'a [(String, String)],
    pub body: &'a [u8],
    /// Size on the broker; larger than `body` when the broker cut it.
    pub size: u64,
}

impl MessageExport<'_> {
    /// Uses the Management API's names (`payload`, `payload_encoding`), so
    /// the result is familiar and easy to publish again from a script.
    pub fn to_json(&self) -> Value {
        let table = |pairs: &[(String, String)]| -> Map<String, Value> {
            pairs.iter().map(|(k, v)| (k.clone(), json!(v))).collect()
        };
        let (payload, encoding) = body_text(self.body);
        let mut out = Map::new();
        if let Some(offset) = self.offset {
            out.insert("offset".into(), json!(offset));
        }
        out.insert("exchange".into(), json!(self.exchange));
        out.insert("routing_key".into(), json!(self.routing_key));
        out.insert("redelivered".into(), json!(self.redelivered));
        out.insert("properties".into(), Value::Object(table(self.properties)));
        out.insert("headers".into(), Value::Object(table(self.headers)));
        out.insert("payload_bytes".into(), json!(self.size));
        if self.size > self.body.len() as u64 {
            out.insert("payload_truncated".into(), json!(true));
        }
        out.insert("payload_encoding".into(), json!(encoding));
        out.insert("payload".into(), json!(payload));
        Value::Object(out)
    }
}

/// The body unchanged when it is text, Base64 otherwise, and which of the
/// two (`string` or `base64`, as the Management API calls them).
pub fn body_text(body: &[u8]) -> (String, &'static str) {
    match std::str::from_utf8(body) {
        Ok(text) => (text.to_string(), "string"),
        Err(_) => (STANDARD.encode(body), "base64"),
    }
}

/// The file extension that fits a body.
pub fn body_extension(body: &[u8]) -> &'static str {
    match render_body(body).kind {
        BodyKind::Json => "json",
        BodyKind::Text | BodyKind::Empty => "txt",
        BodyKind::Binary => "bin",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn export(body: &[u8]) -> MessageExport<'_> {
        MessageExport {
            offset: None,
            exchange: "orders",
            routing_key: "order.created",
            redelivered: false,
            properties: &[],
            headers: &[],
            body,
            size: body.len() as u64,
        }
    }

    #[test]
    fn text_is_kept_as_written_and_binary_becomes_base64() {
        // Not pretty-printed: the copy is the message, not our view of it.
        assert_eq!(body_text(b"{\"a\":  1}"), ("{\"a\":  1}".into(), "string"));
        assert_eq!(
            body_text(&[0, 1, 0xff]),
            (STANDARD.encode([0, 1, 0xff]), "base64")
        );
        assert_eq!(body_extension(b"{\"a\": 1}"), "json");
        assert_eq!(body_extension(b"hello"), "txt");
        assert_eq!(body_extension(&[0, 1, 0xff]), "bin");
    }

    #[test]
    fn exports_everything_known_about_a_message() {
        let headers = [("trace".to_string(), "t-1".to_string())];
        let message = MessageExport {
            offset: Some(7),
            headers: &headers,
            size: 10,
            ..export(b"hello")
        };
        assert_eq!(
            message.to_json(),
            json!({
                "offset": 7, "exchange": "orders", "routing_key": "order.created",
                "redelivered": false, "properties": {}, "headers": {"trace": "t-1"},
                "payload_bytes": 10, "payload_truncated": true,
                "payload_encoding": "string", "payload": "hello",
            })
        );
        let whole = export(b"hello").to_json();
        assert!(whole.get("payload_truncated").is_none() && whole.get("offset").is_none());
    }
}
