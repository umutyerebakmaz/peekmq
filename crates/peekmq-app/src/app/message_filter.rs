//! Finding text in the messages already on screen: the search field with its
//! scope, and the matching. Nothing is read from the broker for it.

use std::ops::Range;

use gpui_kit::component::{
    ActiveTheme as _, Icon, IconName, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
};
use gpui_kit::*;
use rust_i18n::t;

use super::message_view::MessageView;

/// Which part of a message is searched.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// Body, headers, routing key, exchange and properties.
    #[default]
    All,
    Body,
    Headers,
    RoutingKey,
}

/// What to look for; an empty text matches every message.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Query {
    text: String,
    scope: Scope,
}

/// The first match in one part of a message, with a little text around it.
#[derive(Clone, Debug, PartialEq)]
pub struct Hit {
    pub part: Part,
    pub excerpt: String,
    /// The bytes of `excerpt` that match.
    pub range: Range<usize>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    Body,
    Header,
    RoutingKey,
    Exchange,
    Property,
}

/// Characters kept before and after a match.
const AROUND: usize = 32;

impl Query {
    pub fn new(text: &str, scope: Scope) -> Self {
        Self {
            text: fold(text.trim()),
            scope,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn matches(&self, m: &MessageView) -> bool {
        let named = |fields: &[(String, String)]| {
            fields
                .iter()
                .any(|(name, value)| self.finds(&named_text(name, value)))
        };
        self.is_empty()
            || (self.in_scope(Scope::RoutingKey) && self.finds(&m.routing_key))
            || (self.in_scope(Scope::Headers) && named(&m.headers))
            || (self.scope == Scope::All && (self.finds(&m.exchange) || named(&m.properties)))
            || (self.in_scope(Scope::Body)
                && m.folded_bodies().iter().any(|t| t.contains(&self.text)))
    }

    /// Where the text was found, one hit for each part of the message.
    pub fn hits(&self, m: &MessageView) -> Vec<Hit> {
        if self.is_empty() {
            return Vec::new();
        }
        let named = |fields: &[(String, String)], part| {
            fields
                .iter()
                .find_map(|(name, value)| self.hit(part, &named_text(name, value)))
        };
        let mut hits = Vec::new();
        if self.in_scope(Scope::Body) {
            let found = m
                .folded_bodies()
                .iter()
                .position(|text| text.contains(&self.text));
            // The bodies are only decoded again for the message that matches.
            hits.extend(found.and_then(|ix| self.hit(Part::Body, &m.body_texts().swap_remove(ix))));
        }
        if self.in_scope(Scope::Headers) {
            hits.extend(named(&m.headers, Part::Header));
        }
        if self.in_scope(Scope::RoutingKey) {
            hits.extend(self.hit(Part::RoutingKey, &m.routing_key));
        }
        if self.scope == Scope::All {
            hits.extend(self.hit(Part::Exchange, &m.exchange));
            hits.extend(named(&m.properties, Part::Property));
        }
        hits
    }

    fn in_scope(&self, part: Scope) -> bool {
        self.scope == Scope::All || self.scope == part
    }

    fn finds(&self, text: &str) -> bool {
        fold(text).contains(&self.text)
    }

    fn hit(&self, part: Part, text: &str) -> Option<Hit> {
        let folded = fold(text);
        let at = folded.find(&self.text)?;
        // Folding keeps the number of characters, not of bytes.
        let start = folded[..at].chars().count();
        let len = self.text.chars().count();
        let skip = start.saturating_sub(AROUND);
        let mut excerpt = String::new();
        if skip > 0 {
            excerpt.push('…');
        }
        let mut range = 0..0;
        let mut rest = text.chars().skip(skip).enumerate();
        for (ix, c) in rest.by_ref().take(start - skip + len + AROUND) {
            if skip + ix == start {
                range.start = excerpt.len();
            }
            // One line: the indents of JSON would tear the excerpt apart.
            if !c.is_whitespace() && !c.is_control() {
                excerpt.push(c);
            } else if !excerpt.ends_with(' ') {
                excerpt.push(' ');
            }
            if skip + ix + 1 == start + len {
                range.end = excerpt.len();
            }
        }
        if rest.next().is_some() {
            excerpt.push('…');
        }
        Some(Hit {
            part,
            excerpt,
            range,
        })
    }
}

fn named_text(name: &str, value: &str) -> String {
    format!("{name}: {value}")
}

/// Lower case, one character for each character, so that a position in the
/// result is also one in the original.
pub fn fold(text: &str) -> String {
    text.chars()
        .map(|c| c.to_lowercase().next().unwrap_or(c))
        .collect()
}

/// The search field and the choice of what it searches. Views that show
/// messages observe it and read [`MessageFilter::query`].
pub struct MessageFilter {
    input: Entity<InputState>,
    query: Query,
    _events: Subscription,
}

impl MessageFilter {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(t!("filter.placeholder")));
        let events = cx.subscribe(&input, |this, input, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.query = Query::new(&input.read(cx).value(), this.query.scope);
                cx.notify();
            }
        });
        Self {
            input,
            query: Query::default(),
            _events: events,
        }
    }

    /// Puts the field's hint into the language chosen now.
    pub fn relabel(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| {
            input.set_placeholder(t!("filter.placeholder"), window, cx)
        });
    }

    pub fn query(&self) -> &Query {
        &self.query
    }
}

impl Render for MessageFilter {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let scope = |id: &'static str, label: String, scope: Scope| {
            let button = Button::new(id).label(label).xsmall();
            let button = if self.query.scope == scope {
                button.primary()
            } else {
                button.ghost()
            };
            button.on_click(cx.listener(move |this, _, _, cx| {
                this.query.scope = scope;
                cx.notify();
            }))
        };
        h_flex()
            .w_full()
            .gap_2()
            .items_center()
            .flex_wrap()
            .child(
                div().flex_1().min_w(px(180.)).child(
                    Input::new(&self.input)
                        .small()
                        .cleanable(true)
                        .prefix(Icon::new(IconName::Search).small().text_color(muted))
                        .aria_label(t!("filter.placeholder")),
                ),
            )
            .child(
                h_flex()
                    .gap_0p5()
                    .child(scope("filter-all", t!("filter.all").into(), Scope::All))
                    .child(scope("filter-body", t!("filter.body").into(), Scope::Body))
                    .child(scope(
                        "filter-headers",
                        t!("filter.headers").into(),
                        Scope::Headers,
                    ))
                    .child(scope(
                        "filter-key",
                        t!("publish.routing_key").into(),
                        Scope::RoutingKey,
                    )),
            )
    }
}

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob export would shadow `#[test]`.
    use super::{MessageView, Part, Query, Scope};
    use peekmq_core::PeekedMessage;

    fn view(body: &[u8]) -> MessageView {
        MessageView::from_peek(PeekedMessage {
            offset: None,
            exchange: "orders".into(),
            routing_key: "orders.EU.created".into(),
            properties: vec![("message_id".into(), "m-77".into())],
            headers: vec![("x-tenant".into(), "Çiçek GmbH".into())],
            body: body.to_vec(),
        })
    }

    #[test]
    fn an_empty_query_matches_everything_without_hits() {
        let query = Query::new("  ", Scope::Body);
        assert!(query.is_empty() && query.matches(&view(b"")));
        assert!(query.hits(&view(b"x")).is_empty());
    }

    #[test]
    fn each_scope_searches_only_its_part() {
        let m = view(br#"{"customer":"Ada"}"#);
        let found = |text, scope| Query::new(text, scope).matches(&m);
        assert!(found("ada", Scope::Body) && !found("ada", Scope::Headers));
        assert!(found("tenant", Scope::Headers) && !found("tenant", Scope::Body));
        assert!(found("eu.CREATED", Scope::RoutingKey) && !found("eu.created", Scope::Body));
        for text in ["ada", "x-tenant: çiçek", "created", "m-77", "orders"] {
            assert!(found(text, Scope::All), "{text}");
        }
        assert!(!found("m-77", Scope::Headers));
        assert!(!found("nowhere", Scope::All));
    }

    #[test]
    fn json_is_found_as_shown_and_as_sent() {
        let m = view(br#"{"id":42}"#);
        for text in [r#""id": 42"#, r#""id":42"#] {
            assert!(Query::new(text, Scope::Body).matches(&m), "{text}");
        }
    }

    #[test]
    fn hits_mark_the_match_in_the_original_text() {
        // Turkish dotted capital I grows when lower-cased.
        let text = format!("{} İİ Needle {}", "a".repeat(50), "z".repeat(50));
        let hits = Query::new("needle", Scope::All).hits(&view(text.as_bytes()));
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].part, Part::Body);
        assert_eq!(&hits[0].excerpt[hits[0].range.clone()], "Needle");
        assert!(hits[0].excerpt.starts_with('…') && hits[0].excerpt.ends_with('…'));
    }

    #[test]
    fn an_excerpt_of_json_is_one_line() {
        let hits = Query::new("42", Scope::Body).hits(&view(br#"{"a":{"id":42}}"#));
        assert_eq!(hits[0].excerpt, r#"{ "a": { "id": 42 } }"#);
        assert_eq!(&hits[0].excerpt[hits[0].range.clone()], "42");
    }

    #[test]
    fn a_match_at_the_very_end_is_marked() {
        let hits = Query::new("created", Scope::RoutingKey).hits(&view(b""));
        assert_eq!(hits[0].excerpt, "orders.EU.created");
        assert_eq!(hits[0].range, 10..17);
    }
}
