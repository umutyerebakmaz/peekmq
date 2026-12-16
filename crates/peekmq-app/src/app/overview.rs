//! The Overview page: cluster nodes and their resources, churn, listening
//! ports and web contexts, and definitions export and import.
//!
//! Import changes the broker, so it first shows what the file would add and
//! overwrite, and asks.

use std::path::PathBuf;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant},
    h_flex,
    notification::Notification,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{BrokerOverview, ChurnStat, CoreError, DefinitionKind, ImportPlan, NodeInfo};
use rust_i18n::t;

use super::PeekMq;
use super::detail_panel::section_title;
use crate::{error_text, format, runtime};

/// `3 d 4 h`, `5 h 12 min`, `12 min`.
pub fn uptime(ms: u64) -> String {
    let minutes = ms / 60_000;
    let (days, hours, minutes) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    if days > 0 {
        t!("uptime.days", days = days, hours = hours).into()
    } else if hours > 0 {
        t!("uptime.hours", hours = hours, minutes = minutes).into()
    } else {
        t!("uptime.minutes", minutes = minutes).into()
    }
}

fn definition_kind(kind: DefinitionKind) -> String {
    match kind {
        DefinitionKind::Users => t!("definitions.kind.users"),
        DefinitionKind::Vhosts => t!("definitions.kind.vhosts"),
        DefinitionKind::Permissions => t!("definitions.kind.permissions"),
        DefinitionKind::TopicPermissions => t!("definitions.kind.topic_permissions"),
        DefinitionKind::Parameters => t!("definitions.kind.parameters"),
        DefinitionKind::GlobalParameters => t!("definitions.kind.global_parameters"),
        DefinitionKind::Policies => t!("definitions.kind.policies"),
        DefinitionKind::Queues => t!("definitions.kind.queues"),
        DefinitionKind::Exchanges => t!("definitions.kind.exchanges"),
        DefinitionKind::Bindings => t!("definitions.kind.bindings"),
    }
    .into()
}

/// Where a file dialog starts: the home folder when there is one.
fn start_folder() -> PathBuf {
    std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."))
}

impl PeekMq {
    fn notify_error(&self, message: String, window: &mut Window, cx: &mut App) {
        window.push_notification(Notification::error(message), cx);
    }

    fn export_definitions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let target = cx.prompt_for_new_path(&start_folder(), Some("rabbitmq-definitions.json"));
        cx.spawn_in(window, async move |this, cx| {
            let path = match target.await {
                Ok(Ok(Some(path))) => path,
                Ok(Ok(None)) | Err(_) => return, // cancelled
                Ok(Err(err)) => {
                    let message = t!("definitions.dialog_failed", reason = err).to_string();
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.notify_error(message, window, cx)
                    });
                    return;
                }
            };
            let shown = path.display().to_string();
            let result = runtime()
                .spawn(async move {
                    let text = peekmq_core::export_definitions(&profile).await?;
                    std::fs::write(&path, text).map_err(|e| CoreError::Http(e.to_string()))
                })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(()) => window.push_notification(
                    Notification::success(t!("definitions.exported", path = shown)),
                    cx,
                ),
                Err(err) => this.notify_error(error_text(&err), window, cx),
            });
        })
        .detach();
    }

    fn import_definitions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some(t!("definitions.import").to_string().into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(mut paths))) if !paths.is_empty() => paths.swap_remove(0),
                Ok(Ok(_)) | Err(_) => return, // cancelled
                Ok(Err(err)) => {
                    let message = t!("definitions.dialog_failed", reason = err).to_string();
                    let _ = this.update_in(cx, |this, window, cx| {
                        this.notify_error(message, window, cx)
                    });
                    return;
                }
            };
            let file_name = path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default();
            let request = profile.clone();
            let result = runtime()
                .spawn(async move {
                    let text = std::fs::read_to_string(&path)
                        .map_err(|e| CoreError::Http(e.to_string()))?;
                    let plan = peekmq_core::plan_import(&request, &text).await?;
                    Ok::<_, CoreError>((text, plan))
                })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((text, plan)) => this.confirm_import(file_name, text, plan, window, cx),
                Err(err) => this.notify_error(error_text(&err), window, cx),
            });
        })
        .detach();
    }

    fn confirm_import(
        &mut self,
        file_name: String,
        text: String,
        plan: ImportPlan,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if plan.is_empty() {
            window.push_notification(Notification::warning(t!("definitions.empty")), cx);
            return;
        }
        let lines: Vec<String> = plan
            .counts
            .iter()
            .map(|(kind, c)| {
                t!(
                    "definitions.plan_line",
                    kind = definition_kind(*kind),
                    new = c.new_entries(),
                    existing = c.existing
                )
                .to_string()
            })
            .collect();
        let mut description = format!("{}\n\n{}", t!("definitions.plan_intro"), lines.join("\n"));
        if plan.touches_access() {
            description.push_str(&format!("\n\n{}", t!("definitions.access_warning")));
        }
        let title = t!("definitions.confirm_title", file = file_name).to_string();
        let view = cx.entity().downgrade();
        window.open_alert_dialog(cx, move |alert, _, _| {
            let view = view.clone();
            let text = text.clone();
            alert
                .title(title.clone())
                .description(description.clone())
                .ok_text(t!("definitions.confirm_ok"))
                .ok_variant(ButtonVariant::Danger)
                .cancel_text(t!("common.cancel"))
                .show_cancel(true)
                .on_ok(move |_, window, cx| {
                    let text = text.clone();
                    let _ = view.update(cx, |this, cx| this.run_import(text, window, cx));
                    true
                })
        });
    }

    fn run_import(&mut self, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = runtime()
                .spawn(async move { peekmq_core::import_definitions(&profile, &text).await })
                .await
                .unwrap_or_else(|join| {
                    Err(CoreError::Http(t!("error.task", reason = join).into()))
                });
            let _ = this.update_in(cx, |this, window, cx| {
                match result {
                    Ok(()) => window
                        .push_notification(Notification::success(t!("definitions.imported")), cx),
                    Err(err) => this.notify_error(error_text(&err), window, cx),
                }
                this.start_polling(cx);
            });
        })
        .detach();
    }

    // ------------------------------------------------------------ rendering

    pub(super) fn render_overview(&self, cx: &mut Context<Self>) -> AnyElement {
        let Some(snapshot) = &self.snapshot else {
            return self.render_connect_form(cx).into_any_element();
        };
        let Some(broker) = &snapshot.broker else {
            return div()
                .p_4()
                .text_color(cx.theme().muted_foreground)
                .child(t!("detail.loading"))
                .into_any_element();
        };
        div()
            .id("overview-scroll")
            .size_full()
            .overflow_y_scroll()
            .child(
                v_flex()
                    .gap_3()
                    .pb_4()
                    .child(section_title(&t!("overview.nodes"), cx))
                    .child(
                        h_flex()
                            .gap_3()
                            .flex_wrap()
                            .items_start()
                            .children(broker.nodes.iter().map(|n| node_card(n, cx))),
                    )
                    .child(
                        h_flex()
                            .gap_3()
                            .items_start()
                            .child(churn_card(broker, cx))
                            .child(ports_card(broker, cx))
                            .child(self.definitions_card(cx)),
                    ),
            )
            .into_any_element()
    }

    fn definitions_card(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        card(cx)
            .flex_1()
            .min_w(px(260.))
            .child(card_title(&t!("overview.definitions"), cx))
            .child(
                div()
                    .text_sm()
                    .text_color(theme.muted_foreground)
                    .child(t!("definitions.hint")),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(theme.warning)
                    .child(t!("definitions.secret_warning")),
            )
            .child(
                h_flex()
                    .gap_2()
                    .child(
                        Button::new("export-definitions")
                            .label(t!("definitions.export"))
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.export_definitions(window, cx)
                            })),
                    )
                    .child(
                        Button::new("import-definitions")
                            .label(t!("definitions.import"))
                            .small()
                            .outline()
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.import_definitions(window, cx)
                            })),
                    ),
            )
    }
}

fn card(cx: &App) -> Div {
    let theme = cx.theme();
    v_flex()
        .p_4()
        .gap_3()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary.opacity(0.3))
}

/// `host:port`, with IPv6 hosts in brackets (`[::]:5672`).
fn socket(address: &str, port: u64) -> String {
    if address.contains(':') {
        format!("[{address}]:{port}")
    } else {
        format!("{address}:{port}")
    }
}

fn card_title(title: &str, cx: &App) -> impl IntoElement {
    div()
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.theme().foreground)
        .child(title.to_string())
}

/// A labelled bar: `used` of `total`, red when `alarm`.
fn meter(label: String, value: String, fraction: f64, alarm: bool, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let fraction = fraction.clamp(0.0, 1.0) as f32;
    let color = if alarm {
        theme.danger
    } else if fraction > 0.8 {
        theme.warning
    } else {
        theme.primary
    };
    v_flex()
        .gap_1()
        .child(
            h_flex()
                .justify_between()
                .text_xs()
                .child(div().text_color(theme.muted_foreground).child(label))
                .child(value),
        )
        .child(
            div()
                .h(px(6.))
                .w_full()
                .rounded_full()
                .bg(theme.secondary)
                .child(
                    div()
                        .h_full()
                        .w(relative(fraction))
                        .rounded_full()
                        .bg(color),
                ),
        )
}

fn ratio(used: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        used as f64 / total as f64
    }
}

fn node_card(n: &NodeInfo, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut tags: Vec<(String, bool)> = Vec::new();
    if !n.running {
        tags.push((t!("node.down").into(), true));
    }
    if n.mem_alarm {
        tags.push((t!("node.mem_alarm").into(), true));
    }
    if n.disk_free_alarm {
        tags.push((t!("node.disk_alarm").into(), true));
    }
    if !n.partitions.is_empty() {
        tags.push((
            t!("node.partitioned", nodes = n.partitions.join(", ")).into(),
            true,
        ));
    }
    if n.being_drained {
        tags.push((t!("node.draining").into(), false));
    }

    let disk_value = t!(
        "node.disk_value",
        free = format::bytes(n.disk_free),
        limit = format::bytes(n.disk_free_limit)
    )
    .to_string();
    // The bar fills as free space shrinks toward the limit.
    let disk_fraction = if n.disk_free == 0 {
        1.0
    } else {
        (n.disk_free_limit as f64 / n.disk_free as f64).min(1.0)
    };

    card(cx)
        .w(px(380.))
        .child(
            h_flex()
                .justify_between()
                .gap_2()
                .child(
                    h_flex()
                        .gap_2()
                        .items_center()
                        .min_w_0()
                        .child(
                            div()
                                .size(px(8.))
                                .rounded_full()
                                .flex_none()
                                .bg(if n.has_alarm() {
                                    theme.danger
                                } else {
                                    theme.success
                                }),
                        )
                        .child(
                            div()
                                .font_weight(FontWeight::SEMIBOLD)
                                .overflow_hidden()
                                .text_ellipsis()
                                .child(n.name.clone()),
                        ),
                )
                .child(Tag::secondary().xsmall().child(n.kind.clone())),
        )
        .when(!tags.is_empty(), |this| {
            this.child(h_flex().gap_1().flex_wrap().children(tags.into_iter().map(
                |(text, danger)| {
                    if danger {
                        Tag::danger().xsmall().child(text)
                    } else {
                        Tag::warning().xsmall().child(text)
                    }
                },
            )))
        })
        .child(meter(
            t!("node.memory").into(),
            format!(
                "{} / {}",
                format::bytes(n.mem_used),
                format::bytes(n.mem_limit)
            ),
            ratio(n.mem_used, n.mem_limit),
            n.mem_alarm,
            cx,
        ))
        .child(meter(
            t!("node.disk").into(),
            disk_value,
            disk_fraction,
            n.disk_free_alarm,
            cx,
        ))
        .child(meter(
            t!("node.fds").into(),
            format!(
                "{} / {}",
                format::count(n.fd_used),
                format::count(n.fd_total)
            ),
            ratio(n.fd_used, n.fd_total),
            false,
            cx,
        ))
        .when(n.sockets_total > 0, |this| {
            this.child(meter(
                t!("node.sockets").into(),
                format!(
                    "{} / {}",
                    format::count(n.sockets_used),
                    format::count(n.sockets_total)
                ),
                ratio(n.sockets_used, n.sockets_total),
                false,
                cx,
            ))
        })
        .child(meter(
            t!("node.processes").into(),
            format!(
                "{} / {}",
                format::count(n.proc_used),
                format::count(n.proc_total)
            ),
            ratio(n.proc_used, n.proc_total),
            false,
            cx,
        ))
        .child(
            h_flex()
                .gap_4()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(t!("node.uptime", value = uptime(n.uptime_ms)).to_string())
                .child(t!("node.cores", count = n.processors).to_string())
                .child(t!("node.run_queue", count = n.run_queue).to_string()),
        )
}

fn churn_card(broker: &BrokerOverview, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let c = &broker.churn;
    let rows: [(String, ChurnStat); 7] = [
        (
            t!("churn.connections_created").into(),
            c.connections_created,
        ),
        (t!("churn.connections_closed").into(), c.connections_closed),
        (t!("churn.channels_created").into(), c.channels_created),
        (t!("churn.channels_closed").into(), c.channels_closed),
        (t!("churn.queues_declared").into(), c.queues_declared),
        (t!("churn.queues_created").into(), c.queues_created),
        (t!("churn.queues_deleted").into(), c.queues_deleted),
    ];
    card(cx)
        .w(px(380.))
        .child(card_title(&t!("overview.churn"), cx))
        .child(
            h_flex()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(div().flex_1())
                .child(div().w(px(70.)).text_right().child(t!("churn.rate")))
                .child(div().w(px(80.)).text_right().child(t!("churn.total"))),
        )
        .children(rows.into_iter().map(|(label, stat)| {
            h_flex()
                .text_sm()
                .child(
                    div()
                        .flex_1()
                        .text_color(theme.muted_foreground)
                        .child(label),
                )
                .child(div().w(px(70.)).text_right().child(format::rate(stat.rate)))
                .child(
                    div()
                        .w(px(80.))
                        .text_right()
                        .child(format::count(stat.total)),
                )
        }))
}

fn ports_card(broker: &BrokerOverview, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let multi_node = broker.nodes.len() > 1;
    card(cx)
        .w(px(380.))
        .child(card_title(&t!("overview.ports"), cx))
        .children(broker.listeners.iter().map(|l| {
            h_flex()
                .gap_2()
                .text_sm()
                .child(div().w(px(120.)).child(l.protocol.clone()))
                .child(
                    div()
                        .flex_1()
                        .text_color(theme.muted_foreground)
                        .child(if multi_node {
                            format!("{}  {}", socket(&l.address, l.port), l.node)
                        } else {
                            socket(&l.address, l.port)
                        }),
                )
                .when(l.tls, |this| {
                    this.child(Tag::secondary().xsmall().child("TLS"))
                })
        }))
        .when(!broker.contexts.is_empty(), |this| {
            this.child(card_title(&t!("overview.contexts"), cx))
                .children(broker.contexts.iter().map(|c| {
                    h_flex()
                        .gap_2()
                        .text_sm()
                        .child(div().flex_1().child(c.description.clone()))
                        .child(
                            div()
                                .text_color(theme.muted_foreground)
                                .child(format!(":{}{}", c.port, c.path)),
                        )
                        .when(c.tls, |this| {
                            this.child(Tag::secondary().xsmall().child("TLS"))
                        })
                }))
        })
}
