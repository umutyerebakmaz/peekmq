//! Publishing, reading ("Get messages"), bindings and moving for the selected
//! queue: the dialogs that start them and the Messages tab that shows reads.
//!
//! "Get messages" consumes and requeues, so it is only run after the user
//! has read what that does and confirmed.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    alert::Alert,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::Input,
    notification::Notification,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    BindingInfo, CoreError, MAX_GET, PayloadEncoding, QueueKey, ReadMessage, TRUNCATE_BYTES,
};
use rust_i18n::t;

use super::binding_form::BindingForm;
use super::move_form::MoveForm;
use super::publish_form::PublishForm;
use super::{DetailState, FormDone, MessagesState, PeekMq};
use crate::i18n::message_error_text;
use crate::{error_text, format, runtime};

impl PeekMq {
    /// Opens `form` in a dialog; when it reports done, closes the dialog,
    /// shows the outcome and refreshes the data.
    fn open_form<F: Render + EventEmitter<FormDone>>(
        &mut self,
        title: String,
        width: f32,
        form: Entity<F>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let subscription =
            cx.subscribe_in(&form, window, |this, _, done: &FormDone, window, cx| {
                window.close_dialog(cx);
                let note = if done.warning {
                    Notification::warning(done.message.clone())
                } else {
                    Notification::success(done.message.clone())
                };
                window.push_notification(note, cx);
                this.start_polling(cx);
            });
        // Replaced by the next dialog; dropped with the view.
        self._form_events = Some(subscription);
        window.open_dialog(cx, move |dialog, _, _| {
            dialog.title(title.clone()).w(px(width)).child(form.clone())
        });
    }

    pub(super) fn open_publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        let form = cx.new(|cx| PublishForm::new(profile, &key, window, cx));
        let title = t!("publish.title", name = key.name).to_string();
        self.open_form(title, 560., form, window, cx);
    }

    pub(super) fn open_move(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), DetailState::Ready(detail)) = (self.profile.clone(), &self.detail)
        else {
            return;
        };
        let key = detail.key.clone();
        let messages = detail.messages;
        let title = t!("move.title", name = key.name).to_string();
        let form = cx.new(|cx| MoveForm::new(profile, key, messages, window, cx));
        self.open_form(title, 500., form, window, cx);
    }

    pub(super) fn open_add_binding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        // Load the exchanges first so the form opens with a real list.
        cx.spawn_in(window, async move |this, cx| {
            let request = profile.clone();
            let vhost = key.vhost.clone();
            let exchanges = runtime()
                .spawn(async move { peekmq_core::list_exchanges(&request, &vhost).await })
                .await
                .ok()
                .and_then(Result::ok)
                .unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                let title = t!("binding_form.title", name = key.name).to_string();
                let form = cx.new(|cx| BindingForm::new(profile, key, exchanges, window, cx));
                this.open_form(title, 520., form, window, cx);
            });
        })
        .detach();
    }

    pub(super) fn confirm_remove_binding(
        &mut self,
        binding: BindingInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        let routing_key = if binding.routing_key.is_empty() {
            t!("binding.empty_key").to_string()
        } else {
            binding.routing_key.clone()
        };
        let title = t!("unbind.title").to_string();
        let description = t!(
            "unbind.description",
            exchange = binding.source,
            queue = key.name,
            key = routing_key
        )
        .to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let binding = binding.clone();
            let key = key.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("unbind.ok"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let (binding, key) = (binding.clone(), key.clone());
                    let _ =
                        view.update(cx, |this, cx| this.remove_binding(key, binding, window, cx));
                    true
                })
        });
    }

    fn remove_binding(
        &mut self,
        key: QueueKey,
        binding: BindingInfo,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let exchange = binding.source.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::remove_binding(&profile, &key, &binding).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update_in(cx, |this, window, cx| {
                let note = match result {
                    Ok(()) => Notification::success(t!("unbind.done", exchange = exchange)),
                    Err(err) => Notification::error(error_text(&err)),
                };
                window.push_notification(note, cx);
                this.start_polling(cx);
            });
        })
        .detach();
    }

    /// "Get messages" changes the queue, so say how before doing it.
    pub(super) fn confirm_get_messages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(key) = self.selected.clone() else {
            return;
        };
        let count = self
            .get_count
            .read(cx)
            .value()
            .trim()
            .parse::<u32>()
            .unwrap_or(0);
        if !(1..=MAX_GET).contains(&count) {
            self.messages = MessagesState::Failed(message_error_text(
                &peekmq_core::MessageInputError::InvalidCount,
            ));
            cx.notify();
            return;
        }
        let title = t!("get.confirm_title", name = key.name).to_string();
        let description = t!("get.confirm_description", count = count).to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let key = key.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("get.confirm_ok"))
                .ok_variant(ButtonVariant::Warning)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, _, cx| {
                    let key = key.clone();
                    let _ = view.update(cx, |this, cx| this.get_messages(key, count, cx));
                    true
                })
        });
    }

    fn get_messages(&mut self, key: QueueKey, count: u32, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        self.messages = MessagesState::Loading;
        cx.notify();
        self._messages_load = Some(cx.spawn(async move |this, cx| {
            let request = key.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::get_messages(&profile, &request, count).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_ref() != Some(&key) {
                    return;
                }
                this.messages = match result {
                    Ok(messages) => MessagesState::Ready(messages),
                    Err(err) => MessagesState::Failed(error_text(&err)),
                };
                this.start_polling(cx);
            });
        }));
    }

    pub(super) fn render_messages_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme();
        let loading = matches!(self.messages, MessagesState::Loading);
        let controls = h_flex()
            .gap_2()
            .items_center()
            .child(
                Button::new("publish-message")
                    .label(t!("publish.open"))
                    .small()
                    .primary()
                    .on_click(cx.listener(|this, _, window, cx| this.open_publish(window, cx))),
            )
            .child(div().flex_1())
            .child(
                div().w(px(56.)).child(
                    Input::new(&self.get_count)
                        .small()
                        .aria_label(t!("get.count")),
                ),
            )
            .child(
                Button::new("get-messages")
                    .label(t!("get.open"))
                    .small()
                    .warning()
                    .loading(loading)
                    .on_click(
                        cx.listener(|this, _, window, cx| this.confirm_get_messages(window, cx)),
                    ),
            );

        let warning = Alert::warning("get-warning", t!("get.warning").to_string())
            .title(t!("get.warning_title"))
            .small();

        let body: AnyElement = match &self.messages {
            MessagesState::Idle => muted(&t!("get.idle"), cx),
            MessagesState::Loading => muted(&t!("detail.loading"), cx),
            MessagesState::Failed(err) => div()
                .text_sm()
                .text_color(theme.danger)
                .child(err.clone())
                .into_any_element(),
            MessagesState::Ready(messages) if messages.is_empty() => muted(&t!("get.empty"), cx),
            MessagesState::Ready(messages) => v_flex()
                .gap_2()
                .children(
                    messages
                        .iter()
                        .enumerate()
                        .map(|(ix, m)| message_card(ix, m, cx)),
                )
                .into_any_element(),
        };

        v_flex()
            .gap_3()
            .child(controls)
            .child(warning)
            .child(body)
            .into_any_element()
    }
}

fn muted(text: &str, cx: &App) -> AnyElement {
    div()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

fn message_card(ix: usize, m: &ReadMessage, cx: &App) -> impl IntoElement {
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
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .child(format!("#{}", ix + 1)),
                )
                .child(div().flex_1())
                .when(m.encoding == PayloadEncoding::Base64, |this| {
                    this.child(
                        Tag::secondary()
                            .xsmall()
                            .child(t!("get.binary").to_string()),
                    )
                })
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
                        .child(format::bytes(m.payload_bytes)),
                ),
        )
        .child(
            div()
                .p_2()
                .rounded_sm()
                .bg(theme.secondary.opacity(0.5))
                .font_family(theme.mono_font_family.clone())
                .text_xs()
                .max_h(px(180.))
                .overflow_hidden()
                .child(if m.payload.is_empty() {
                    t!("get.empty_body").to_string()
                } else {
                    m.payload.clone()
                }),
        )
        .when(m.truncated(), |this| {
            this.child(div().text_xs().text_color(theme.warning).child(t!(
                "get.truncated",
                size = format::bytes(TRUNCATE_BYTES as u64)
            )))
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
