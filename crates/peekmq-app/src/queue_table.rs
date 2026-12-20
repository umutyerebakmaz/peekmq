//! The queue list: grouped by vhost, searchable, sortable, with heat-tinted counts.

use std::collections::HashSet;

use crate::i18n::feature_text;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    table::{Column, ColumnSort, TableDelegate, TableState},
    tag::Tag,
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{QueueHealth, QueueKey, QueueSummary, Totals, VhostGroup, group_by_vhost, heat};
use rust_i18n::t;

use crate::format;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Name,
    Kind,
    Features,
    State,
    Messages,
    Ready,
    Unacked,
    InRate,
    OutRate,
    Consumers,
}

const COLUMNS: [Col; 10] = [
    Col::Name,
    Col::Kind,
    Col::Features,
    Col::State,
    Col::Messages,
    Col::Ready,
    Col::Unacked,
    Col::InRate,
    Col::OutRate,
    Col::Consumers,
];

/// Which kind of tint a numeric column gets when its value is high.
enum Tint {
    /// Messages waiting: green, so a full queue reads as content, not alarm.
    Backlog,
    /// Throughput: cool.
    Flow,
}

impl Col {
    fn column(self) -> Column {
        let (key, title, width) = match self {
            Col::Name => ("name", t!("column.queue"), 300.),
            Col::Kind => ("type", t!("column.type"), 80.),
            Col::Features => ("features", t!("column.features"), 170.),
            Col::State => ("state", t!("column.state"), 100.),
            Col::Messages => ("messages", t!("column.messages"), 110.),
            Col::Ready => ("ready", t!("column.ready"), 90.),
            Col::Unacked => ("unacked", t!("column.unacked"), 105.),
            Col::InRate => ("in", t!("column.in_rate"), 80.),
            Col::OutRate => ("out", t!("column.out_rate"), 80.),
            Col::Consumers => ("consumers", t!("column.consumers"), 120.),
        };
        let column = Column::new(key, title.to_string()).width(px(width));
        let column = if self == Col::Features {
            column
        } else {
            column.sortable()
        };
        if self.is_numeric() {
            column.text_right()
        } else {
            column
        }
    }

    fn is_numeric(self) -> bool {
        !matches!(self, Col::Name | Col::Kind | Col::Features | Col::State)
    }

    fn tint(self) -> Option<Tint> {
        match self {
            Col::Messages | Col::Ready | Col::Unacked => Some(Tint::Backlog),
            Col::InRate | Col::OutRate => Some(Tint::Flow),
            _ => None,
        }
    }

    fn value(self, q: &QueueSummary) -> f64 {
        match self {
            Col::Messages => q.messages as f64,
            Col::Ready => q.ready as f64,
            Col::Unacked => q.unacked as f64,
            Col::InRate => q.publish_rate,
            Col::OutRate => q.deliver_rate,
            Col::Consumers => q.consumers as f64,
            Col::Name | Col::Kind | Col::Features | Col::State => 0.0,
        }
    }

    fn total(self, t: &Totals) -> Option<String> {
        Some(match self {
            Col::Messages => format::count(t.messages),
            Col::Ready => format::count(t.ready),
            Col::Unacked => format::count(t.unacked),
            Col::InRate => format::rate(t.publish_rate),
            Col::OutRate => format::rate(t.deliver_rate),
            Col::Consumers => format::count(t.consumers),
            Col::Name | Col::Kind | Col::Features | Col::State => return None,
        })
    }

    fn text(self, q: &QueueSummary) -> SharedString {
        match self {
            Col::Name => q.name.clone().into(),
            Col::Kind => q.kind.clone().into(),
            Col::Features => q
                .features
                .iter()
                .map(|f| f.label.as_str())
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
            Col::State => q.state.clone().into(),
            Col::Messages => format::count(q.messages).into(),
            Col::Ready => format::count(q.ready).into(),
            Col::Unacked => format::count(q.unacked).into(),
            Col::InRate => format::rate(q.publish_rate).into(),
            Col::OutRate => format::rate(q.deliver_rate).into(),
            Col::Consumers => format::count(q.consumers).into(),
        }
    }

    fn compare(self, a: &QueueSummary, b: &QueueSummary) -> std::cmp::Ordering {
        match self {
            Col::Name => a.name.cmp(&b.name),
            Col::Kind => a.kind.cmp(&b.kind),
            Col::Features => std::cmp::Ordering::Equal,
            Col::State => a.state.cmp(&b.state),
            _ => self.value(a).total_cmp(&self.value(b)),
        }
    }
}

#[derive(Clone)]
enum Row {
    Group { vhost: String, totals: Totals },
    Queue(QueueSummary),
}

#[derive(Default)]
pub struct QueueTable {
    queues: Vec<QueueSummary>,
    query: String,
    sort: Option<(Col, ColumnSort)>,
    collapsed: HashSet<String>,
    rows: Vec<Row>,
    /// Totals over every queue that matches the search, for the header.
    totals: Totals,
    /// Largest value per column among matching queues, for the heat tint.
    max: [f64; COLUMNS.len()],
}

impl QueueTable {
    pub fn set_queues(&mut self, queues: Vec<QueueSummary>) {
        self.queues = queues;
        self.rebuild();
    }

    pub fn clear(&mut self) {
        self.queues.clear();
        self.rebuild();
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.rebuild();
    }

    pub fn visible_queue_count(&self) -> usize {
        self.totals.queues
    }

    /// The queue shown at `row`, or `None` for a vhost group row.
    pub fn queue_key_at(&self, row: usize) -> Option<QueueKey> {
        match self.rows.get(row)? {
            Row::Queue(q) => Some(QueueKey {
                vhost: q.vhost.clone(),
                name: q.name.clone(),
            }),
            Row::Group { .. } => None,
        }
    }

    /// Where `key` is shown now; rows move when data, search or sort change.
    pub fn row_of(&self, key: &QueueKey) -> Option<usize> {
        self.rows.iter().position(|row| match row {
            Row::Queue(q) => q.vhost == key.vhost && q.name == key.name,
            Row::Group { .. } => false,
        })
    }

    fn toggle(&mut self, vhost: &str) {
        if !self.collapsed.remove(vhost) {
            self.collapsed.insert(vhost.to_string());
        }
        self.rebuild();
    }

    fn rebuild(&mut self) {
        let matching: Vec<QueueSummary> = self
            .queues
            .iter()
            .filter(|q| q.matches(&self.query))
            .cloned()
            .collect();

        self.totals = matching.iter().collect();
        for (i, col) in COLUMNS.iter().enumerate() {
            self.max[i] = matching.iter().map(|q| col.value(q)).fold(0.0, f64::max);
        }

        self.rows.clear();
        for VhostGroup { vhost, mut queues } in group_by_vhost(&matching) {
            if let Some((col, sort)) = self.sort {
                match sort {
                    ColumnSort::Ascending => queues.sort_by(|a, b| col.compare(a, b)),
                    ColumnSort::Descending => queues.sort_by(|a, b| col.compare(b, a)),
                    ColumnSort::Default => {}
                }
            }
            let totals: Totals = queues.iter().collect();
            let collapsed = self.collapsed.contains(&vhost);
            self.rows.push(Row::Group { vhost, totals });
            if !collapsed {
                self.rows.extend(queues.into_iter().map(Row::Queue));
            }
        }
    }

    fn heat_bg(&self, col_ix: usize, q: &QueueSummary, cx: &App) -> Option<Hsla> {
        let col = COLUMNS[col_ix];
        let level = heat(col.value(q), self.max[col_ix]);
        if level == 0.0 {
            return None;
        }
        let base = match col.tint()? {
            Tint::Backlog => cx.theme().success,
            Tint::Flow => cx.theme().info,
        };
        Some(base.opacity(0.08 + 0.42 * level))
    }
}

impl TableDelegate for QueueTable {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        COLUMNS[col].column()
    }

    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort = Some((COLUMNS[col], sort));
        self.rebuild();
        cx.notify();
    }

    fn render_tr(
        &mut self,
        row: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> Stateful<Div> {
        match self.rows.get(row) {
            Some(Row::Group { .. }) => div().id(("group", row)).bg(cx.theme().secondary),
            _ => div().id(("queue", row)),
        }
    }

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        match self.rows.get(row)? {
            Row::Group { vhost, totals } => match COLUMNS[col] {
                Col::Name => {
                    Some(t!("table.group_label", vhost = vhost, count = totals.queues).into())
                }
                c => c.total(totals).map(Into::into),
            },
            Row::Queue(q) => Some(COLUMNS[col].text(q)),
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let c = COLUMNS[col];
        let theme = cx.theme();
        match self.rows.get(row) {
            None => div().into_any_element(),

            Some(Row::Group { vhost, totals }) => match c {
                Col::Name => {
                    let vhost = vhost.clone();
                    let collapsed = self.collapsed.contains(&vhost);
                    Button::new(("toggle-vhost", row))
                        .ghost()
                        .xsmall()
                        .label(format!(
                            "{} {}  ·  {}",
                            if collapsed { "▸" } else { "▾" },
                            vhost,
                            totals.queues
                        ))
                        .on_click(cx.listener(move |table, _, _, cx| {
                            cx.stop_propagation();
                            table.delegate_mut().toggle(&vhost);
                            cx.notify();
                        }))
                        .into_any_element()
                }
                c => div()
                    .w_full()
                    .text_color(theme.muted_foreground)
                    .children(c.total(totals))
                    .into_any_element(),
            },

            Some(Row::Queue(q)) => match c {
                Col::Name => div()
                    .pl_5()
                    .overflow_hidden()
                    .child(q.name.clone())
                    .into_any_element(),
                Col::Features => h_flex()
                    .gap_1()
                    .overflow_hidden()
                    .children(q.features.iter().enumerate().map(|(ix, feature)| {
                        let detail: SharedString = feature_text(&feature.detail).into();
                        div()
                            .id(("feature", row * 16 + ix))
                            .tooltip(move |window, cx| {
                                Tooltip::new(detail.clone()).build(window, cx)
                            })
                            .child(Tag::secondary().xsmall().child(feature.label.clone()))
                    }))
                    .into_any_element(),
                Col::State => {
                    let dot = match q.health() {
                        QueueHealth::Ok => theme.success,
                        QueueHealth::Idle => theme.muted_foreground,
                        QueueHealth::Degraded => theme.warning,
                        QueueHealth::Down => theme.danger,
                    };
                    h_flex()
                        .gap_2()
                        .items_center()
                        .child(div().size(px(8.)).rounded_full().bg(dot))
                        .child(q.state.clone())
                        .into_any_element()
                }
                Col::Kind => div()
                    .text_color(theme.muted_foreground)
                    .child(q.kind.clone())
                    .into_any_element(),
                _ => {
                    let bg = self.heat_bg(col, q, cx);
                    let zero = c.value(q) == 0.0;
                    div()
                        .w_full()
                        .px_1()
                        .rounded_sm()
                        .when_some(bg, |this, bg| this.bg(bg))
                        .when(zero, |this| this.text_color(cx.theme().muted_foreground))
                        .child(c.text(q))
                        .into_any_element()
                }
            },
        }
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let message = if self.queues.is_empty() {
            t!("table.no_queues")
        } else {
            t!("table.no_match")
        };
        h_flex()
            .size_full()
            .justify_center()
            .text_color(cx.theme().muted_foreground)
            .child(message.to_string())
    }
}
