//! Turns a message body into something a person can read.
//!
//! Every path that shows messages (stream peeks over AMQP, Management API
//! reads) ends up with raw bytes; this module decides how to show them:
//! pretty-printed JSON, plain text, or a hex dump.

use base64::Engine;
use base64::engine::general_purpose::STANDARD;

/// Bodies larger than this are cut before rendering, so one huge message
/// cannot freeze the UI.
pub const RENDER_LIMIT: usize = 256 * 1024;

/// A hex dump shows at most this many bytes.
pub const HEX_LIMIT: usize = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BodyKind {
    Empty,
    Json,
    Text,
    Binary,
}

/// One body, ready to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BodyView {
    pub kind: BodyKind,
    /// Pretty JSON, the text itself, or a hex dump.
    pub text: String,
    /// Size of the original body in bytes.
    pub size: usize,
    /// `true` when `text` covers only the start of the body.
    pub truncated: bool,
}

/// Picks the most readable form of `bytes`.
///
/// JSON is recognised by content, not by `content_type`, because publishers
/// often leave the property empty.
pub fn render_body(bytes: &[u8]) -> BodyView {
    let size = bytes.len();
    if bytes.is_empty() {
        return BodyView {
            kind: BodyKind::Empty,
            text: String::new(),
            size,
            truncated: false,
        };
    }

    if size <= RENDER_LIMIT
        && let Ok(text) = std::str::from_utf8(bytes)
    {
        let trimmed = text.trim_start();
        if (trimmed.starts_with('{') || trimmed.starts_with('['))
            && let Ok(value) = serde_json::from_str::<serde_json::Value>(text)
            && let Ok(pretty) = serde_json::to_string_pretty(&value)
        {
            return BodyView {
                kind: BodyKind::Json,
                text: pretty,
                size,
                truncated: false,
            };
        }
    }

    let head = &bytes[..size.min(RENDER_LIMIT)];
    if let Some(text) = utf8_prefix(head)
        && looks_like_text(text)
    {
        return BodyView {
            kind: BodyKind::Text,
            text: text.to_string(),
            size,
            truncated: text.len() < size,
        };
    }

    let shown = &bytes[..size.min(HEX_LIMIT)];
    BodyView {
        kind: BodyKind::Binary,
        text: hex_dump(shown),
        size,
        truncated: shown.len() < size,
    }
}

/// Decodes a payload as the Management API returns it (`payload_encoding`
/// is `"string"` or `"base64"`). Undecodable base64 falls back to the raw text.
pub fn decode_payload(payload: &str, encoding: &str) -> Vec<u8> {
    if encoding.eq_ignore_ascii_case("base64") {
        STANDARD
            .decode(payload.trim())
            .unwrap_or_else(|_| payload.as_bytes().to_vec())
    } else {
        payload.as_bytes().to_vec()
    }
}

/// Classic `offset  hex bytes  |ascii|` dump, 16 bytes per line.
pub fn hex_dump(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 4 + 16);
    for (line, chunk) in bytes.chunks(16).enumerate() {
        if line > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{:08x}  ", line * 16));
        for i in 0..16 {
            match chunk.get(i) {
                Some(b) => out.push_str(&format!("{b:02x} ")),
                None => out.push_str("   "),
            }
            if i == 7 {
                out.push(' ');
            }
        }
        out.push(' ');
        out.push('|');
        out.extend(chunk.iter().map(|&b| {
            if b.is_ascii_graphic() || b == b' ' {
                b as char
            } else {
                '.'
            }
        }));
        out.push('|');
    }
    out
}

/// The longest valid UTF-8 prefix, if the bytes are UTF-8 apart from a
/// character cut in half at the end.
fn utf8_prefix(bytes: &[u8]) -> Option<&str> {
    match std::str::from_utf8(bytes) {
        Ok(text) => Some(text),
        Err(e) if e.error_len().is_none() => std::str::from_utf8(&bytes[..e.valid_up_to()]).ok(),
        Err(_) => None,
    }
}

/// Text with control characters (other than whitespace) is shown as binary.
fn looks_like_text(text: &str) -> bool {
    !text
        .chars()
        .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_body() {
        let view = render_body(b"");
        assert_eq!(view.kind, BodyKind::Empty);
        assert_eq!(view.size, 0);
    }

    #[test]
    fn json_is_pretty_printed() {
        let view = render_body(br#"{"id":7,"tags":["a"]}"#);
        assert_eq!(view.kind, BodyKind::Json);
        assert_eq!(
            view.text,
            "{\n  \"id\": 7,\n  \"tags\": [\n    \"a\"\n  ]\n}"
        );
        assert!(!view.truncated);
    }

    #[test]
    fn broken_json_is_shown_as_text() {
        let view = render_body(b"{not json");
        assert_eq!(view.kind, BodyKind::Text);
        assert_eq!(view.text, "{not json");
    }

    #[test]
    fn plain_and_unicode_text() {
        let view = render_body("merhaba dünya\n你好".as_bytes());
        assert_eq!(view.kind, BodyKind::Text);
        assert_eq!(view.text, "merhaba dünya\n你好");
    }

    #[test]
    fn control_bytes_make_it_binary() {
        let view = render_body(&[0x00, 0x01, b'A', 0xff]);
        assert_eq!(view.kind, BodyKind::Binary);
        assert_eq!(
            view.text,
            "00000000  00 01 41 ff                                       |..A.|"
        );
    }

    #[test]
    fn long_text_is_truncated_on_a_char_boundary() {
        let mut body = "a".repeat(RENDER_LIMIT - 1).into_bytes();
        body.extend("ç and more".as_bytes());
        let view = render_body(&body);
        assert_eq!(view.kind, BodyKind::Text);
        assert!(view.truncated);
        assert_eq!(view.text.len(), RENDER_LIMIT - 1);
        assert_eq!(view.size, body.len());
    }

    #[test]
    fn big_binary_dump_is_capped() {
        let body = vec![0u8; HEX_LIMIT + 100];
        let view = render_body(&body);
        assert_eq!(view.kind, BodyKind::Binary);
        assert!(view.truncated);
        assert_eq!(view.text.lines().count(), HEX_LIMIT / 16);
    }

    #[test]
    fn hex_dump_layout() {
        let dump = hex_dump(b"0123456789abcdefXY");
        let lines: Vec<_> = dump.lines().collect();
        assert_eq!(
            lines[0],
            "00000000  30 31 32 33 34 35 36 37  38 39 61 62 63 64 65 66  |0123456789abcdef|"
        );
        assert_eq!(
            lines[1],
            "00000010  58 59                                             |XY|"
        );
    }

    #[test]
    fn decodes_management_payloads() {
        assert_eq!(decode_payload("aGk=", "base64"), b"hi");
        assert_eq!(decode_payload("hi", "string"), b"hi");
        assert_eq!(decode_payload("@@", "base64"), b"@@");
    }
}
