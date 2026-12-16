//! The Connections and Channels pages: lists, the panel for the selected
//! connection or channel, and closing a connection.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    table::{DataTable, TableState},
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{
    ChannelDetail, ChannelSummary, ConnectionDetail, ConnectionSummary, CoreError, QueueKey,
};
use rust_i18n::t;

use super::close_connection::CloseConnectionForm;
use super::detail_panel::{PANEL_WIDTH, message, rows, section_title, stat, text};
use super::{Page, PeekMq};
use crate::client_tables::{ListTable, channel_modes, connection_label};
use crate::{error_text, format, runtime};

pub(super) type ConnectionTable = TableState<ListTable<ConnectionSummary>>;
pub(super) type ChannelTable = TableState<ListTable<ChannelSummary>>;

/// What a panel shows for the selected connection or channel.
pub(super) enum Loaded<T> {
    Loading,
    Ready(Box<T>),
    Failed(String),
    /// It went away while selected (closed by the client or the broker).
    Missing,
}

/// Which of the two pages a call is about.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum ClientKind {
    Connection,
    Channel,
}

impl PeekMq {
    pub(super) fn select_connection(&mut self, name: String, cx: &mut Context<Self>) {
        if self.selected_connection.as_ref() == Some(&name) {
            return;
        }
        self.selected_connection = Some(name);
        self.connection_detail = Loaded::Loading;
        self.load_client_detail(ClientKind::Connection, cx);
        cx.notify();
    }

    pub(super) fn select_channel(&mut self, name: String, cx: &mut Context<Self>) {
        if self.selected_channel.as_ref() == Some(&name) {
            return;
        }
        self.selected_channel = Some(name);
        self.channel_detail = Loaded::Loading;
        self.load_client_detail(ClientKind::Channel, cx);
        cx.notify();
    }

    pub(super) fn close_client_detail(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        match kind {
            ClientKind::Connection => {
                self.selected_connection = None;
                self._connection_load = None;
                self.connection_table
                    .update(cx, |table, cx| table.clear_selection(cx));
            }
            ClientKind::Channel => {
                self.selected_channel = None;
                self._channel_load = None;
                self.channel_table
                    .update(cx, |table, cx| table.clear_selection(cx));
            }
        }
        cx.notify();
    }

    /// (Re)reads the selected connection or channel.
    fn load_client_detail(&mut self, kind: ClientKind, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let selected = match kind {
            ClientKind::Connection => self.selected_connection.clone(),
            ClientKind::Channel => self.selected_channel.clone(),
        };
        let Some(name) = selected else {
            return;
        };
        let task = cx.spawn(async move |this, cx| {
            let request = name.clone();
            match kind {
                ClientKind::Connection => {
                    let result = runtime()
                        .spawn(async move {
                            peekmq_core::load_connection_detail(&profile, &request).await
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.selected_connection.as_ref() == Some(&name) {
                            update(&mut this.connection_detail, result);
                            cx.notify();
                        }
                    });
                }
                ClientKind::Channel => {
                    let result =
                        runtime()
                            .spawn(async move {
                                peekmq_core::load_channel_detail(&profile, &request).await
                            })
                            .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.selected_channel.as_ref() == Some(&name) {
                            update(&mut this.channel_detail, result);
                            cx.notify();
                        }
                    });
                }
            }
        });
        match kind {
            ClientKind::Connection => self._connection_load = Some(task),
            ClientKind::Channel => self._channel_load = Some(task),
        }
    }

    /// Takes fresh lists from a poll; either is `None` when not read.
    pub(super) fn apply_clients(
        &mut self,
        connections: Option<Vec<ConnectionSummary>>,
        channels: Option<Vec<ChannelSummary>>,
        cx: &mut Context<Self>,
    ) {
        if let Some(connections) = connections {
            let selected = self.selected_connection.clone();
            let listed = refresh(&self.connection_table, connections, selected.as_deref(), cx);
            if selected.is_some() {
                if listed {
                    self.load_client_detail(ClientKind::Connection, cx);
                } else {
                    self.connection_detail = Loaded::Missing;
                }
            }
        }
        if let Some(channels) = channels {
            let selected = self.selected_channel.clone();
            let listed = refresh(&self.channel_table, channels, selected.as_deref(), cx);
            if selected.is_some() {
                if listed {
                    self.load_client_detail(ClientKind::Channel, cx);
                } else {
                    self.channel_detail = Loaded::Missing;
                }
            }
        }
    }

    fn go_to_connection(&mut self, name: String, cx: &mut Context<Self>) {
        self.page = Page::Connections;
        self.select_connection(name, cx);
        // The list is only read while its page shows.
        self.start_polling(cx);
    }

    fn go_to_channel(&mut self, name: String, cx: &mut Context<Self>) {
        self.page = Page::Channels;
        self.select_channel(name, cx);
        self.start_polling(cx);
    }

    fn go_to_queue(&mut self, key: QueueKey, cx: &mut Context<Self>) {
        self.page = Page::Queues;
        self.select_queue(key, cx);
        cx.notify();
    }

    fn open_close_connection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(profile), Loaded::Ready(detail)) =
            (self.profile.clone(), &self.connection_detail)
        else {
            return;
        };
        let s = &detail.summary;
        let label = connection_label(s);
        let title = t!("close.title", name = label).to_string();
        let (name, channels) = (s.name.clone(), s.channels);
        let form =
            cx.new(|cx| CloseConnectionForm::new(profile, name, label, channels, window, cx));
        self.open_form(title, 520., form, window, cx);
    }

    // ------------------------------------------------------------ rendering

    pub(super) fn render_client_page(
        &self,
        kind: ClientKind,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        if self.snapshot.is_none() {
            return self.render_connect_form(cx).into_any_element();
        }
        let (table, panel) = match kind {
            ClientKind::Connection => (
                DataTable::new(&self.connection_table)
                    .stripe(false)
                    .into_any_element(),
                self.render_connection_panel(cx),
            ),
            ClientKind::Channel => (
                DataTable::new(&self.channel_table)
                    .stripe(false)
                    .into_any_element(),
                self.render_channel_panel(cx),
            ),
        };
        h_flex()
            .size_full()
            .gap_3()
            .child(div().flex_1().min_w_0().h_full().child(table))
            .children(panel)
            .into_any_element()
    }

    fn panel(
        &self,
        title: String,
        subtitle: String,
        actions: Option<AnyElement>,
        kind: ClientKind,
        body: AnyElement,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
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
                            .child(title),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.muted_foreground)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(subtitle),
                    ),
            )
            .child(
                h_flex().flex_none().gap_1().children(actions).child(
                    Button::new("close-client-detail")
                        .ghost()
                        .xsmall()
                        .label("✕")
                        .tooltip(t!("detail.close"))
                        .on_click(
                            cx.listener(move |this, _, _, cx| this.close_client_detail(kind, cx)),
                        ),
                ),
            );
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
            .child(
                div()
                    .id("client-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .child(body),
            )
            .into_any_element()
    }

    fn render_connection_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = self.selected_connection.clone()?;
        let (title, body, actions) =
            match &self.connection_detail {
                Loaded::Ready(d) => (
                    connection_label(&d.summary),
                    self.connection_body(d, cx),
                    Some(
                        Button::new("close-connection")
                            .danger()
                            .xsmall()
                            .label(t!("close.open"))
                            .tooltip(t!("close.tooltip"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_close_connection(window, cx)
                            }))
                            .into_any_element(),
                    ),
                ),
                state => (
                    name.clone(),
                    state_message(state, ClientKind::Connection, cx),
                    None,
                ),
            };
        Some(self.panel(title, name, actions, ClientKind::Connection, body, cx))
    }

    fn render_channel_panel(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let name = self.selected_channel.clone()?;
        let body = match &self.channel_detail {
            Loaded::Ready(d) => self.channel_body(d, cx),
            state => state_message(state, ClientKind::Channel, cx),
        };
        let subtitle = match &self.channel_detail {
            Loaded::Ready(d) => t!("channel.number", number = d.summary.number).into(),
            _ => String::new(),
        };
        Some(self.panel(name, subtitle, None, ClientKind::Channel, body, cx))
    }

    fn connection_body(&self, d: &ConnectionDetail, cx: &mut Context<Self>) -> AnyElement {
        let s = &d.summary;
        let optional = |value: Option<String>| text(value.unwrap_or_else(|| "–".into()));
        let mut details: Vec<(String, AnyElement)> = vec![
            (t!("column.state").into(), text(s.state.clone())),
            (t!("column.user").into(), text(s.user.clone())),
            (t!("column.vhost").into(), text(s.vhost.clone())),
            (t!("connection.peer").into(), text(s.peer.clone())),
            (t!("detail.node").into(), text(s.node.clone())),
            (t!("column.protocol").into(), text(s.protocol.clone())),
            (t!("column.client").into(), optional(s.client.clone())),
            (
                t!("connection.auth").into(),
                optional(d.auth_mechanism.clone()),
            ),
            (
                t!("connection.heartbeat").into(),
                text(match d.heartbeat {
                    Some(0) => t!("connection.heartbeat_off").to_string(),
                    Some(seconds) => t!("connection.seconds", value = seconds).to_string(),
                    None => "–".into(),
                }),
            ),
        ];
        if let Some(max) = d.frame_max {
            details.push((t!("connection.frame_max").into(), text(format::bytes(max))));
        }
        if let Some(max) = d.channel_max {
            details.push((
                t!("connection.channel_max").into(),
                text(format::count(max)),
            ));
        }
        let tls: Vec<(String, AnyElement)> = match &d.tls {
            None => vec![(t!("connection.tls").into(), text(t!("common.no")))],
            Some(tls) => [
                (t!("connection.tls_protocol"), tls.protocol.clone()),
                (t!("connection.tls_cipher"), tls.cipher.clone()),
                (t!("connection.tls_key_exchange"), tls.key_exchange.clone()),
                (t!("connection.tls_hash"), tls.hash.clone()),
                (t!("connection.cert_subject"), tls.peer_cert_subject.clone()),
                (t!("connection.cert_issuer"), tls.peer_cert_issuer.clone()),
                (
                    t!("connection.cert_validity"),
                    tls.peer_cert_validity.clone(),
                ),
            ]
            .into_iter()
            .filter_map(|(label, value)| value.map(|v| (label.to_string(), text(v))))
            .collect(),
        };
        let properties: Vec<(String, AnyElement)> = d
            .client_properties
            .iter()
            .map(|(k, v)| (k.clone(), text(v.clone())))
            .collect();
        let theme = cx.theme().clone();

        v_flex()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(stat(
                        &t!("column.from_client"),
                        format::byte_rate(s.recv_rate),
                        cx,
                    ))
                    .child(stat(
                        &t!("column.to_client"),
                        format::byte_rate(s.send_rate),
                        cx,
                    )),
            )
            .child(section_title(&t!("detail.section.details"), cx))
            .child(rows(details, cx))
            .child(section_title("TLS", cx))
            .child(rows(tls, cx))
            .child(section_title(
                &t!("connection.channels", count = d.channels.len()),
                cx,
            ))
            .child(if d.channels.is_empty() {
                message(&t!("channel.none"), cx)
            } else {
                v_flex()
                    .gap_1()
                    .children(d.channels.iter().enumerate().map(|(ix, c)| {
                        let name = c.name.clone();
                        h_flex()
                            .px_3()
                            .py_1p5()
                            .gap_2()
                            .justify_between()
                            .rounded_md()
                            .border_1()
                            .border_color(theme.border)
                            .text_sm()
                            .child(
                                Button::new(("channel-link", ix))
                                    .link()
                                    .xsmall()
                                    .label(t!("channel.number", number = c.number).to_string())
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.go_to_channel(name.clone(), cx)
                                    })),
                            )
                            .child(
                                div().text_xs().text_color(theme.muted_foreground).child(
                                    t!(
                                        "channel.summary",
                                        consumers = c.consumers,
                                        prefetch = c.prefetch,
                                        unacked = c.unacked
                                    )
                                    .to_string(),
                                ),
                            )
                    }))
                    .into_any_element()
            })
            .when(!d.capabilities.is_empty(), |this| {
                this.child(section_title(&t!("connection.capabilities"), cx))
                    .child(
                        h_flex().gap_1().flex_wrap().children(
                            d.capabilities
                                .iter()
                                .map(|c| Tag::secondary().xsmall().child(c.clone())),
                        ),
                    )
            })
            .when(!properties.is_empty(), |this| {
                this.child(section_title(&t!("connection.client_properties"), cx))
                    .child(rows(properties, cx))
            })
            .into_any_element()
    }

    fn channel_body(&self, d: &ChannelDetail, cx: &mut Context<Self>) -> AnyElement {
        let s = &d.summary;
        let yes_no = |value: bool| {
            text(if value {
                t!("common.yes")
            } else {
                t!("common.no")
            })
        };
        let connection = s.connection.clone();
        let details: Vec<(String, AnyElement)> = vec![
            (
                t!("column.connection").into(),
                Button::new("connection-link")
                    .link()
                    .xsmall()
                    .label(connection.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.go_to_connection(connection.clone(), cx)
                    }))
                    .into_any_element(),
            ),
            (t!("column.state").into(), text(s.state.clone())),
            (t!("column.user").into(), text(s.user.clone())),
            (t!("column.vhost").into(), text(s.vhost.clone())),
            (t!("detail.node").into(), text(s.node.clone())),
            (
                t!("column.prefetch").into(),
                text(if s.prefetch == 0 {
                    t!("channel.unlimited").to_string()
                } else {
                    format::count(s.prefetch)
                }),
            ),
            (t!("channel.confirm").into(), yes_no(s.confirm)),
            (t!("channel.transactional").into(), yes_no(s.transactional)),
        ];
        let theme = cx.theme().clone();
        let modes = channel_modes(s);

        v_flex()
            .p_4()
            .gap_3()
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(stat(&t!("detail.unacked"), format::count(s.unacked), cx))
                    .child(stat(
                        &t!("channel.unconfirmed"),
                        format::count(s.unconfirmed),
                        cx,
                    )),
            )
            .child(
                h_flex()
                    .gap_2()
                    .flex_wrap()
                    .child(stat(
                        &t!("detail.publish_rate"),
                        format::rate(s.publish_rate),
                        cx,
                    ))
                    .child(stat(
                        &t!("detail.deliver_rate"),
                        format::rate(s.deliver_rate),
                        cx,
                    ))
                    .child(stat(&t!("detail.ack_rate"), format::rate(s.ack_rate), cx)),
            )
            .when(!modes.is_empty(), |this| {
                this.child(
                    h_flex().gap_1().children(
                        modes
                            .into_iter()
                            .map(|m| Tag::secondary().xsmall().child(m)),
                    ),
                )
            })
            .child(section_title(&t!("detail.section.details"), cx))
            .child(rows(details, cx))
            .child(section_title(
                &t!("detail.tab.consumers", count = d.consumers.len()),
                cx,
            ))
            .child(if d.consumers.is_empty() {
                message(&t!("detail.no_consumers"), cx)
            } else {
                v_flex()
                    .gap_2()
                    .children(d.consumers.iter().enumerate().map(|(ix, c)| {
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
                        let queue = c.queue.clone();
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
                                h_flex()
                                    .gap_2()
                                    .text_sm()
                                    .child(
                                        div()
                                            .text_color(theme.muted_foreground)
                                            .child(t!("channel.queue")),
                                    )
                                    .child(
                                        Button::new(("queue-link", ix))
                                            .link()
                                            .xsmall()
                                            .label(c.queue.name.clone())
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.go_to_queue(queue.clone(), cx)
                                            })),
                                    ),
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
            })
            .into_any_element()
    }
}

fn update<T>(slot: &mut Loaded<T>, result: Result<Result<T, CoreError>, tokio::task::JoinError>) {
    *slot = match result {
        Ok(Ok(detail)) => Loaded::Ready(Box::new(detail)),
        Ok(Err(CoreError::ConnectionMissing(_) | CoreError::ChannelMissing(_))) => Loaded::Missing,
        // Keep showing the last good data on a transient error.
        Ok(Err(err)) => match slot {
            Loaded::Ready(_) => return,
            _ => Loaded::Failed(error_text(&err)),
        },
        Err(join) => Loaded::Failed(t!("error.task", reason = join).into()),
    };
}

/// Puts a fresh list into a table, keeps the highlight on the selected row
/// and says whether the selection is still listed.
fn refresh<R: crate::client_tables::ListRow>(
    table: &Entity<TableState<ListTable<R>>>,
    items: Vec<R>,
    selected: Option<&str>,
    cx: &mut Context<PeekMq>,
) -> bool {
    table.update(cx, |table, cx| {
        table.delegate_mut().set_items(items);
        table.refresh(cx);
        let row = selected.and_then(|k| table.delegate().row_of(k));
        if let Some(row) = row {
            table.set_selected_row(row, cx);
        }
        cx.notify();
        selected.is_some_and(|k| table.delegate().contains(k))
    })
}

fn state_message<T>(state: &Loaded<T>, kind: ClientKind, cx: &App) -> AnyElement {
    match state {
        Loaded::Loading | Loaded::Ready(_) => message(&t!("detail.loading"), cx),
        Loaded::Failed(err) => message(&t!("detail.load_failed", reason = err), cx),
        Loaded::Missing => match kind {
            ClientKind::Connection => message(&t!("connection.missing"), cx),
            ClientKind::Channel => message(&t!("channel.missing"), cx),
        },
    }
}
