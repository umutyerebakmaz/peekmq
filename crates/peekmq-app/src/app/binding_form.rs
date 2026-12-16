//! The "Add binding" dialog: bind the selected queue to an exchange.

use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{ConnectionProfile, CoreError, ExchangeRef, NewBinding, QueueKey};
use rust_i18n::t;

use super::FormDone;
use super::form::field;
use crate::i18n::binding_error_text;
use crate::{error_text, runtime};

pub struct BindingForm {
    profile: ConnectionProfile,
    queue: QueueKey,
    /// Every exchange but the default one, which takes no bindings.
    exchanges: Vec<ExchangeRef>,
    exchange: Entity<InputState>,
    routing_key: Entity<InputState>,
    arguments: Entity<InputState>,
    error: Option<String>,
    saving: bool,
    _save: Option<Task<()>>,
}

impl EventEmitter<FormDone> for BindingForm {}

impl BindingForm {
    pub fn new(
        profile: ConnectionProfile,
        queue: QueueKey,
        exchanges: Vec<ExchangeRef>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let exchange = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("new_queue.exchange_placeholder"))
        });
        let routing_key = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("new_queue.routing_key_placeholder"))
        });
        let arguments = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("binding_form.arguments_placeholder"))
        });
        exchange.update(cx, |input, cx| input.focus(window, cx));
        Self {
            profile,
            queue,
            exchanges: exchanges
                .into_iter()
                .filter(|e| !e.name.is_empty())
                .collect(),
            exchange,
            routing_key,
            arguments,
            error: None,
            saving: false,
            _save: None,
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let binding = NewBinding {
            queue: self.queue.clone(),
            exchange: self.exchange.read(cx).value().trim().to_string(),
            routing_key: self.routing_key.read(cx).value().to_string(),
            arguments: self.arguments.read(cx).value().to_string(),
        };
        if let Err(err) = binding.validate() {
            self.error = Some(binding_error_text(err));
            cx.notify();
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();

        let profile = self.profile.clone();
        self._save = Some(cx.spawn(async move |this, cx| {
            let request = binding.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::add_binding(&profile, &request).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(()) => cx.emit(FormDone::success(t!(
                        "binding_form.done",
                        exchange = binding.exchange
                    ))),
                    Err(err) => this.error = Some(error_text(&err)),
                }
                cx.notify();
            });
        }));
    }
}

impl Render for BindingForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let current = self.exchange.read(cx).value().trim().to_string();
        let picker =
            div()
                .id("exchange-picker")
                .max_h(px(120.))
                .overflow_y_scroll()
                .child(h_flex().gap_1().flex_wrap().children(
                    self.exchanges.iter().enumerate().map(|(ix, e)| {
                        let name = e.name.clone();
                        Button::new(("exchange", ix))
                            .label(format!("{} · {}", e.name, e.kind))
                            .xsmall()
                            .outline()
                            .selected(e.name == current)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.exchange.update(cx, |input, cx| {
                                    input.set_value(name.clone(), window, cx)
                                });
                                this.error = None;
                                cx.notify();
                            }))
                    }),
                ));

        v_flex()
            .gap_3()
            .child(field(
                t!("binding_form.exchange"),
                None,
                v_flex()
                    .gap_1()
                    .child(Input::new(&self.exchange).aria_label(t!("binding_form.exchange")))
                    .child(picker),
                cx,
            ))
            .child(field(
                t!("publish.routing_key"),
                Some(t!("binding_form.routing_key_hint").into()),
                Input::new(&self.routing_key).aria_label(t!("publish.routing_key")),
                cx,
            ))
            .child(field(
                t!("binding_form.arguments"),
                Some(t!("common.optional").into()),
                Input::new(&self.arguments),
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
                        Button::new("bind")
                            .label(t!("binding_form.submit"))
                            .small()
                            .primary()
                            .loading(self.saving)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
