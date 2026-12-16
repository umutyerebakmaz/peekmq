//! The exchange list: searchable and sortable, with feature badges and rates.

use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, h_flex,
    table::{Column, ColumnSort, TableDelegate, TableState},
    tag::Tag,
    tooltip::Tooltip,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use peekmq_core::{ExchangeKey, ExchangeSummary, heat};
use rust_i18n::t;

use crate::format;
use crate::i18n::feature_text;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Name,
    Vhost,
    Kind,
    Features,
    InRate,
    OutRate,
}

const COLUMNS: [Col; 6] = [
    Col::Name,
    Col::Vhost,
    Col::Kind,
    Col::Features,
    Col::InRate,
    Col::OutRate,
];

impl Col {
    fn column(self) -> Column {
        let (key, title, width) = match self {
            Col::Name => ("name", t!("column.exchange"), 320.),
            Col::Vhost => ("vhost", t!("column.vhost"), 120.),
            Col::Kind => ("type", t!("column.type"), 110.),
            Col::Features => ("features", t!("column.features"), 170.),
            Col::InRate => ("in", t!("column.in_rate"), 90.),
            Col::OutRate => ("out", t!("column.out_rate"), 90.),
        };
        let column = Column::new(key, title.to_string()).width(px(width));
        match self {
            Col::Features => column,
            Col::InRate | Col::OutRate => column.sortable().text_right(),
            _ => column.sortable(),
        }
    }

    fn value(self, e: &ExchangeSummary) -> f64 {
        match self {
            Col::InRate => e.publish_in_rate,
            Col::OutRate => e.publish_out_rate,
            _ => 0.0,
        }
    }

    fn compare(self, a: &ExchangeSummary, b: &ExchangeSummary) -> std::cmp::Ordering {
        match self {
            Col::Name => a.name.cmp(&b.name),
            Col::Vhost => a.vhost.cmp(&b.vhost),
            Col::Kind => a.kind.cmp(&b.kind),
            Col::Features => std::cmp::Ordering::Equal,
            Col::InRate | Col::OutRate => self.value(a).total_cmp(&self.value(b)),
        }
    }
}

/// The name shown for an exchange; the default exchange has none.
pub fn exchange_label(name: &str) -> String {
    if name.is_empty() {
        t!("common.default_exchange").into()
    } else {
        name.to_string()
    }
}

#[derive(Default)]
pub struct ExchangeTable {
    exchanges: Vec<ExchangeSummary>,
    query: String,
    sort: Option<(Col, ColumnSort)>,
    rows: Vec<ExchangeSummary>,
    /// Largest in and out rates among the shown rows, for the heat tint.
    max: [f64; 2],
}

impl ExchangeTable {
    pub fn set_exchanges(&mut self, exchanges: Vec<ExchangeSummary>) {
        self.exchanges = exchanges;
        self.rebuild();
    }

    pub fn clear(&mut self) {
        self.exchanges.clear();
        self.rebuild();
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.rebuild();
    }

    pub fn key_at(&self, row: usize) -> Option<ExchangeKey> {
        self.rows.get(row).map(ExchangeSummary::key)
    }

    pub fn row_of(&self, key: &ExchangeKey) -> Option<usize> {
        self.rows
            .iter()
            .position(|e| e.vhost == key.vhost && e.name == key.name)
    }

    pub fn contains(&self, key: &ExchangeKey) -> bool {
        self.exchanges
            .iter()
            .any(|e| e.vhost == key.vhost && e.name == key.name)
    }

    fn rebuild(&mut self) {
        let mut rows: Vec<ExchangeSummary> = self
            .exchanges
            .iter()
            .filter(|e| e.matches(&self.query))
            .cloned()
            .collect();
        if let Some((col, sort)) = self.sort {
            match sort {
                ColumnSort::Ascending => rows.sort_by(|a, b| col.compare(a, b)),
                ColumnSort::Descending => rows.sort_by(|a, b| col.compare(b, a)),
                ColumnSort::Default => {}
            }
        }
        self.max = [
            rows.iter().map(|e| e.publish_in_rate).fold(0.0, f64::max),
            rows.iter().map(|e| e.publish_out_rate).fold(0.0, f64::max),
        ];
        self.rows = rows;
    }
}

impl TableDelegate for ExchangeTable {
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

    fn cell_label(&self, row: usize, col: usize, _: &App) -> Option<SharedString> {
        let e = self.rows.get(row)?;
        Some(match COLUMNS[col] {
            Col::Name => exchange_label(&e.name).into(),
            Col::Vhost => e.vhost.clone().into(),
            Col::Kind => e.kind.clone().into(),
            Col::Features => e
                .features
                .iter()
                .map(|f| f.label.as_str())
                .collect::<Vec<_>>()
                .join(" ")
                .into(),
            Col::InRate => format::rate(e.publish_in_rate).into(),
            Col::OutRate => format::rate(e.publish_out_rate).into(),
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
        let Some(e) = self.rows.get(row) else {
            return div().into_any_element();
        };
        match COLUMNS[col] {
            Col::Name => div()
                .overflow_hidden()
                .when(e.name.is_empty(), |this| {
                    this.italic().text_color(theme.muted_foreground)
                })
                .child(exchange_label(&e.name))
                .into_any_element(),
            Col::Vhost | Col::Kind => div()
                .text_color(theme.muted_foreground)
                .child(if COLUMNS[col] == Col::Vhost {
                    e.vhost.clone()
                } else {
                    e.kind.clone()
                })
                .into_any_element(),
            Col::Features => h_flex()
                .gap_1()
                .overflow_hidden()
                .children(e.features.iter().enumerate().map(|(ix, feature)| {
                    let detail: SharedString = feature_text(&feature.detail).into();
                    div()
                        .id(("exchange-feature", row * 16 + ix))
                        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
                        .child(Tag::secondary().xsmall().child(feature.label.clone()))
                }))
                .into_any_element(),
            c @ (Col::InRate | Col::OutRate) => {
                let value = c.value(e);
                let max = self.max[if c == Col::InRate { 0 } else { 1 }];
                let level = heat(value, max);
                div()
                    .w_full()
                    .px_1()
                    .rounded_sm()
                    .when(level > 0.0, |this| {
                        this.bg(theme.info.opacity(0.08 + 0.42 * level))
                    })
                    .when(value == 0.0, |this| this.text_color(theme.muted_foreground))
                    .child(format::rate(value))
                    .into_any_element()
            }
        }
    }

    fn render_empty(
        &mut self,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let message = if self.exchanges.is_empty() {
            t!("exchange.none")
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
