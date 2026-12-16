//! The message viewer every read shares: stream peeks over AMQP and
//! "Get messages" through the Management API both end up as a
//! [`MessageView`], shown by [`message_card`].

use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, tag::Tag, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::body::{BodyKind, BodyView, decode_payload, render_body};
use peekmq_core::{PayloadEncoding, PeekedMessage, ReadMessage, TRUNCATE_BYTES};
use rust_i18n::t;

use crate::format;

/// One message, ready to show.
#[derive(Clone, Debug, PartialEq)]
pub struct MessageView {
    /// Stream offset, when the message came from a stream.
    pub offset: Option<u64>,
    pub body: BodyView,
    /// The full size on the broker; the body may be shorter.
    pub size: u64,
    /// The broker sent only this many bytes ("Get messages" truncates).
    pub cut_by_broker: Option<usize>,
    pub redelivered: bool,
    /// Empty for the default exchange.
    pub exchange: String,
    pub routing_key: String,
    pub properties: Vec<(String, String)>,
    pub headers: Vec<(String, String)>,
}

impl MessageView {
    pub fn from_read(m: &ReadMessage) -> Self {
        let bytes = match m.encoding {
            PayloadEncoding::Base64 => decode_payload(&m.payload, "base64"),
            PayloadEncoding::Text => m.payload.as_bytes().to_vec(),
        };
        Self {
            offset: None,
            body: render_body(&bytes),
            size: m.payload_bytes,
            cut_by_broker: m.truncated().then_some(TRUNCATE_BYTES),
            redelivered: m.redelivered,
            exchange: m.exchange.clone(),
            routing_key: m.routing_key.clone(),
            properties: m.properties.clone(),
            headers: m.headers.clone(),
        }
    }

    pub fn from_peek(m: &PeekedMessage) -> Self {
        Self {
            offset: m.offset,
            body: render_body(&m.body),
            size: m.body.len() as u64,
            cut_by_broker: None,
            redelivered: false,
            exchange: m.exchange.clone(),
            routing_key: m.routing_key.clone(),
            properties: m.properties.clone(),
            headers: m.headers.clone(),
        }
    }
}

fn kind_label(kind: BodyKind) -> String {
    match kind {
        BodyKind::Empty => t!("view.kind.empty"),
        BodyKind::Json => t!("view.kind.json"),
        BodyKind::Text => t!("view.kind.text"),
        BodyKind::Binary => t!("view.kind.binary"),
    }
    .to_string()
}

pub fn message_card(ix: usize, m: &MessageView, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let exchange = if m.exchange.is_empty() {
        t!("common.default_exchange").to_string()
    } else {
        m.exchange.clone()
    };
    let meta = |label: String, value: String| {
        h_flex()
            .gap_2()
            .text_xs()
            .child(
                div()
                    .flex_none()
                    .text_color(theme.muted_foreground)
                    .child(label),
            )
            .child(div().min_w_0().child(value))
    };
    let title = match m.offset {
        Some(offset) => t!("view.offset", offset = offset).to_string(),
        None => format!("#{}", ix + 1),
    };
    let body_text = if m.body.kind == BodyKind::Empty {
        t!("get.empty_body").to_string()
    } else {
        m.body.text.clone()
    };

    v_flex()
        .p_3()
        .gap_1p5()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .child(
            h_flex()
                .gap_1()
                .items_center()
                .child(div().text_sm().font_weight(FontWeight::MEDIUM).child(title))
                .child(div().flex_1())
                .child(Tag::secondary().xsmall().child(kind_label(m.body.kind)))
                .when(m.redelivered, |this| {
                    this.child(
                        Tag::warning()
                            .xsmall()
                            .child(t!("get.redelivered").to_string()),
                    )
                })
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(format::bytes(m.size)),
                ),
        )
        .child(
            div()
                .id(("message-body", ix))
                .p_2()
                .rounded_sm()
                .bg(theme.secondary.opacity(0.5))
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .max_h(px(280.))
                .overflow_y_scroll()
                .when(m.body.kind == BodyKind::Binary, |this| {
                    this.whitespace_nowrap().overflow_x_scroll()
                })
                .child(body_text),
        )
        .when_some(m.cut_by_broker, |this, limit| {
            this.child(
                div()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(t!("get.truncated", size = format::bytes(limit as u64))),
            )
        })
        .when(m.body.truncated && m.cut_by_broker.is_none(), |this| {
            this.child(
                div()
                    .text_xs()
                    .text_color(theme.muted_foreground)
                    .child(t!("view.display_truncated").to_string()),
            )
        })
        .child(meta(t!("get.exchange").into(), exchange))
        .child(meta(
            t!("publish.routing_key").into(),
            m.routing_key.clone(),
        ))
        .children(
            m.properties
                .iter()
                .map(|(name, value)| meta(name.clone(), value.clone())),
        )
        .children(
            m.headers
                .iter()
                .map(|(name, value)| meta(format!("{} {name}", t!("get.header")), value.clone())),
        )
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob export would shadow `#[test]`.
    use super::MessageView;
    use peekmq_core::body::BodyKind;
    use peekmq_core::{PayloadEncoding, PeekedMessage, ReadMessage, TRUNCATE_BYTES};

    fn read(payload: &str, encoding: PayloadEncoding, bytes: u64) -> ReadMessage {
        ReadMessage {
            payload: payload.into(),
            encoding,
            payload_bytes: bytes,
            redelivered: true,
            exchange: String::new(),
            routing_key: "rk".into(),
            remaining: 0,
            properties: vec![],
            headers: vec![],
        }
    }

    #[test]
    fn base64_reads_are_decoded_before_rendering() {
        let view = MessageView::from_read(&read("AAFB/w==", PayloadEncoding::Base64, 4));
        assert_eq!(view.body.kind, BodyKind::Binary);
        assert!(view.body.text.contains("00 01 41 ff"));
        assert!(view.redelivered);
        assert_eq!(view.cut_by_broker, None);
    }

    #[test]
    fn json_reads_are_pretty_printed() {
        let view = MessageView::from_read(&read(r#"{"a":1}"#, PayloadEncoding::Text, 7));
        assert_eq!(view.body.kind, BodyKind::Json);
        assert_eq!(view.body.text, "{\n  \"a\": 1\n}");
    }

    #[test]
    fn broker_truncation_is_kept() {
        let size = TRUNCATE_BYTES as u64 + 10;
        let view = MessageView::from_read(&read("x", PayloadEncoding::Text, size));
        assert_eq!(view.cut_by_broker, Some(TRUNCATE_BYTES));
        assert_eq!(view.size, size);
    }

    #[test]
    fn peeks_carry_their_offset() {
        let view = MessageView::from_peek(&PeekedMessage {
            offset: Some(9),
            exchange: "ex".into(),
            routing_key: "rk".into(),
            properties: vec![],
            headers: vec![],
            body: b"hello".to_vec(),
        });
        assert_eq!(view.offset, Some(9));
        assert_eq!(view.body.kind, BodyKind::Text);
        assert_eq!(view.size, 5);
        assert!(!view.redelivered);
    }
}
