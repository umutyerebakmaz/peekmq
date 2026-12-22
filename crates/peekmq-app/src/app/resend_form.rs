//! The "Edit and send" dialog for one held dead letter: where it goes and,
//! when the body is text, what it says.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{CoreError, Death, Resend};
use rust_i18n::t;

use super::dead_letters::SharedHold;
use super::form::field;
use crate::{error_text, runtime};

/// Emitted once the message has arrived where it was sent.
pub struct Sent {
    pub id: u64,
    /// The copy arrived, but something still needs the user's attention.
    pub warning: Option<String>,
}

pub struct ResendForm {
    hold: SharedHold,
    id: u64,
    death: Option<Death>,
    exchange: Entity<InputState>,
    routing_key: Entity<InputState>,
    /// `None` for a binary body, which is sent as it is.
    body: Option<Entity<TextareaState>>,
    /// What the editor held at first. Untouched, the original bytes are
    /// sent rather than what the editor made of them.
    untouched: SharedString,
    error: Option<String>,
    sending: bool,
    _send: Option<Task<()>>,
}

impl EventEmitter<Sent> for ResendForm {}

impl ResendForm {
    pub fn new(
        hold: SharedHold,
        id: u64,
        death: Option<Death>,
        raw: Vec<u8>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let queue = death.as_ref().map(|d| d.queue.clone()).unwrap_or_default();
        let exchange =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("common.default_exchange")));
        let routing_key = cx.new(|cx| InputState::new(window, cx).default_value(queue));
        let body = String::from_utf8(raw)
            .ok()
            .map(|text| cx.new(|cx| TextareaState::new(window, cx).default_value(text)));
        let untouched = body
            .as_ref()
            .map(|body| body.read(cx).value())
            .unwrap_or_default();
        Self {
            hold,
            id,
            death,
            exchange,
            routing_key,
            body,
            untouched,
            error: None,
            sending: false,
            _send: None,
        }
    }

    fn set_target(
        &mut self,
        exchange: String,
        key: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.exchange
            .update(cx, |input, cx| input.set_value(exchange, window, cx));
        self.routing_key
            .update(cx, |input, cx| input.set_value(key, window, cx));
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.sending {
            return;
        }
        let edited = self
            .body
            .as_ref()
            .map(|body| body.read(cx).value())
            .filter(|text| *text != self.untouched);
        let target = Resend {
            exchange: self.exchange.read(cx).value().trim().to_string(),
            routing_key: self.routing_key.read(cx).value().to_string(),
            body: edited.map(|text| text.as_bytes().to_vec()),
        };
        self.sending = true;
        self.error = None;
        cx.notify();
        let (hold, id) = (self.hold.clone(), self.id);
        self._send = Some(cx.spawn(async move |this, cx| {
            let result = runtime()
                .spawn(async move {
                    match hold.lock().await.as_mut() {
                        Some(hold) => hold.resend(id, &target).await,
                        None => Err(CoreError::HoldLost),
                    }
                })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(()) => cx.emit(Sent { id, warning: None }),
                    // Leaving the dialog open would invite a second copy.
                    Err(err @ CoreError::ResentNotRemoved) => cx.emit(Sent {
                        id,
                        warning: Some(error_text(&err)),
                    }),
                    Err(err) => this.error = Some(error_text(&err)),
                }
                cx.notify();
            });
        }));
    }
}

impl Render for ResendForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme();
        let shortcuts = self.death.clone().map(|death| {
            let queue = death.queue;
            let exchange = death.exchange;
            let key = death.routing_keys.into_iter().next().unwrap_or_default();
            h_flex()
                .gap_1()
                .child(
                    Button::new("to-queue")
                        .label(t!("dead.to_queue"))
                        .xsmall()
                        .outline()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.set_target(String::new(), queue.clone(), window, cx)
                        })),
                )
                .child(
                    Button::new("to-exchange")
                        .label(t!("dead.to_exchange"))
                        .xsmall()
                        .outline()
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.set_target(exchange.clone(), key.clone(), window, cx)
                        })),
                )
        });
        let body: AnyElement = match &self.body {
            Some(body) => Textarea::new(body).h(px(200.)).into_any_element(),
            None => div()
                .text_sm()
                .text_color(theme.muted_foreground)
                .child(t!("dead.binary"))
                .into_any_element(),
        };

        v_flex()
            .gap_3()
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t!("dead.edit_info")),
            )
            .children(shortcuts)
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
            .child(field(t!("publish.payload"), None, body, cx))
            .children(
                self.error
                    .clone()
                    .map(|error| div().text_sm().text_color(theme.danger).child(error)),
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
                        Button::new("resend")
                            .label(t!("dead.send"))
                            .small()
                            .primary()
                            .loading(self.sending)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
