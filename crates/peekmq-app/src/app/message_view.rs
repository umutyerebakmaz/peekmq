//! The message viewer every read shares: stream peeks over AMQP and
//! "Get messages" through the Management API both end up as a
//! [`MessageView`], shown by [`message_card`].

use std::cell::OnceCell;
use std::rc::Rc;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    clipboard::Clipboard,
    h_flex,
    tag::Tag,
    text::{TextView, TextViewStyle},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::body::{BodyKind, BodyView, decode_payload, render_body};
use peekmq_core::export::{MessageExport, body_extension, body_text};
use peekmq_core::{PayloadEncoding, PeekedMessage, ReadMessage, TRUNCATE_BYTES};
use rust_i18n::t;

use super::message_filter::{Hit, Part, Query, fold};
use super::save_file::save_file;
use crate::format;

/// One message, ready to show.
#[derive(Clone, Debug, PartialEq)]
pub struct MessageView {
    /// Stream offset, when the message came from a stream.
    pub offset: Option<u64>,
    pub body: BodyView,
    /// The body as received, for copying and saving.
    pub raw: Vec<u8>,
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
    /// The body made ready for searching, once it is searched.
    folded: OnceCell<Vec<String>>,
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
            raw: bytes,
            size: m.payload_bytes,
            cut_by_broker: m.truncated().then_some(TRUNCATE_BYTES),
            redelivered: m.redelivered,
            exchange: m.exchange.clone(),
            routing_key: m.routing_key.clone(),
            properties: m.properties.clone(),
            headers: m.headers.clone(),
            folded: OnceCell::new(),
        }
    }

    pub fn from_peek(m: PeekedMessage) -> Self {
        Self {
            offset: m.offset,
            body: render_body(&m.body),
            size: m.body.len() as u64,
            raw: m.body,
            cut_by_broker: None,
            redelivered: false,
            exchange: m.exchange,
            routing_key: m.routing_key,
            properties: m.properties,
            headers: m.headers,
            folded: OnceCell::new(),
        }
    }

    /// The body as it is shown and, where that differs, as it was sent:
    /// JSON is shown indented, and a large body only in part.
    pub fn body_texts(&self) -> Vec<String> {
        let sent = String::from_utf8_lossy(&self.raw);
        if sent == self.body.text {
            return vec![self.body.text.clone()];
        }
        vec![self.body.text.clone(), sent.into_owned()]
    }

    /// [`Self::body_texts`] in lower case, kept because a search looks at
    /// every message again whenever the page is drawn.
    pub fn folded_bodies(&self) -> &[String] {
        self.folded
            .get_or_init(|| self.body_texts().iter().map(|text| fold(text)).collect())
    }

    pub fn export(&self) -> MessageExport<'_> {
        MessageExport {
            offset: self.offset,
            exchange: &self.exchange,
            routing_key: &self.routing_key,
            redelivered: self.redelivered,
            properties: &self.properties,
            headers: &self.headers,
            body: &self.raw,
            size: self.size,
        }
    }
}

/// Messages as an indented JSON array.
pub fn messages_json(messages: Vec<serde_json::Value>) -> String {
    serde_json::to_string_pretty(&messages).unwrap_or_default()
}

/// `<name>-<what>.<extension>`, with everything a file system may refuse in
/// a queue name replaced.
pub fn file_name(name: &str, what: &str, extension: &str) -> String {
    let safe: String = name
        .chars()
        .take(80)
        .map(
            |c| match c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                true => c,
                false => '_',
            },
        )
        .collect();
    format!("{safe}-{what}.{extension}")
}

/// Bodies up to this size are shown as selectable text. Laying out
/// larger ones is slow; those can still be copied whole.
const SELECTABLE_LIMIT: usize = 64 * 1024;

/// `text` as a Markdown code block that nothing in the text can close.
fn fenced(text: &str) -> String {
    let longest = text
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or_default();
    let fence = "`".repeat(longest.max(2) + 1);
    format!("{fence}\n{text}\n{fence}")
}

/// The body, selectable with the mouse where that is affordable.
fn body_view(ix: usize, m: &MessageView, text: String) -> AnyElement {
    // A code block would wrap a hex dump, which has to keep its columns.
    if text.len() > SELECTABLE_LIMIT || !matches!(m.body.kind, BodyKind::Json | BodyKind::Text) {
        return text.into_any_element();
    }
    let plain = StyleRefinement::default()
        .p_0()
        .m_0()
        .border_0()
        .bg(transparent_black());
    TextView::markdown(("message-text", ix), fenced(&text))
        .selectable(true)
        .style(TextViewStyle::default().code_block(plain))
        .into_any_element()
}

/// Copy and save buttons under a message.
fn actions(ix: usize, m: &Rc<MessageView>) -> impl IntoElement {
    let (body, all, save) = (m.clone(), m.clone(), m.clone());
    h_flex()
        .gap_1()
        .child(
            Clipboard::new(("copy-body", ix))
                .label(t!("view.copy_body"))
                .tooltip(t!("view.copy_body_tooltip"))
                .value_fn(move |_, _| body_text(&body.raw).0.into()),
        )
        .child(
            Clipboard::new(("copy-message", ix))
                .label(t!("view.copy_json"))
                .tooltip(t!("view.copy_json_tooltip"))
                .value_fn(move |_, _| {
                    serde_json::to_string_pretty(&all.export().to_json())
                        .unwrap_or_default()
                        .into()
                }),
        )
        .child(
            Button::new(("save-body", ix))
                .label(t!("view.save_body"))
                .tooltip(t!("view.save_body_tooltip"))
                .xsmall()
                .ghost()
                .on_click(move |_, window, cx| {
                    let what = match save.offset {
                        Some(offset) => format!("body-{offset}"),
                        None => "body".to_string(),
                    };
                    let name = file_name(&save.routing_key, &what, body_extension(&save.raw));
                    save_file(&name, save.raw.clone(), window, cx);
                }),
        )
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

/// Where a search found its text, with the match marked. The body scrolls
/// and may hide the match, so it is repeated here.
fn hit_line(hit: Hit, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let part = match hit.part {
        Part::Body => t!("filter.body"),
        Part::Header => t!("get.header"),
        Part::RoutingKey => t!("publish.routing_key"),
        Part::Exchange => t!("get.exchange"),
        Part::Property => t!("filter.property"),
    };
    let mark = HighlightStyle {
        background_color: Some(theme.warning.opacity(0.35)),
        font_weight: Some(FontWeight::SEMIBOLD),
        ..Default::default()
    };
    h_flex()
        .gap_2()
        .items_start()
        .text_xs()
        .child(
            div()
                .flex_none()
                .text_color(theme.muted_foreground)
                .child(t!("filter.found_in", part = part)),
        )
        .child(
            div()
                .min_w_0()
                .child(StyledText::new(hit.excerpt).with_highlights([(hit.range, mark)])),
        )
}

pub fn message_card(ix: usize, m: &Rc<MessageView>, query: &Query, cx: &App) -> impl IntoElement {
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
    let shown = if m.body.kind == BodyKind::Empty {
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
        .children(query.hits(m).into_iter().map(|hit| hit_line(hit, cx)))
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
                .child(body_view(ix, m, shown)),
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
        .child(actions(ix, m))
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob export would shadow `#[test]`.
    use super::{MessageView, fenced, file_name};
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
    fn a_body_cannot_close_its_own_code_block() {
        assert_eq!(fenced("a"), "```\na\n```");
        assert_eq!(fenced("x ```` y"), "`````\nx ```` y\n`````");
    }

    #[test]
    fn file_names_are_safe_everywhere() {
        assert_eq!(
            file_name("a/b:c*заказ.v2", "body", "json"),
            "a_b_c_заказ.v2-body.json"
        );
    }

    #[test]
    fn copies_keep_the_body_as_received() {
        let view = MessageView::from_read(&read(r#"{"a":1}"#, PayloadEncoding::Text, 7));
        assert_eq!(view.raw, br#"{"a":1}"#);
        assert_eq!(view.export().to_json()["payload"], r#"{"a":1}"#);
    }

    #[test]
    fn peeks_carry_their_offset() {
        let view = MessageView::from_peek(PeekedMessage {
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
