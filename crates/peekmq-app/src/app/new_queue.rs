//! The "New queue" dialog: a small form that validates locally, then creates
//! the queue and tells the main view which queue to select.

use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputState},
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{ConnectionProfile, NewQueue, QueueKey, QueueType};

use crate::i18n::{input_error_text, queue_type_name};
use crate::{error_text, runtime};
use rust_i18n::t;

/// Emitted once the queue exists, so the main view can refresh and select it.
pub struct QueueCreated(pub QueueKey);

pub struct NewQueueForm {
    profile: ConnectionProfile,
    vhosts: Vec<String>,
    vhost: String,
    kind: QueueType,
    durable: bool,
    auto_delete: bool,
    name: Entity<InputState>,
    ttl: Entity<InputState>,
    max_length: Entity<InputState>,
    dlx: Entity<InputState>,
    dlk: Entity<InputState>,
    error: Option<String>,
    saving: bool,
    _save: Option<Task<()>>,
}

impl EventEmitter<QueueCreated> for NewQueueForm {}

fn digits_only(text: &str, _: &mut App) -> bool {
    text.chars().all(|c| c.is_ascii_digit())
}

impl NewQueueForm {
    pub fn new(
        profile: ConnectionProfile,
        mut vhosts: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        if vhosts.is_empty() {
            vhosts.push("/".into());
        }
        let vhost = if vhosts.iter().any(|v| v == "/") {
            "/".to_string()
        } else {
            vhosts[0].clone()
        };
        let name =
            cx.new(|cx| InputState::new(window, cx).placeholder(t!("new_queue.name_placeholder")));
        let ttl = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("new_queue.ms_placeholder"))
                .validate(digits_only)
        });
        let max_length = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t!("new_queue.messages_placeholder"))
                .validate(digits_only)
        });
        let dlx = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("new_queue.exchange_placeholder"))
        });
        let dlk = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t!("new_queue.routing_key_placeholder"))
        });
        name.update(cx, |input, cx| input.focus(window, cx));
        Self {
            profile,
            vhosts,
            vhost,
            kind: QueueType::Classic,
            durable: true,
            auto_delete: false,
            name,
            ttl,
            max_length,
            dlx,
            dlk,
            error: None,
            saving: false,
            _save: None,
        }
    }

    fn set_kind(&mut self, kind: QueueType, cx: &mut Context<Self>) {
        self.kind = kind;
        if kind.requires_durable() {
            self.durable = true;
            self.auto_delete = false;
        }
        self.error = None;
        cx.notify();
    }

    fn collect(&self, cx: &App) -> NewQueue {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let number = |input: &Entity<InputState>| text(input).parse::<u64>().ok();
        let optional = |input: &Entity<InputState>| Some(text(input)).filter(|s| !s.is_empty());
        NewQueue {
            vhost: self.vhost.clone(),
            name: text(&self.name),
            kind: self.kind,
            durable: self.durable,
            auto_delete: self.auto_delete,
            message_ttl_ms: number(&self.ttl),
            max_length: number(&self.max_length),
            dead_letter_exchange: optional(&self.dlx),
            dead_letter_routing_key: optional(&self.dlk),
        }
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        let queue = self.collect(cx);
        if let Err(err) = queue.validate() {
            self.error = Some(input_error_text(err));
            cx.notify();
            return;
        }
        self.saving = true;
        self.error = None;
        cx.notify();

        let profile = self.profile.clone();
        self._save = Some(cx.spawn(async move |this, cx| {
            let request = queue.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::create_queue(&profile, &request).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(())) => cx.emit(QueueCreated(queue.key())),
                    Ok(Err(err)) => this.error = Some(error_text(&err)),
                    Err(join) => this.error = Some(t!("error.task", reason = join).into()),
                }
                cx.notify();
            });
        }));
    }
}

fn field(
    label: impl Into<SharedString>,
    hint: Option<SharedString>,
    input: impl IntoElement,
    cx: &App,
) -> Div {
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(label.into())
                .children(hint.map(|h| {
                    div()
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(h)
                })),
        )
        .child(input)
}

impl Render for NewQueueForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        let is_stream = kind == QueueType::Stream;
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
            .children(QueueType::ALL.into_iter().map(|t| {
                Button::new(t.as_str())
                    .label(queue_type_name(t))
                    .xsmall()
                    .outline()
                    .selected(t == kind)
                    .on_click(cx.listener(move |this, _, _, cx| this.set_kind(t, cx)))
            }));

        v_flex()
            .gap_3()
            .child(field(t!("new_queue.vhost"), None, vhost_buttons, cx))
            .child(field(
                t!("new_queue.name"),
                None,
                Input::new(&self.name).aria_label(t!("new_queue.name")),
                cx,
            ))
            .child(field(
                t!("new_queue.type"),
                Some(
                    match kind {
                        QueueType::Classic => t!("new_queue.hint.classic"),
                        QueueType::Quorum => t!("new_queue.hint.quorum"),
                        QueueType::Stream => t!("new_queue.hint.stream"),
                    }
                    .into(),
                ),
                type_buttons,
                cx,
            ))
            .child(
                h_flex()
                    .gap_4()
                    .child(
                        Checkbox::new("durable")
                            .label(t!("new_queue.durable").to_string())
                            .checked(self.durable)
                            .disabled(kind.requires_durable())
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.durable = *checked;
                                cx.notify();
                            })),
                    )
                    .child(
                        Checkbox::new("auto-delete")
                            .label(t!("new_queue.auto_delete").to_string())
                            .checked(self.auto_delete)
                            .disabled(kind.requires_durable())
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.auto_delete = *checked;
                                cx.notify();
                            })),
                    ),
            )
            .when(!is_stream, |form| {
                form.child(
                    h_flex()
                        .gap_3()
                        .child(
                            field(
                                t!("new_queue.ttl"),
                                Some(t!("common.optional").into()),
                                Input::new(&self.ttl),
                                cx,
                            )
                            .flex_1(),
                        )
                        .child(
                            field(
                                t!("new_queue.max_length"),
                                Some(t!("common.optional").into()),
                                Input::new(&self.max_length),
                                cx,
                            )
                            .flex_1(),
                        ),
                )
                .child(
                    h_flex()
                        .gap_3()
                        .child(
                            field(
                                t!("new_queue.dlx"),
                                Some(t!("common.optional").into()),
                                Input::new(&self.dlx),
                                cx,
                            )
                            .flex_1(),
                        )
                        .child(
                            field(
                                t!("new_queue.dlk"),
                                Some(t!("common.optional").into()),
                                Input::new(&self.dlk),
                                cx,
                            )
                            .flex_1(),
                        ),
                )
            })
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
                            .label(t!("new_queue.create"))
                            .small()
                            .primary()
                            .loading(self.saving)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            )
    }
}
