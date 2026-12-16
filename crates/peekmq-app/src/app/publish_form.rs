//! The "Publish message" dialog. From a queue it opens on the default
//! exchange with the queue's name as routing key, which delivers straight to
//! it; from an exchange it opens on that exchange with an empty key. Any other
//! exchange and key can be typed in.

use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{
    ConnectionProfile, CoreError, ExchangeKey, OutgoingMessage, PayloadEncoding, QueueKey,
};
use rust_i18n::t;

use super::FormDone;
use super::form::field;
use crate::i18n::message_error_text;
use crate::{error_text, runtime};

/// Where the dialog was opened from, which decides what it starts with.
pub enum PublishTarget {
    Queue(QueueKey),
    Exchange(ExchangeKey),
}

pub struct PublishForm {
    profile: ConnectionProfile,
    vhost: String,
    exchange: Entity<InputState>,
    routing_key: Entity<InputState>,
    content_type: Entity<InputState>,
    headers: Entity<TextareaState>,
    payload: Entity<TextareaState>,
    encoding: PayloadEncoding,
    persistent: bool,
    error: Option<String>,
    sending: bool,
    _send: Option<Task<()>>,
}

impl EventEmitter<FormDone> for PublishForm {}

impl PublishForm {
    pub fn new(
        profile: ConnectionProfile,
        target: PublishTarget,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let (vhost, exchange_name, key) = match target {
            PublishTarget::Queue(queue) => (queue.vhost, String::new(), queue.name),
            PublishTarget::Exchange(exchange) => (exchange.vhost, exchange.name, String::new()),
        };
        let exchange = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("common.default_exchange"))
                .default_value(exchange_name)
        });
        let routing_key = cx.new(|cx| InputState::new(window, cx).default_value(key));
        let content_type = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("publish.content_type_placeholder"))
        });
        let headers = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(t!("publish.headers_placeholder"))
        });
        let payload = cx.new(|cx| TextareaState::new(window, cx));
        payload.update(cx, |input, cx| input.focus(window, cx));
        Self {
            profile,
            vhost,
            exchange,
            routing_key,
            content_type,
            headers,
            payload,
            encoding: PayloadEncoding::Text,
            persistent: true,
            error: None,
            sending: false,
            _send: None,
        }
    }

    fn collect(&self, cx: &App) -> OutgoingMessage {
        let content_type = self.content_type.read(cx).value().trim().to_string();
        OutgoingMessage {
            vhost: self.vhost.clone(),
            exchange: self.exchange.read(cx).value().trim().to_string(),
            routing_key: self.routing_key.read(cx).value().to_string(),
            payload: self.payload.read(cx).value().to_string(),
            encoding: self.encoding,
            persistent: self.persistent,
            content_type: Some(content_type).filter(|c| !c.is_empty()),
            headers: self.headers.read(cx).value().to_string(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let message = self.collect(cx);
        if let Err(err) = message.validate() {
            self.error = Some(message_error_text(&err));
            cx.notify();
            return;
        }
        self.sending = true;
        self.error = None;
        cx.notify();

        let profile = self.profile.clone();
        self._send = Some(cx.spawn(async move |this, cx| {
            let request = message.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::publish_message(&profile, &request).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(true) => cx.emit(FormDone::success(t!("publish.done"))),
                    // Accepted but dropped: worth a warning, not an error.
                    Ok(false) => cx.emit(FormDone::warning(t!("publish.unrouted"))),
                    Err(err) => this.error = Some(error_text(&err)),
                }
                cx.notify();
            });
        }));
    }
}

impl Render for PublishForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let encoding = self.encoding;
        let encoding_buttons = h_flex().gap_1().children(
            [
                (PayloadEncoding::Text, "encoding-text", t!("publish.text")),
                (
                    PayloadEncoding::Base64,
                    "encoding-base64",
                    t!("publish.base64"),
                ),
            ]
            .into_iter()
            .map(|(value, id, label)| {
                Button::new(id)
                    .label(label.to_string())
                    .xsmall()
                    .outline()
                    .selected(value == encoding)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.encoding = value;
                        this.error = None;
                        cx.notify();
                    }))
            }),
        );

        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_3()
                    .child(
                        field(
                            t!("publish.exchange"),
                            Some(t!("publish.exchange_hint").into()),
                            Input::new(&self.exchange).aria_label(t!("publish.exchange")),
                            cx,
                        )
                        .flex_1(),
                    )
                    .child(
                        field(
                            t!("publish.routing_key"),
                            None,
                            Input::new(&self.routing_key).aria_label(t!("publish.routing_key")),
                            cx,
                        )
                        .flex_1(),
                    ),
            )
            .child(field(
                t!("publish.payload"),
                None,
                v_flex()
                    .gap_1()
                    .child(encoding_buttons)
                    .child(Textarea::new(&self.payload).h(px(140.))),
                cx,
            ))
            .child(
                h_flex()
                    .gap_3()
                    .items_end()
                    .child(
                        field(
                            t!("publish.content_type"),
                            Some(t!("common.optional").into()),
                            Input::new(&self.content_type),
                            cx,
                        )
                        .flex_1(),
                    )
                    .child(
                        div().pb_2().child(
                            Checkbox::new("persistent")
                                .label(t!("publish.persistent").to_string())
                                .checked(self.persistent)
                                .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                    this.persistent = *checked;
                                    cx.notify();
                                })),
                        ),
                    ),
            )
            .child(field(
                t!("publish.headers"),
                Some(t!("common.optional").into()),
                Textarea::new(&self.headers).h(px(64.)),
                cx,
            ))
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(cx.theme().danger).child(error)),
            )
            .child(
                h_flex()
                    .pt_2()
                    .gap_2()
                    .justify_end()
                    .child(
                        Button::new("cancel")
                            .label(t!("common.cancel"))
                            .small()
                            .outline()
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("publish")
                            .label(t!("publish.submit"))
                            .small()
                            .primary()
                            .loading(self.sending)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
