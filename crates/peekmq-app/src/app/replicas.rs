//! The Replicas tab of a quorum queue or stream: members with their leader,
//! online state and Raft progress, and for streams the segments and the
//! offsets of stream-protocol consumers.

use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::component::{ActiveTheme as _, Sizable as _, h_flex, tag::Tag, v_flex};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{QueueReplicas, Replica, StreamInfo};
use rust_i18n::t;

use super::detail_panel::{message, rows, section_title, stat, text};
use super::overview::uptime;
use super::{DetailTab, PeekMq};
use crate::{error_text, format, runtime};

/// What the Replicas tab shows.
pub(super) enum ReplicasState {
    Idle,
    Loading,
    Ready(Box<QueueReplicas>),
    Failed(String),
}

/// Only these queue types have replicas.
pub(super) fn has_replicas(kind: &str) -> bool {
    matches!(kind, "quorum" | "stream")
}

impl PeekMq {
    /// (Re)reads the replicas of the selected queue while its tab shows.
    pub(super) fn load_replicas(&mut self, cx: &mut Context<Self>) {
        if self.detail_tab != DetailTab::Replicas {
            return;
        }
        let (Some(profile), Some(key)) = (self.profile.clone(), self.selected.clone()) else {
            return;
        };
        if matches!(self.replicas, ReplicasState::Idle) {
            self.replicas = ReplicasState::Loading;
        }
        self._replicas_load = Some(cx.spawn(async move |this, cx| {
            let request = key.clone();
            let result = runtime()
                .spawn(async move { peekmq_core::load_replicas(&profile, &request).await })
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.selected.as_ref() != Some(&key) {
                    return;
                }
                this.replicas = match result {
                    Ok(Ok(r)) => ReplicasState::Ready(Box::new(r)),
                    // Keep the last good data on a transient error.
                    Ok(Err(err)) => match this.replicas {
                        ReplicasState::Ready(_) => return,
                        _ => ReplicasState::Failed(error_text(&err)),
                    },
                    Err(join) => ReplicasState::Failed(t!("error.task", reason = join).into()),
                };
                cx.notify();
            });
        }));
    }

    pub(super) fn render_replicas_tab(&self, cx: &mut Context<Self>) -> AnyElement {
        match &self.replicas {
            ReplicasState::Idle | ReplicasState::Loading => message(&t!("detail.loading"), cx),
            ReplicasState::Failed(err) => message(&t!("detail.load_failed", reason = err), cx),
            ReplicasState::Ready(r) => replicas(r, cx),
        }
    }
}

fn replicas(r: &QueueReplicas, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let total = r.replicas.len();
    let quorum = r.has_quorum();
    v_flex()
        .gap_3()
        .child(
            h_flex()
                .gap_2()
                .flex_wrap()
                .child(stat(
                    &t!("replica.online"),
                    format!("{} / {}", r.online(), total),
                    cx,
                ))
                .when_some(r.stream.as_ref(), |this, s| {
                    this.child(stat(&t!("replica.segments"), format::count(s.segments), cx))
                }),
        )
        .when(!quorum, |this| {
            this.child(
                div()
                    .text_sm()
                    .text_color(theme.danger)
                    .child(t!("replica.no_quorum")),
            )
        })
        .when(quorum && r.online() < total, |this| {
            this.child(
                div()
                    .text_sm()
                    .text_color(theme.warning)
                    .child(t!("replica.degraded")),
            )
        })
        .child(section_title(&t!("replica.members"), cx))
        .child(
            v_flex()
                .gap_2()
                .children(r.replicas.iter().map(|m| member(m, cx))),
        )
        .when_some(r.stream.as_ref(), |this, s| this.child(stream(s, cx)))
        .into_any_element()
}

fn member(m: &Replica, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let mut details: Vec<(String, AnyElement)> = Vec::new();
    if let Some(state) = &m.raft_state {
        details.push((t!("replica.raft_state").into(), text(state.clone())));
    }
    if let Some(membership) = &m.membership {
        details.push((t!("replica.membership").into(), text(membership.clone())));
    }
    if let Some(term) = m.term {
        details.push((t!("replica.term").into(), text(term.to_string())));
    }
    if let Some(index) = m.commit_index {
        details.push((t!("replica.commit_index").into(), text(index.to_string())));
    }
    if let Some(index) = m.last_applied {
        details.push((t!("replica.last_applied").into(), text(index.to_string())));
    }
    if let Some(lag) = m.lag.filter(|_| !m.leader) {
        let behind = div()
            .when(lag > 0, |this| this.text_color(theme.warning))
            .child(format::count(lag))
            .into_any_element();
        details.push((t!("replica.lag").into(), behind));
    }
    if let Some(readers) = m.readers {
        details.push((t!("replica.readers").into(), text(format::count(readers))));
    }
    v_flex()
        .gap_2()
        .child(
            h_flex()
                .gap_2()
                .text_sm()
                .child(
                    div()
                        .min_w_0()
                        .overflow_hidden()
                        .text_ellipsis()
                        .font_weight(FontWeight::MEDIUM)
                        .child(m.node.clone()),
                )
                .when(m.leader, |this| {
                    this.child(Tag::primary().xsmall().child(t!("replica.leader")))
                })
                .child(match m.online {
                    true => Tag::success().xsmall().child(t!("replica.state_online")),
                    false => Tag::danger().xsmall().child(t!("replica.state_offline")),
                }),
        )
        .when(!details.is_empty(), |this| this.child(rows(details, cx)))
}

fn stream(s: &StreamInfo, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let oldest = s.first_timestamp.map(|first| {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis() as u64);
        uptime(now.saturating_sub(first))
    });
    let consumers: AnyElement = match &s.consumers {
        None => message(&t!("replica.no_stream_plugin"), cx),
        Some(list) if list.is_empty() => message(&t!("replica.no_stream_consumers"), cx),
        Some(list) => v_flex()
            .gap_2()
            .children(list.iter().map(|c| {
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .gap_2()
                            .text_sm()
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(format!("{} #{}", c.connection, c.subscription_id)),
                            )
                            .when(!c.active, |this| {
                                this.child(Tag::secondary().xsmall().child(t!("consumer.waiting")))
                            }),
                    )
                    .child(rows(
                        vec![
                            (t!("replica.offset").into(), text(format::count(c.offset))),
                            (
                                t!("replica.offset_lag").into(),
                                div()
                                    .when(c.offset_lag > 0, |this| this.text_color(theme.warning))
                                    .child(format::count(c.offset_lag))
                                    .into_any_element(),
                            ),
                            (t!("replica.credits").into(), text(format::count(c.credits))),
                            (
                                t!("replica.consumed").into(),
                                text(format::count(c.consumed)),
                            ),
                        ],
                        cx,
                    ))
            }))
            .into_any_element(),
    };
    let publishers = s.publishers.as_ref().filter(|p| !p.is_empty()).map(|list| {
        v_flex().gap_2().children(list.iter().map(|p| {
            let label = match p.reference.is_empty() {
                true => format!("{} #{}", p.connection, p.publisher_id),
                false => format!("{} #{} ({})", p.connection, p.publisher_id, p.reference),
            };
            v_flex()
                .gap_1()
                .child(div().text_sm().child(label))
                .child(rows(
                    vec![
                        (
                            t!("replica.published").into(),
                            text(format::count(p.published)),
                        ),
                        (
                            t!("replica.confirmed").into(),
                            text(format::count(p.confirmed)),
                        ),
                        (t!("replica.errored").into(), text(format::count(p.errored))),
                    ],
                    cx,
                ))
        }))
    });
    v_flex()
        .gap_3()
        .child(section_title(&t!("replica.stream"), cx))
        .child(rows(
            vec![(
                t!("replica.oldest").into(),
                text(oldest.unwrap_or_else(|| t!("replica.empty").into())),
            )],
            cx,
        ))
        .child(section_title(&t!("replica.stream_consumers"), cx))
        .child(consumers)
        .when_some(publishers, |this, p| {
            this.child(section_title(&t!("replica.stream_publishers"), cx))
                .child(p)
        })
}
