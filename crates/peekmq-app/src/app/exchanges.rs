//! The Exchanges page: the list, the panel for the selected exchange with its
//! bindings in and out, and the create, publish and delete actions.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    notification::Notification,
    table::DataTable,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    CoreError, DestinationKind, ExchangeBinding, ExchangeDetail, ExchangeKey, QueueKey,
};
use rust_i18n::t;

use super::detail_panel::{PANEL_WIDTH, message, rows, section_title, stat, text};
use super::new_exchange::{ExchangeCreated, NewExchangeForm};
use super::publish_form::{PublishForm, PublishTarget};
use super::{Page, PeekMq};
use crate::exchange_table::exchange_label;
use crate::{error_text, format, runtime};

/// What the panel shows for the selected exchange.
pub(super) enum ExchangeDetailState {
    Loading,
    Ready(Box<ExchangeDetail>),
    Failed(String),
    /// The exchange was deleted while selected.
    Missing,
}

impl PeekMq {
    pub(super) fn select_exchange(&mut self, key: ExchangeKey, cx: &mut Context<Self>) {
        if self.selected_exchange.as_ref() == Some(&key) {
            return;
        }
        self.selected_exchange = Some(key);
        self.exchange_detail = ExchangeDetailState::Loading;
        self.load_exchange_detail(cx);
        cx.notify();
    }

    pub(super) fn close_exchange_detail(&mut self, cx: &mut Context<Self>) {
        self.selected_exchange = None;
        self._exchange_load = None;
        self.exchange_table
            .update(cx, |table, cx| table.clear_selection(cx));
        cx.notify();
    }

    /// (Re)reads the selected exchange. Called on selection and after every poll.
    pub(super) fn load_exchange_detail(&mut self, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected_exchange.clone())
        else {
            return;
        };
        self._exchange_load = Some(cx.spawn(async move |this, cx| {
            let request = key.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::load_exchange_detail(&profile, &request).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selected_exchange.as_ref() != Some(&key) {
                    return;
                }
                this.exchange_detail = match result {
                    Ok(Ok(detail)) => ExchangeDetailState::Ready(Box::new(detail)),
                    Ok(Err(CoreError::ExchangeMissing(_))) => ExchangeDetailState::Missing,
                    // Keep showing the last good data on a transient error.
                    Ok(Err(err)) => match this.exchange_detail {
                        ExchangeDetailState::Ready(_) => return,
                        _ => ExchangeDetailState::Failed(error_text(&err)),
                    },
                    Err(join) => {
                        ExchangeDetailState::Failed(t!("error.task", reason = join).into())
                    }
                };
                cx.notify();
            });
        }));
    }

    /// Takes a fresh exchange list from a poll.
    pub(super) fn apply_exchanges(
        &mut self,
        exchanges: Vec<peekmq_core::ExchangeSummary>,
        cx: &mut Context<Self>,
    ) {
        let selected = self.selected_exchange.clone();
        let still_listed = self.exchange_table.update(cx, |table, cx| {
            table.delegate_mut().set_exchanges(exchanges);
            table.refresh(cx);
            let row = selected.as_ref().and_then(|k| table.delegate().row_of(k));
            if let Some(row) = row {
                table.set_selected_row(row, cx);
            }
            cx.notify();
            selected
                .as_ref()
                .is_some_and(|k| table.delegate().contains(k))
        });
        if self.selected_exchange.is_some() {
            if still_listed {
                self.load_exchange_detail(cx);
            } else {
                self.exchange_detail = ExchangeDetailState::Missing;
            }
        }
    }

    /// Jumps to a binding's destination or source: a queue opens on the
    /// Queues page, an exchange stays here.
    fn go_to(
        &mut self,
        vhost: String,
        name: String,
        kind: DestinationKind,
        cx: &mut Context<Self>,
    ) {
        match kind {
            DestinationKind::Queue => {
                self.page = Page::Queues;
                self.select_queue(QueueKey { vhost, name }, cx);
            }
            DestinationKind::Exchange => self.select_exchange(ExchangeKey { vhost, name }, cx),
        }
        cx.notify();
    }

    // ------------------------------------------------------------ actions

    fn open_new_exchange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        // Load vhosts and exchange types first so the form opens with real lists.
        cx.spawn_in(window, async move |this, cx| {
            let request = profile.clone();
            let (vhosts, types) = runtime()
                .spawn(async move {
                    (
                        peekmq_core::list_vhosts(&request).await,
                        peekmq_core::list_exchange_types(&request).await,
                    )
                })
                .await
                .map(|(v, t)| (v.unwrap_or_default(), t.unwrap_or_default()))
                .unwrap_or_default();
            let _ = this.update_in(cx, |this, window, cx| {
                let form = cx.new(|cx| NewExchangeForm::new(profile, vhosts, types, window, cx));
                let subscription = cx.subscribe_in(
                    &form,
                    window,
                    |this, _, ExchangeCreated(key), window, cx| {
                        window.close_dialog(cx);
                        window.push_notification(
                            Notification::success(t!("exchange.created", name = key.name)),
                            cx,
                        );
                        this.select_exchange(key.clone(), cx);
                        this.start_polling(cx);
                    },
                );
                this._form_events = Some(subscription);
                window.open_dialog(cx, move |dialog, _, _| {
                    dialog
                        .title(t!("exchange.new"))
                        .w(px(540.))
                        .child(form.clone())
                });
            });
        })
        .detach();
    }

    fn open_exchange_publish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected_exchange.clone())
        else {
            return;
        };
        let title = t!("exchange.publish_title", name = exchange_label(&key.name)).to_string();
        let form = cx.new(|cx| PublishForm::new(profile, PublishTarget::Exchange(key), window, cx));
        self.open_form(title, 560., form, window, cx);
    }

    fn confirm_delete_exchange(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ExchangeDetailState::Ready(detail) = &self.exchange_detail else {
            return;
        };
        let key = detail.summary.key();
        if key.is_builtin() {
            return;
        }
        let bindings = detail.outgoing.len() + detail.incoming.len();
        let title = t!("exchange.delete_title", name = key.name).to_string();
        let description = format!(
            "{} {}",
            t!("exchange.delete_description"),
            t!("exchange.delete_bindings", count = bindings)
        );
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let key = key.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("exchange.delete_ok"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let key = key.clone();
                    let _ = view.update(cx, |this, cx| this.delete_exchange(key, window, cx));
                    true
                })
        });
    }

    fn delete_exchange(&mut self, key: ExchangeKey, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let request = key.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::delete_exchange(&profile, &request).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update_in(cx, |this, window, cx| {
                let note = match &result {
                    Ok(()) => {
                        if this.selected_exchange.as_ref() == Some(&key) {
                            this.close_exchange_detail(cx);
                        }
                        Notification::success(t!("exchange.deleted", name = key.name))
                    }
                    Err(err) => Notification::error(error_text(err)),
                };
                window.push_notification(note, cx);
                this.start_polling(cx);
            });
        })
        .detach();
    }

    // ------------------------------------------------------------ rendering

    pub(super) fn render_exchanges(&self, cx: &mut Context<Self>) -> AnyElement {
        if self.snapshot.is_none() {
            return self.render_connect_form(cx).into_any_element();
        }
        let panel = self.render_exchange_panel(cx);
        v_flex()
            .size_full()
            .gap_3()
            .child(
                h_flex().justify_end().child(
                    Button::new("new-exchange")
                        .label(t!("exchange.new"))
                        .small()
                        .primary()
                        .on_click(
                            cx.listener(|this, _, window, cx| this.open_new_exchange(window, cx)),
                        ),
                ),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(DataTable::new(&self.exchange_table).stripe(false)),
                    )
                    .children(panel),
            )
            .into_any_element()
    }

    fn render_exchange_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.selected_exchange.as_ref()?;
        let theme = cx.theme().clone();
        let ready = matches!(self.exchange_detail, ExchangeDetailState::Ready(_));
        let builtin = key.is_builtin();

        let header = h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .justify_between()
            .border_b_1()
            .border_color(theme.border)
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(exchange_label(&key.name)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .child(t!("detail.vhost", vhost = key.vhost)),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(ready, |actions| {
                        actions
                            .child(
                                Button::new("publish-exchange")
                                    .outline()
                                    .xsmall()
                                    .label(t!("publish.open"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_exchange_publish(window, cx)
                                    })),
                            )
                            .when(!builtin, |actions| {
                                actions.child(
                                    Button::new("delete-exchange")
                                        .danger()
                                        .xsmall()
                                        .label(t!("detail.delete"))
                                        .tooltip(t!("exchange.delete_tooltip"))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.confirm_delete_exchange(window, cx)
                                        })),
                                )
                            })
                    })
                    .child(
                        Button::new("close-exchange")
                            .ghost()
                            .xsmall()
                            .label("✕")
                            .tooltip(t!("detail.close"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_exchange_detail(cx))),
                    ),
            );

        let body: AnyElement = match &self.exchange_detail {
            ExchangeDetailState::Loading => message(&t!("detail.loading"), cx),
            ExchangeDetailState::Failed(err) => {
                message(&t!("detail.load_failed", reason = err), cx)
            }
            ExchangeDetailState::Missing => message(&t!("exchange.missing"), cx),
            ExchangeDetailState::Ready(detail) => div()
                .id("exchange-scroll")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p_4()
                .child(self.render_exchange_body(detail, cx))
                .into_any_element(),
        };

        Some(
            v_flex()
                .w(px(PANEL_WIDTH))
                .h_full()
                .flex_none()
                .rounded_lg()
                .border_1()
                .border_color(theme.border)
                .bg(theme.background)
                .overflow_hidden()
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_exchange_body(&self, d: &ExchangeDetail, cx: &mut Context<Self>) -> AnyElement {
        let yes_no = |value: bool| {
            text(if value {
                t!("common.yes")
            } else {
                t!("common.no")
            })
        };
        let s = &d.summary;
        let details: Vec<(String, AnyElement)> = vec![
            (t!("detail.type").into(), text(s.kind.clone())),
            (t!("new_queue.durable").into(), yes_no(d.durable)),
            (t!("new_queue.auto_delete").into(), yes_no(d.auto_delete)),
            (t!("new_exchange.internal").into(), yes_no(s.internal)),
            (
                t!("detail.policy").into(),
                text(
                    d.policy
                        .clone()
                        .unwrap_or_else(|| t!("detail.no_policy").into()),
                ),
            ),
        ];
        let arguments: Vec<(String, AnyElement)> = d
            .arguments
            .iter()
            .map(|(k, v)| (k.clone(), text(v.clone())))
            .collect();
        let vhost = s.vhost.clone();
        let default = s.name.is_empty();

        v_flex()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(stat(
                        &t!("exchange.rate_in"),
                        format::rate(s.publish_in_rate),
                        cx,
                    ))
                    .child(stat(
                        &t!("exchange.rate_out"),
                        format::rate(s.publish_out_rate),
                        cx,
                    )),
            )
            .when(!s.features.is_empty(), |this| {
                this.child(
                    h_flex().gap_1().flex_wrap().children(
                        s.features
                            .iter()
                            .map(|f| Tag::secondary().xsmall().child(f.label.clone())),
                    ),
                )
            })
            .child(section_title(&t!("detail.section.details"), cx))
            .child(rows(details, cx))
            .when(!arguments.is_empty(), |this| {
                this.child(section_title(&t!("detail.section.arguments"), cx))
                    .child(rows(arguments, cx))
            })
            .child(section_title(
                &t!("exchange.outgoing", count = d.outgoing.len()),
                cx,
            ))
            .child(if default {
                message(&t!("exchange.default_bindings"), cx)
            } else {
                self.binding_list("out", &d.outgoing, &vhost, true, cx)
            })
            .when(!default, |this| {
                this.child(section_title(
                    &t!("exchange.incoming", count = d.incoming.len()),
                    cx,
                ))
                .child(self.binding_list("in", &d.incoming, &vhost, false, cx))
            })
            .into_any_element()
    }

    /// Outgoing bindings name their destination, incoming ones their source
    /// (always an exchange). Each name jumps to that queue or exchange.
    fn binding_list(
        &self,
        id: &'static str,
        bindings: &[ExchangeBinding],
        vhost: &str,
        outgoing: bool,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if bindings.is_empty() {
            return message(&t!("exchange.no_bindings"), cx);
        }
        let theme = cx.theme().clone();
        v_flex()
            .gap_2()
            .children(bindings.iter().enumerate().map(|(ix, b)| {
                let (label, name, kind) = if outgoing {
                    (
                        match b.destination_kind {
                            DestinationKind::Queue => t!("exchange.to_queue"),
                            DestinationKind::Exchange => t!("exchange.to_exchange"),
                        },
                        b.destination.clone(),
                        b.destination_kind,
                    )
                } else {
                    (
                        t!("binding.from"),
                        b.source.clone(),
                        DestinationKind::Exchange,
                    )
                };
                let target = (vhost.to_string(), name.clone());
                v_flex()
                    .p_3()
                    .gap_1()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.border)
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(div().text_color(theme.muted_foreground).child(label))
                            .child(
                                Button::new((id, ix))
                                    .link()
                                    .xsmall()
                                    .label(exchange_label(&name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let (vhost, name) = target.clone();
                                        this.go_to(vhost, name, kind, cx)
                                    })),
                            ),
                    )
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .text_color(theme.muted_foreground)
                                    .child(t!("binding.key")),
                            )
                            .child(if b.routing_key.is_empty() {
                                t!("binding.empty_key").to_string()
                            } else {
                                b.routing_key.clone()
                            }),
                    )
                    .when(!b.arguments.is_empty(), |this| {
                        this.child(
                            div()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(b.arguments.clone()),
                        )
                    })
            }))
            .into_any_element()
    }
}
