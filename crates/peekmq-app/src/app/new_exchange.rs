//! The "New exchange" dialog: validates locally, then creates the exchange
//! and tells the main view which exchange to select.

use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState, Textarea, TextareaState},
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{ConnectionProfile, ExchangeKey, NewExchange};
use rust_i18n::t;

use super::form::field;
use crate::i18n::exchange_error_text;
use crate::{error_text, runtime};

/// Emitted once the exchange exists, so the main view can refresh and select it.
pub struct ExchangeCreated(pub ExchangeKey);

pub struct NewExchangeForm {
    profile: ConnectionProfile,
    vhosts: Vec<String>,
    vhost: String,
    types: Vec<String>,
    kind: String,
    durable: bool,
    auto_delete: bool,
    internal: bool,
    name: Entity<InputState>,
    alternate: Entity<InputState>,
    arguments: Entity<TextareaState>,
    error: Option<String>,
    saving: bool,
    _save: Option<Task<()>>,
}

impl EventEmitter<ExchangeCreated> for NewExchangeForm {}

impl NewExchangeForm {
    pub fn new(
        profile: ConnectionProfile,
        mut vhosts: Vec<String>,
        mut types: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if vhosts.is_empty() {
            vhosts.push("/".into());
        }
        if types.is_empty() {
            types = ["direct", "fanout", "topic", "headers"]
                .map(String::from)
                .to_vec();
        }
        let vhost = if vhosts.iter().any(|v| v == "/") {
            "/".to_string()
        } else {
            vhosts[0].clone()
        };
        let kind = if types.iter().any(|t| t == "topic") {
            "topic".to_string()
        } else {
            types[0].clone()
        };
        let name = cx
            .new(|cx| InputState::new(window, cx).placeholder(t!("new_exchange.name_placeholder")));
        let alternate = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("new_exchange.alternate_placeholder"))
        });
        let arguments = cx.new(|cx| {
            TextareaState::new(window, cx).placeholder(t!("binding_form.arguments_placeholder"))
        });
        name.update(cx, |input, cx| input.focus(window, cx));
        Self {
            profile,
            vhosts,
            vhost,
            types,
            kind,
            durable: true,
            auto_delete: false,
            internal: false,
            name,
            alternate,
            arguments,
            error: None,
            saving: false,
            _save: None,
        }
    }

    fn collect(&self, cx: &App) -> NewExchange {
        NewExchange {
            vhost: self.vhost.clone(),
            name: self.name.read(cx).value().trim().to_string(),
            kind: self.kind.clone(),
            durable: self.durable,
            auto_delete: self.auto_delete,
            internal: self.internal,
            alternate_exchange: self.alternate.read(cx).value().trim().to_string(),
            arguments: self.arguments.read(cx).value().to_string(),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let exchange = self.collect(cx);
        if let Err(err) = exchange.validate() {
            self.error = Some(exchange_error_text(err));
            cx.notify();
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();

        let profile = self.profile.clone();
        self._save = Some(cx.spawn(async move |this, cx| {
            let request = exchange.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::create_exchange(&profile, &request).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(())) => cx.emit(ExchangeCreated(exchange.key())),
                    Ok(Err(err)) => this.error = Some(error_text(&err)),
                    Err(join) => this.error = Some(t!("error.task", reason = join).into()),
                }
                cx.notify();
            });
        }));
    }

    fn checkbox(
        id: &'static str,
        label: String,
        checked: bool,
        set: fn(&mut Self, bool),
        cx: &mut Context<Self>,
    ) -> Checkbox {
        Checkbox::new(id)
            .label(label)
            .checked(checked)
            .on_click(cx.listener(move |this, checked: &bool, _, cx| {
                set(this, *checked);
                cx.notify();
            }))
    }
}

impl Render for NewExchangeForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let vhost_buttons = h_flex()
            .gap_1()
            .flex_wrap()
            .children(self.vhosts.iter().map(|v| {
                let value = v.clone();
                Button::new(SharedString::from(format!("vhost-{v}")))
                    .label(v.clone())
                    .xsmall()
                    .outline()
                    .selected(*v == self.vhost)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.vhost = value.clone();
                        cx.notify();
                    }))
            }));
        let type_buttons = h_flex()
            .gap_1()
            .flex_wrap()
            .children(self.types.iter().map(|t| {
                let value = t.clone();
                Button::new(SharedString::from(format!("type-{t}")))
                    .label(t.clone())
                    .xsmall()
                    .outline()
                    .selected(*t == self.kind)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind = value.clone();
                        this.error = None;
                        cx.notify();
                    }))
            }));
        let type_hint = match self.kind.as_str() {
            "direct" => Some(t!("new_exchange.hint.direct")),
            "fanout" => Some(t!("new_exchange.hint.fanout")),
            "topic" => Some(t!("new_exchange.hint.topic")),
            "headers" => Some(t!("new_exchange.hint.headers")),
            _ => None,
        };

        v_flex()
            .gap_3()
            .child(field(t!("new_queue.vhost"), None, vhost_buttons, cx))
            .child(field(
                t!("new_exchange.name"),
                None,
                Input::new(&self.name).aria_label(t!("new_exchange.name")),
                cx,
            ))
            .child(field(
                t!("new_exchange.type"),
                type_hint.map(Into::into),
                type_buttons,
                cx,
            ))
            .child(
                h_flex()
                    .gap_4()
                    .child(Self::checkbox(
                        "durable",
                        t!("new_queue.durable").into(),
                        self.durable,
                        |this, v| this.durable = v,
                        cx,
                    ))
                    .child(Self::checkbox(
                        "auto-delete",
                        t!("new_queue.auto_delete").into(),
                        self.auto_delete,
                        |this, v| this.auto_delete = v,
                        cx,
                    ))
                    .child(Self::checkbox(
                        "internal",
                        t!("new_exchange.internal").into(),
                        self.internal,
                        |this, v| this.internal = v,
                        cx,
                    )),
            )
            .child(field(
                t!("new_exchange.alternate"),
                Some(t!("new_exchange.alternate_hint").into()),
                Input::new(&self.alternate),
                cx,
            ))
            .child(field(
                t!("binding_form.arguments"),
                Some(t!("common.optional").into()),
                Textarea::new(&self.arguments).h(px(64.)),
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
                        Button::new("create")
                            .label(t!("new_exchange.create"))
                            .small()
                            .primary()
                            .loading(self.saving)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
