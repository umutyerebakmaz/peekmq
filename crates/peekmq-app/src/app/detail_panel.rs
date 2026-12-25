//! The right-hand panel for the selected queue: overview, consumers, bindings.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    tab::{Tab, TabBar},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{QueueDetail, QueueHealth};

use super::overview::uptime;
use super::queue_charts::QueueCharts;
use super::replicas::has_replicas;
use super::{DetailState, DetailTab, PeekMq};
use crate::format;
use crate::live_plot::unix_ms;
use rust_i18n::t;

/// Panels that do not follow the width the user drags (Admin).
pub(super) const PANEL_WIDTH: f32 = 440.;

impl PeekMq {
    pub(super) fn render_detail_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let key = self.selected.as_ref()?;
        let border = cx.theme().border;
        let muted = cx.theme().muted_foreground;
        let background = cx.theme().background;

        let header = h_flex()
            .px_4()
            .py_3()
            .gap_2()
            .justify_between()
            .border_b_1()
            .border_color(border)
            .child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(key.name.clone()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(t!("detail.vhost", vhost = key.vhost)),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap_1()
                    .when(matches!(self.detail, DetailState::Ready(_)), |actions| {
                        actions
                            .child(
                                Button::new("move-messages")
                                    .outline()
                                    .xsmall()
                                    .label(t!("detail.move"))
                                    .tooltip(t!("detail.move_tooltip"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.open_move(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("purge-queue")
                                    .outline()
                                    .xsmall()
                                    .label(t!("detail.purge"))
                                    .tooltip(t!("detail.purge_tooltip"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_purge(window, cx)
                                    })),
                            )
                            .child(
                                Button::new("delete-queue")
                                    .danger()
                                    .xsmall()
                                    .label(t!("detail.delete"))
                                    .tooltip(t!("detail.delete_tooltip"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.confirm_delete(window, cx)
                                    })),
                            )
                    })
                    .child(
                        Button::new("close-detail")
                            .ghost()
                            .xsmall()
                            .label("✕")
                            .tooltip(t!("detail.close"))
                            .on_click(cx.listener(|this, _, _, cx| this.close_detail(cx))),
                    ),
            );

        let body: AnyElement = match &self.detail {
            DetailState::Loading => message(&t!("detail.loading"), cx),
            DetailState::Failed(err) => message(&t!("detail.load_failed", reason = err), cx),
            DetailState::Missing => message(&t!("detail.missing"), cx),
            DetailState::Ready(detail) => self.render_detail_body(detail, cx),
        };

        Some(
            v_flex()
                .w_full()
                .h_full()
                .flex_none()
                .rounded_lg()
                .border_1()
                .border_color(border)
                .bg(background)
                .overflow_hidden()
                .child(header)
                .child(body)
                .into_any_element(),
        )
    }

    fn render_detail_body(&self, d: &QueueDetail, cx: &mut Context<Self>) -> AnyElement {
        let mut tabs = vec![
            (DetailTab::Overview, t!("detail.tab.overview").to_string()),
            (DetailTab::Messages, t!("detail.tab.messages").to_string()),
            (
                DetailTab::Consumers,
                t!("detail.tab.consumers", count = d.consumers.len()).to_string(),
            ),
            (
                DetailTab::Bindings,
                t!("detail.tab.bindings", count = d.bindings.len()).to_string(),
            ),
        ];
        if has_replicas(&d.kind) {
            tabs.push((
                DetailTab::Replicas,
                t!("detail.tab.replicas", count = d.members.len()).to_string(),
            ));
        }
        // A tab the queue does not have (Replicas on a classic queue) falls
        // back to the overview.
        let current = match tabs.iter().any(|(t, _)| *t == self.detail_tab) {
            true => self.detail_tab,
            false => DetailTab::Overview,
        };
        let order: Vec<DetailTab> = tabs.iter().map(|(t, _)| *t).collect();
        let selected = tabs.iter().position(|(t, _)| *t == current).unwrap_or(0);
        let view = cx.entity().downgrade();
        let bar = TabBar::new("detail-tabs")
            .underline()
            .small()
            .px_2()
            .selected_index(selected)
            .on_click(move |ix: &usize, _, cx| {
                let tab = order[*ix];
                let _ = view.update(cx, |this, cx| {
                    this.detail_tab = tab;
                    this.load_replicas(cx);
                    cx.notify();
                });
            })
            .children(tabs.into_iter().map(|(_, label)| Tab::new().label(label)));

        let content = match current {
            DetailTab::Overview => overview(d, &self.queue_charts, cx),
            DetailTab::Consumers => consumers(d, cx),
            DetailTab::Messages => self.render_messages_tab(cx),
            DetailTab::Bindings => bindings(d, cx),
            DetailTab::Replicas => self.render_replicas_tab(cx),
        };

        v_flex()
            .flex_1()
            .min_h_0()
            .child(bar)
            .child(
                div()
                    .id("detail-scroll")
                    .track_scroll(&self.detail_scroll)
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p_4()
                    .child(content),
            )
            .into_any_element()
    }
}

pub(super) fn message(text: &str, cx: &App) -> AnyElement {
    div()
        .p_4()
        .text_sm()
        .text_color(cx.theme().muted_foreground)
        .child(text.to_string())
        .into_any_element()
}

pub(super) fn section_title(title: &str, cx: &App) -> impl IntoElement {
    div()
        .pt_2()
        .text_xs()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().muted_foreground)
        .child(title.to_uppercase())
}

/// A bordered list of label / value rows.
pub(super) fn rows(items: Vec<(String, AnyElement)>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .children(items.into_iter().enumerate().map(|(ix, (label, value))| {
            h_flex()
                .px_3()
                .py_1p5()
                .gap_3()
                .justify_between()
                .text_sm()
                .when(ix > 0, |row| row.border_t_1().border_color(theme.border))
                .child(
                    div()
                        .flex_none()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().min_w_0().text_right().child(value))
        }))
}

pub(super) fn text(value: impl Into<SharedString>) -> AnyElement {
    div().child(value.into()).into_any_element()
}

pub(super) fn stat(label: &str, value: String, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .flex_1()
        .min_w(px(110.))
        .p_2()
        .rounded_md()
        .bg(theme.secondary.opacity(0.5))
        .child(
            div()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_lg()
                .font_weight(FontWeight::SEMIBOLD)
                .child(value),
        )
}

fn overview(d: &QueueDetail, charts: &Entity<QueueCharts>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let dot = match QueueHealth::from_state(&d.state) {
        QueueHealth::Ok => theme.success,
        QueueHealth::Idle => theme.muted_foreground,
        QueueHealth::Degraded => theme.warning,
        QueueHealth::Down => theme.danger,
    };

    let mut details: Vec<(String, AnyElement)> = vec![
        (
            t!("detail.state").into(),
            h_flex()
                .gap_2()
                .items_center()
                .justify_end()
                .child(div().size(px(7.)).rounded_full().bg(dot))
                .child(d.state.clone())
                .into_any_element(),
        ),
        (t!("detail.type").into(), text(d.kind.clone())),
        (t!("detail.node").into(), text(d.node.clone())),
    ];
    if let Some(leader) = &d.leader {
        details.push((t!("detail.leader").into(), text(leader.clone())));
    }
    if !d.members.is_empty() {
        details.push((t!("detail.members").into(), text(d.members.join(", "))));
    }
    details.push((
        t!("detail.message_bytes").into(),
        text(format::bytes(d.message_bytes)),
    ));
    details.push((t!("detail.memory").into(), text(format::bytes(d.memory))));
    if let Some(next) = d.next_delayed_at.filter(|_| d.delayed > 0) {
        let left = next.saturating_sub(unix_ms());
        details.push((
            t!("detail.next_delayed").into(),
            // Under a minute "0 min" would say nothing.
            text(match left {
                0..60_000 => t!("detail.within_a_minute").to_string(),
                _ => t!("detail.in_time", time = uptime(left)).to_string(),
            }),
        ));
    }
    if let Some(idle) = &d.idle_since {
        details.push((t!("detail.idle_since").into(), text(idle.clone())));
    }
    details.push((
        t!("detail.policy").into(),
        text(
            d.policy
                .clone()
                .unwrap_or_else(|| t!("detail.no_policy").into()),
        ),
    ));
    if !d.features.is_empty() {
        details.push((
            t!("detail.features").into(),
            h_flex()
                .gap_1()
                .flex_wrap()
                .justify_end()
                .children(
                    d.features
                        .iter()
                        .map(|f| Tag::secondary().xsmall().child(f.label.clone())),
                )
                .into_any_element(),
        ));
    }

    // Live counts are fresher than the last refresh.
    let (messages, ready, unacked) = match charts.read(cx).counts() {
        Some(now) => (now.ready + now.unacked + d.delayed, now.ready, now.unacked),
        None => (d.messages, d.ready, d.unacked),
    };

    let as_rows = |pairs: &[(String, String)]| -> Vec<(String, AnyElement)> {
        pairs
            .iter()
            .map(|(k, v)| (k.clone(), text(v.clone())))
            .collect()
    };

    v_flex()
        .gap_3()
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(stat(&t!("detail.messages"), format::count(messages), cx))
                .child(stat(&t!("detail.ready"), format::count(ready), cx))
                .child(stat(&t!("detail.unacked"), format::count(unacked), cx))
                .when(d.delayed > 0, |this| {
                    this.child(stat(&t!("column.delayed"), format::count(d.delayed), cx))
                }),
        )
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(stat(
                    &t!("detail.publish_rate"),
                    format::rate(d.publish_rate),
                    cx,
                ))
                .child(stat(
                    &t!("detail.deliver_rate"),
                    format::rate(d.deliver_rate),
                    cx,
                ))
                .child(stat(&t!("detail.ack_rate"), format::rate(d.ack_rate), cx)),
        )
        .child(charts.clone())
        .child(section_title(&t!("detail.section.details"), cx))
        .child(rows(details, cx))
        .when(!d.arguments.is_empty(), |this| {
            this.child(section_title(&t!("detail.section.arguments"), cx))
                .child(rows(as_rows(&d.arguments), cx))
        })
        .when(!d.effective_policy.is_empty(), |this| {
            this.child(section_title(&t!("detail.section.effective_policy"), cx))
                .child(rows(as_rows(&d.effective_policy), cx))
        })
        .into_any_element()
}

fn consumers(d: &QueueDetail, cx: &App) -> AnyElement {
    if d.consumers.is_empty() {
        return message(&t!("detail.no_consumers"), cx);
    }
    let theme = cx.theme();
    v_flex()
        .gap_2()
        .children(d.consumers.iter().map(|c| {
            let mut flags = vec![if c.ack_required {
                t!("consumer.manual_ack")
            } else {
                t!("consumer.auto_ack")
            }];
            if !c.active {
                flags.push(t!("consumer.waiting"));
            }
            if c.exclusive {
                flags.push(t!("consumer.exclusive"));
            }
            v_flex()
                .p_3()
                .gap_1()
                .rounded_md()
                .border_1()
                .border_color(theme.border)
                .child(
                    h_flex()
                        .justify_between()
                        .gap_2()
                        .child(
                            div()
                                .text_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(c.tag.clone()),
                        )
                        .child(
                            div()
                                .flex_none()
                                .text_xs()
                                .text_color(theme.muted_foreground)
                                .child(t!("consumer.prefetch", count = c.prefetch)),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(c.channel.clone()),
                )
                .child(
                    h_flex().gap_1().children(
                        flags
                            .into_iter()
                            .map(|f| Tag::secondary().xsmall().child(f.to_string())),
                    ),
                )
        }))
        .into_any_element()
}

fn bindings(d: &QueueDetail, cx: &mut Context<PeekMq>) -> AnyElement {
    let add = h_flex()
        .gap_2()
        .justify_end()
        .child(
            Button::new("show-routing")
                .label(t!("routing.show"))
                .small()
                .outline()
                .on_click(cx.listener(|this, _, _, cx| this.show_routing(cx))),
        )
        .child(
            Button::new("add-binding")
                .label(t!("binding_form.open"))
                .small()
                .primary()
                .on_click(cx.listener(|this, _, window, cx| this.open_add_binding(window, cx))),
        );
    let theme = cx.theme().clone();
    v_flex()
        .gap_2()
        .child(add)
        .children(d.bindings.iter().enumerate().map(|(ix, b)| {
            let remove = (!b.is_default_exchange()).then(|| {
                let binding = b.clone();
                Button::new(("remove-binding", ix))
                    .ghost()
                    .xsmall()
                    .label(t!("unbind.button"))
                    .tooltip(t!("unbind.tooltip"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.confirm_remove_binding(binding.clone(), window, cx)
                    }))
            });
            let source = if b.is_default_exchange() {
                t!("common.default_exchange").to_string()
            } else {
                b.source.clone()
            };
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
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(t!("binding.from")),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::MEDIUM)
                                .child(source),
                        )
                        .children(remove),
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
