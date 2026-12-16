//! The connection and channel lists. Both are flat, searchable and sortable,
//! so one table type serves both through [`ListRow`].

use std::cmp::Ordering;

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, h_flex,
    table::{Column, ColumnSort, TableDelegate, TableState},
    tag::Tag,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{ChannelSummary, ConnectionSummary, QueueHealth};
use rust_i18n::t;

use crate::format;

/// How a cell is drawn.
pub enum Cell {
    Text(String),
    /// Secondary text, e.g. a vhost or a protocol.
    Muted(String),
    /// Right-aligned; muted when zero.
    Number {
        text: String,
        zero: bool,
    },
    /// A status dot and the state.
    State(String),
    /// Short badges such as `TLS` or `C`.
    Tags(Vec<&'static str>),
}

/// One column: its key, title, width and whether it is numeric.
pub struct ColumnSpec {
    pub key: &'static str,
    pub title: String,
    pub width: f32,
    pub numeric: bool,
    pub sortable: bool,
}

/// A row type the list table can show.
pub trait ListRow: Clone + 'static {
    fn columns() -> Vec<ColumnSpec>;
    fn cell(&self, col: usize) -> Cell;
    fn compare(&self, other: &Self, col: usize) -> Ordering;
    fn matches(&self, query: &str) -> bool;
    /// What identifies the row across polls.
    fn key(&self) -> String;
    fn empty_text() -> String;
}

pub struct ListTable<R: ListRow> {
    items: Vec<R>,
    query: String,
    sort: Option<(usize, ColumnSort)>,
    rows: Vec<R>,
}

impl<R: ListRow> Default for ListTable<R> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            query: String::new(),
            sort: None,
            rows: Vec::new(),
        }
    }
}

impl<R: ListRow> ListTable<R> {
    pub fn set_items(&mut self, items: Vec<R>) {
        self.items = items;
        self.rebuild();
    }

    pub fn clear(&mut self) {
        self.set_items(Vec::new());
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.rebuild();
    }

    pub fn key_at(&self, row: usize) -> Option<String> {
        self.rows.get(row).map(R::key)
    }

    pub fn row_of(&self, key: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.key() == key)
    }

    pub fn contains(&self, key: &str) -> bool {
        self.items.iter().any(|r| r.key() == key)
    }

    fn rebuild(&mut self) {
        let mut rows: Vec<R> = self
            .items
            .iter()
            .filter(|r| r.matches(&self.query))
            .cloned()
            .collect();
        if let Some((col, sort)) = self.sort {
            match sort {
                ColumnSort::Ascending => rows.sort_by(|a, b| a.compare(b, col)),
                ColumnSort::Descending => rows.sort_by(|a, b| b.compare(a, col)),
                ColumnSort::Default => {}
            }
        }
        self.rows = rows;
    }
}

impl<R: ListRow> TableDelegate for ListTable<R> {
    fn columns_count(&self, _: &App) -> usize {
        R::columns().len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let spec = R::columns().swap_remove(col);
        let column = Column::new(spec.key, spec.title).width(px(spec.width));
        let column = if spec.sortable {
            column.sortable()
        } else {
            column
        };
        if spec.numeric {
            column.text_right()
        } else {
            column
        }
    }

    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort = Some((col, sort));
        self.rebuild();
        cx.notify();
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        Some(match self.rows.get(row)?.cell(col) {
            Cell::Text(s) | Cell::Muted(s) | Cell::State(s) => s.into(),
            Cell::Number { text, .. } => text.into(),
            Cell::Tags(tags) => tags.join(" ").into(),
        })
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let theme = cx.theme();
        let Some(item) = self.rows.get(row) else {
            return div().into_any_element();
        };
        match item.cell(col) {
            Cell::Text(s) => div().overflow_hidden().child(s).into_any_element(),
            Cell::Muted(s) => div()
                .overflow_hidden()
                .text_color(theme.muted_foreground)
                .child(s)
                .into_any_element(),
            Cell::Number { text, zero } => div()
                .w_full()
                .px_1()
                .when(zero, |this| this.text_color(theme.muted_foreground))
                .child(text)
                .into_any_element(),
            Cell::State(state) => {
                let dot = match QueueHealth::from_state(&state) {
                    QueueHealth::Ok => theme.success,
                    QueueHealth::Idle => theme.muted_foreground,
                    QueueHealth::Degraded => theme.warning,
                    QueueHealth::Down => theme.danger,
                };
                h_flex()
                    .gap_2()
                    .items_center()
                    .child(div().size(px(8.)).rounded_full().bg(dot))
                    .child(state)
                    .into_any_element()
            }
            Cell::Tags(tags) => h_flex()
                .gap_1()
                .children(
                    tags.into_iter()
                        .map(|tag| Tag::secondary().xsmall().child(tag)),
                )
                .into_any_element(),
        }
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let message = if self.items.is_empty() {
            R::empty_text()
        } else {
            t!("table.no_match").to_string()
        };
        h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child(message)
    }
}

fn spec(key: &'static str, title: impl Into<String>, width: f32, numeric: bool) -> ColumnSpec {
    ColumnSpec {
        key,
        title: title.into(),
        width,
        numeric,
        sortable: true,
    }
}

fn number(value: u64) -> Cell {
    Cell::Number {
        text: format::count(value),
        zero: value == 0,
    }
}

fn rate(value: f64) -> Cell {
    Cell::Number {
        text: format::rate(value),
        zero: value <= 0.0,
    }
}

fn byte_rate(value: f64) -> Cell {
    Cell::Number {
        text: format::byte_rate(value),
        zero: value < 1.0,
    }
}

/// What a connection is called in lists: the name the client gave it, else
/// the broker's name.
pub fn connection_label(c: &ConnectionSummary) -> String {
    c.client_name.clone().unwrap_or_else(|| c.name.clone())
}

impl ListRow for ConnectionSummary {
    fn columns() -> Vec<ColumnSpec> {
        vec![
            spec("name", t!("column.connection"), 300., false),
            spec("user", t!("column.user"), 130., false),
            spec("vhost", t!("column.vhost"), 130., false),
            spec("client", t!("column.client"), 150., false),
            spec("protocol", t!("column.protocol"), 110., false),
            ColumnSpec {
                sortable: false,
                ..spec("tls", "TLS", 50., false)
            },
            spec("channels", t!("column.channels"), 100., true),
            spec("state", t!("column.state"), 100., false),
            spec("recv", t!("column.from_client"), 110., true),
            spec("send", t!("column.to_client"), 110., true),
        ]
    }

    fn cell(&self, col: usize) -> Cell {
        match col {
            0 => Cell::Text(connection_label(self)),
            1 => Cell::Text(self.user.clone()),
            2 => Cell::Muted(self.vhost.clone()),
            3 => Cell::Muted(self.client.clone().unwrap_or_default()),
            4 => Cell::Muted(self.protocol.clone()),
            5 => Cell::Tags(if self.tls { vec!["TLS"] } else { Vec::new() }),
            6 => number(self.channels),
            7 => Cell::State(self.state.clone()),
            8 => byte_rate(self.recv_rate),
            _ => byte_rate(self.send_rate),
        }
    }

    fn compare(&self, other: &Self, col: usize) -> Ordering {
        match col {
            0 => connection_label(self).cmp(&connection_label(other)),
            1 => self.user.cmp(&other.user),
            2 => self.vhost.cmp(&other.vhost),
            3 => self.client.cmp(&other.client),
            4 => self.protocol.cmp(&other.protocol),
            5 => self.tls.cmp(&other.tls),
            6 => self.channels.cmp(&other.channels),
            7 => self.state.cmp(&other.state),
            8 => self.recv_rate.total_cmp(&other.recv_rate),
            _ => self.send_rate.total_cmp(&other.send_rate),
        }
    }

    fn matches(&self, query: &str) -> bool {
        ConnectionSummary::matches(self, query)
    }

    fn key(&self) -> String {
        self.name.clone()
    }

    fn empty_text() -> String {
        t!("connection.none").into()
    }
}

/// `C` for publisher confirms and `T` for transactions, as in the Management UI.
pub fn channel_modes(c: &ChannelSummary) -> Vec<&'static str> {
    let mut modes = Vec::new();
    if c.confirm {
        modes.push("C");
    }
    if c.transactional {
        modes.push("T");
    }
    modes
}

impl ListRow for ChannelSummary {
    fn columns() -> Vec<ColumnSpec> {
        vec![
            spec("name", t!("column.channel"), 320., false),
            spec("user", t!("column.user"), 130., false),
            spec("vhost", t!("column.vhost"), 130., false),
            ColumnSpec {
                sortable: false,
                ..spec("mode", t!("column.mode"), 70., false)
            },
            spec("state", t!("column.state"), 100., false),
            spec("prefetch", t!("column.prefetch"), 90., true),
            spec("consumers", t!("column.consumers"), 110., true),
            spec("unacked", t!("column.unacked"), 105., true),
            spec("publish", t!("column.in_rate"), 80., true),
            spec("deliver", t!("column.out_rate"), 80., true),
            spec("ack", t!("column.ack_rate"), 80., true),
        ]
    }

    fn cell(&self, col: usize) -> Cell {
        match col {
            0 => Cell::Text(self.name.clone()),
            1 => Cell::Text(self.user.clone()),
            2 => Cell::Muted(self.vhost.clone()),
            3 => Cell::Tags(channel_modes(self)),
            4 => Cell::State(self.state.clone()),
            5 => number(self.prefetch),
            6 => number(self.consumers),
            7 => number(self.unacked),
            8 => rate(self.publish_rate),
            9 => rate(self.deliver_rate),
            _ => rate(self.ack_rate),
        }
    }

    fn compare(&self, other: &Self, col: usize) -> Ordering {
        match col {
            0 => self
                .connection
                .cmp(&other.connection)
                .then(self.number.cmp(&other.number)),
            1 => self.user.cmp(&other.user),
            2 => self.vhost.cmp(&other.vhost),
            3 => (self.confirm, self.transactional).cmp(&(other.confirm, other.transactional)),
            4 => self.state.cmp(&other.state),
            5 => self.prefetch.cmp(&other.prefetch),
            6 => self.consumers.cmp(&other.consumers),
            7 => self.unacked.cmp(&other.unacked),
            8 => self.publish_rate.total_cmp(&other.publish_rate),
            9 => self.deliver_rate.total_cmp(&other.deliver_rate),
            _ => self.ack_rate.total_cmp(&other.ack_rate),
        }
    }

    fn matches(&self, query: &str) -> bool {
        ChannelSummary::matches(self, query)
    }

    fn key(&self) -> String {
        self.name.clone()
    }

    fn empty_text() -> String {
        t!("channel.none").into()
    }
}
