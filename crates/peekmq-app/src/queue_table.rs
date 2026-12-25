//! The queue list: grouped by vhost, searchable, sortable, with heat-tinted counts.

use std::collections::{HashMap, HashSet};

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

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Col {
    Name,
    Kind,
    Features,
    State,
    Messages,
    Ready,
    Unacked,
    Delayed,
    InRate,
    OutRate,
    Consumers,
}

const COLUMNS: [Col; 11] = [
    Col::Name,
    Col::Kind,
    Col::Features,
    Col::State,
    Col::Messages,
    Col::Ready,
    Col::Unacked,
    Col::Delayed,
    Col::InRate,
    Col::OutRate,
    Col::Consumers,
];

/// The queue name takes the room the other columns leave, within these.
const NAME_MIN: f32 = 200.;
const NAME_MAX: f32 = 640.;

/// The indent under the virtual host and the cell's own padding.
const NAME_PADDING: f32 = 36.;

/// What gives way first when the detail panel leaves little room. The panel
/// shows all of these for the selected queue; the counts and rates stay.
const YIELDING: [Col; 4] = [Col::Features, Col::Kind, Col::Consumers, Col::State];

/// Which kind of tint a numeric column gets when its value is high.
enum Tint {
    /// Messages waiting: green, so a full queue reads as content, not alarm.
    Backlog,
    /// Throughput: cool.
    Flow,
}

impl Col {
    /// Stable name, for the table and the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Col::Name => "name",
            Col::Kind => "type",
            Col::Features => "features",
            Col::State => "state",
            Col::Messages => "messages",
            Col::Ready => "ready",
            Col::Unacked => "unacked",
            Col::Delayed => "delayed",
            Col::InRate => "in",
            Col::OutRate => "out",
            Col::Consumers => "consumers",
        }
    }

    pub fn title(self) -> String {
        match self {
            Col::Name => t!("column.queue"),
            Col::Kind => t!("column.type"),
            Col::Features => t!("column.features"),
            Col::State => t!("column.state"),
            Col::Messages => t!("column.messages"),
            Col::Ready => t!("column.ready"),
            Col::Unacked => t!("column.unacked"),
            Col::Delayed => t!("column.delayed"),
            Col::InRate => t!("column.in_rate"),
            Col::OutRate => t!("column.out_rate"),
            Col::Consumers => t!("column.consumers"),
        }
        .into()
    }

    /// Every column the user can hide: all but the name.
    pub fn optional() -> impl Iterator<Item = Col> {
        COLUMNS.into_iter().filter(|c| *c != Col::Name)
    }

    fn width(self) -> f32 {
        match self {
            Col::Name => NAME_MIN,
            Col::Kind => 80.,
            Col::Features => 160.,
            Col::State => 100.,
            Col::Messages => 110.,
            Col::Ready => 90.,
            Col::Unacked => 105.,
            Col::Delayed => 90.,
            Col::InRate | Col::OutRate => 80.,
            Col::Consumers => 120.,
        }
    }

    fn index(self) -> usize {
        COLUMNS.iter().position(|c| *c == self).unwrap_or(0)
    }

    fn is_numeric(self) -> bool {
        !matches!(self, Col::Name | Col::Kind | Col::Features | Col::State)
    }

    fn tint(self) -> Option<Tint> {
        match self {
            Col::Messages | Col::Ready | Col::Unacked | Col::Delayed => Some(Tint::Backlog),
            Col::InRate | Col::OutRate => Some(Tint::Flow),
            _ => None,
        }
    }

    fn value(self, q: &QueueSummary) -> f64 {
        match self {
            Col::Messages => q.messages as f64,
            Col::Ready => q.ready as f64,
            Col::Unacked => q.unacked as f64,
            Col::Delayed => q.delayed as f64,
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
            Col::Delayed => format::count(t.delayed),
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
            Col::Delayed => format::count(q.delayed).into(),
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

/// The columns that are shown and how wide each one is.
#[derive(Clone, Debug, PartialEq)]
struct Layout(Vec<(Col, f32)>);

impl Default for Layout {
    fn default() -> Self {
        Self::new(&HashSet::from([Col::Delayed]), &HashMap::new(), 0., false)
    }
}

impl Layout {
    /// Lays the columns out in `room` pixels. With `tight`, columns give way
    /// in [`YIELDING`] order until the rest fits; otherwise the table scrolls.
    fn new(hidden: &HashSet<Col>, widths: &HashMap<Col, f32>, room: f32, tight: bool) -> Self {
        let mut shown: Vec<(Col, f32)> = COLUMNS
            .into_iter()
            .filter(|c| !hidden.contains(c))
            .map(|c| (c, widths.get(&c).copied().unwrap_or(c.width())))
            .collect();
        let total = |shown: &[(Col, f32)]| shown.iter().map(|(_, w)| w).sum::<f32>();
        if tight {
            for col in YIELDING {
                if total(&shown) <= room {
                    break;
                }
                shown.retain(|(c, _)| *c != col);
            }
        }
        // A name column the user has resized keeps its width.
        if !widths.contains_key(&Col::Name) {
            let left = room - total(&shown);
            for (col, width) in &mut shown {
                if *col == Col::Name {
                    *width = (*width + left).clamp(NAME_MIN, NAME_MAX).floor();
                }
            }
        }
        Self(shown)
    }

    fn col(&self, ix: usize) -> Col {
        self.0.get(ix).map_or(Col::Name, |(col, _)| *col)
    }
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
    /// Columns the user has turned off.
    hidden: HashSet<Col>,
    /// Some queue had delayed messages since connecting.
    has_delayed: bool,
    /// Widths the user has dragged.
    widths: HashMap<Col, f32>,
    layout: Layout,
    room: f32,
    tight: bool,
}

impl QueueTable {
    pub fn set_queues(&mut self, queues: Vec<QueueSummary>) {
        self.queues = queues;
        // It stays once seen: columns that come and go would be worse.
        if !self.has_delayed && self.queues.iter().any(|q| q.delayed > 0) {
            self.has_delayed = true;
            self.lay_out();
        }
        self.rebuild();
    }

    /// Most brokers never have a delayed message; their tables do without
    /// the column.
    pub fn has_delayed(&self) -> bool {
        self.has_delayed
    }

    pub fn clear(&mut self) {
        self.queues.clear();
        self.has_delayed = false;
        self.sort = self.sort.filter(|(col, _)| *col != Col::Delayed);
        self.lay_out();
        self.rebuild();
    }

    pub fn set_query(&mut self, query: String) {
        self.query = query;
        self.rebuild();
    }

    /// Turns off exactly the columns with these keys.
    pub fn set_hidden(&mut self, keys: &[String]) {
        self.hidden = Col::optional()
            .filter(|c| keys.iter().any(|k| k == c.key()))
            .collect();
        // Rows must not stay ordered by something that is not on screen.
        if self.sort.is_some_and(|(col, _)| self.hidden.contains(&col)) {
            self.sort = None;
            self.rebuild();
        }
        self.lay_out();
    }

    /// Tells the table how much room it has, and whether columns should give
    /// way to fit it. Returns whether the columns changed.
    pub fn set_room(&mut self, room: f32, tight: bool) -> bool {
        if (self.room, self.tight) == (room, tight) {
            return false;
        }
        (self.room, self.tight) = (room, tight);
        self.lay_out()
    }

    /// Keeps the widths the user has dragged, given those of every column on
    /// screen.
    pub fn keep_widths(&mut self, widths: &[Pixels]) {
        for ((col, was), now) in self.layout.0.iter().zip(widths) {
            let now = f32::from(*now);
            if (now - was).abs() > 0.5 {
                self.widths.insert(*col, now);
            }
        }
        self.lay_out();
    }

    fn lay_out(&mut self) -> bool {
        let mut hidden = self.hidden.clone();
        if !self.has_delayed {
            hidden.insert(Col::Delayed);
        }
        let layout = Layout::new(&hidden, &self.widths, self.room, self.tight);
        let changed = layout != self.layout;
        self.layout = layout;
        changed
    }

    /// `false` for a column that is on but has no room beside the panel.
    pub fn has_room_for(&self, col: Col) -> bool {
        self.hidden.contains(&col) || self.layout.0.iter().any(|(c, _)| *c == col)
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

    fn heat_bg(&self, col: Col, q: &QueueSummary, cx: &App) -> Option<Hsla> {
        let level = heat(col.value(q), self.max[col.index()]);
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

/// How wide a queue name is when nothing cuts it off.
fn name_width(name: &SharedString, window: &Window) -> f32 {
    let run = window.text_style().to_run(name.len());
    // Table cells use the small text size.
    let size = window.rem_size() * 0.875;
    window
        .text_system()
        .shape_line(name.clone(), size, &[run], None)
        .width
        .into()
}

impl TableDelegate for QueueTable {
    fn columns_count(&self, _: &App) -> usize {
        self.layout.0.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, col: usize, _: &App) -> Column {
        let Some(&(col, width)) = self.layout.0.get(col) else {
            return Column::new("", "");
        };
        let column = Column::new(col.key(), col.title()).width(px(width));
        let column = match (col, self.sort) {
            (Col::Features, _) => column,
            // Columns are rebuilt on every poll: keep the arrow.
            (_, Some((sorted, sort))) if sorted == col => column.sort(sort),
            _ => column.sortable(),
        };
        match (col, col.is_numeric()) {
            (Col::Name, _) => column.min_width(px(120.)),
            (_, true) => column.text_right(),
            (_, false) => column,
        }
    }

    fn perform_sort(
        &mut self,
        col: usize,
        sort: ColumnSort,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) {
        self.sort = Some((self.layout.col(col), sort));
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
            Row::Group { vhost, totals } => match self.layout.col(col) {
                Col::Name => {
                    Some(t!("table.group_label", vhost = vhost, count = totals.queues).into())
                }
                c => c.total(totals).map(Into::into),
            },
            Row::Queue(q) => Some(self.layout.col(col).text(q)),
        }
    }

    fn render_td(
        &mut self,
        row: usize,
        col: usize,
        window: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let c = self.layout.col(col);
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
                Col::Name => {
                    let name: SharedString = q.name.clone().into();
                    let full = name.clone();
                    let width = self.layout.0.get(col).map_or(0., |(_, width)| *width);
                    let cut = name_width(&name, window) > width - NAME_PADDING;
                    div()
                        .id(("queue-name", row))
                        .w_full()
                        .pl_5()
                        .truncate()
                        .when(cut, |this| {
                            this.tooltip(move |window, cx| {
                                Tooltip::new(full.clone()).build(window, cx)
                            })
                        })
                        .child(name)
                        .into_any_element()
                }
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
                    let bg = self.heat_bg(c, q, cx);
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

#[cfg(test)]
mod tests {
    // Not `super::*`: GPUI's glob export would shadow `#[test]`.
    use super::{COLUMNS, Col, Layout, NAME_MAX, NAME_MIN, QueueTable};
    use gpui_kit::component::table::ColumnSort;
    use gpui_kit::px;
    use std::collections::{HashMap, HashSet};

    fn cols(layout: &Layout) -> Vec<Col> {
        layout.0.iter().map(|(c, _)| *c).collect()
    }

    fn total(layout: &Layout) -> f32 {
        layout.0.iter().map(|(_, w)| w).sum()
    }

    #[test]
    fn the_name_takes_the_room_that_is_left() {
        let layout = |room| Layout::new(&HashSet::new(), &HashMap::new(), room, false);
        assert_eq!(cols(&layout(1216.)), COLUMNS);
        assert_eq!(total(&layout(1216.)), 1216.);
        assert_eq!(layout(5000.).0[0], (Col::Name, NAME_MAX));
        assert_eq!(layout(500.).0[0], (Col::Name, NAME_MIN));
        assert_eq!(cols(&layout(500.)), COLUMNS, "scrolls without a panel");
    }

    #[test]
    fn counts_and_rates_stay_beside_the_panel() {
        let layout = Layout::new(&HashSet::new(), &HashMap::new(), 762., true);
        use Col::*;
        assert_eq!(
            cols(&layout),
            [Name, Messages, Ready, Unacked, Delayed, InRate, OutRate]
        );
        assert!(total(&layout) <= 762.);
    }

    #[test]
    fn delayed_is_a_column_once_a_queue_has_delayed_messages() {
        let queue = |delayed| peekmq_core::QueueSummary {
            vhost: "/".into(),
            name: "payments".into(),
            kind: "quorum".into(),
            state: "running".into(),
            node: String::new(),
            messages: delayed,
            ready: 0,
            unacked: 0,
            delayed,
            consumers: 0,
            publish_rate: 0.,
            deliver_rate: 0.,
            features: Vec::new(),
        };
        let mut table = QueueTable::default();
        let mut after = |delayed| {
            table.set_queues(vec![queue(delayed)]);
            cols(&table.layout).contains(&Col::Delayed)
        };
        assert_eq!([after(0), after(3), after(0)], [false, true, true]);
        table.clear();
        assert!(!table.has_delayed());
    }

    #[test]
    fn hiding_the_sorted_column_drops_the_sort() {
        let mut table = QueueTable {
            sort: Some((Col::Ready, ColumnSort::Descending)),
            ..Default::default()
        };
        table.set_hidden(&["type".into(), "name".into(), "unknown".into()]);
        assert!(table.sort.is_some());
        assert_eq!(table.hidden, HashSet::from([Col::Kind]), "the name stays");
        table.set_hidden(&["ready".into()]);
        assert!(table.sort.is_none());
    }

    #[test]
    fn only_dragged_widths_are_kept() {
        let mut table = QueueTable::default();
        table.set_room(1216., false);
        let mut widths: Vec<_> = table.layout.0.iter().map(|(_, w)| px(*w)).collect();
        widths[1] = px(140.);
        table.keep_widths(&widths);
        assert_eq!(table.widths, HashMap::from([(Col::Kind, 140.)]));
        assert_eq!(total(&table.layout), 1216., "the name gave way");
    }
}
