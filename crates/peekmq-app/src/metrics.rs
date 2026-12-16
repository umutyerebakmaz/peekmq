//! The row of metric cards: a big current value over a one-minute area chart.

use gpui_kit::component::{ActiveTheme as _, chart::AreaChart, h_flex, v_flex};
use gpui_kit::*;
use peekmq_core::{ClusterSummary, MetricHistory};

use crate::format;
use rust_i18n::t;

/// Seconds of history each card shows.
pub const WINDOW_SECS: f64 = 60.0;

#[derive(Clone, Copy)]
pub enum Metric {
    Publish,
    Deliver,
    Ready,
    Unacked,
    Consumers,
}

impl Metric {
    pub const ALL: [Self; 5] = [
        Self::Publish,
        Self::Deliver,
        Self::Ready,
        Self::Unacked,
        Self::Consumers,
    ];

    fn title(self) -> String {
        match self {
            Self::Publish => t!("metric.publish"),
            Self::Deliver => t!("metric.deliver"),
            Self::Ready => t!("metric.ready"),
            Self::Unacked => t!("metric.unacked"),
            Self::Consumers => t!("metric.consumers"),
        }
        .into()
    }

    fn unit(self) -> String {
        match self {
            Self::Publish | Self::Deliver => t!("metric.unit_rate").into(),
            Self::Ready | Self::Unacked => t!("metric.unit_messages").into(),
            Self::Consumers => String::new(),
        }
    }

    pub fn read(self, c: &ClusterSummary) -> f64 {
        match self {
            Self::Publish => c.publish_rate,
            Self::Deliver => c.deliver_rate,
            Self::Ready => c.ready as f64,
            Self::Unacked => c.unacked as f64,
            Self::Consumers => c.consumers as f64,
        }
    }

    fn display(self, value: f64) -> String {
        match self {
            Self::Publish | Self::Deliver => format::rate(value),
            _ => format::count(value.max(0.0) as u64),
        }
    }

    fn color(self, cx: &App) -> Hsla {
        let t = cx.theme();
        match self {
            Self::Publish => t.chart_1,
            Self::Deliver => t.chart_2,
            Self::Ready => t.chart_3,
            Self::Unacked => t.chart_4,
            Self::Consumers => t.chart_5,
        }
    }
}

/// One history per metric, in `Metric::ALL` order.
pub struct Histories(pub [MetricHistory; 5]);

impl Default for Histories {
    fn default() -> Self {
        Self(std::array::from_fn(|_| MetricHistory::new(WINDOW_SECS)))
    }
}

impl Histories {
    pub fn record(&mut self, at: f64, cluster: &ClusterSummary) {
        for (metric, history) in Metric::ALL.into_iter().zip(&mut self.0) {
            history.push(at, metric.read(cluster));
        }
    }

    pub fn clear(&mut self) {
        self.0.iter_mut().for_each(MetricHistory::clear);
    }
}

#[derive(Clone)]
struct Point {
    label: SharedString,
    value: f64,
}

fn card(ix: usize, metric: Metric, history: &MetricHistory, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let color = metric.color(cx);
    let value = history.latest().unwrap_or(0.0);
    let peak = history.samples().map(|(_, v)| v).fold(0.0, f64::max);
    let data: Vec<Point> = history
        .samples()
        .map(|(t, v)| Point {
            label: format!("{t:.0}").into(),
            value: v,
        })
        .collect();

    v_flex()
        .flex_1()
        .min_w(px(150.))
        .h(px(104.))
        .p_3()
        .gap_1()
        .rounded_lg()
        .border_1()
        .border_color(theme.border)
        .bg(theme.secondary.opacity(0.4))
        .child(
            h_flex()
                .justify_between()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(
                    h_flex()
                        .gap_1p5()
                        .items_center()
                        .child(div().size(px(7.)).rounded_full().bg(color))
                        .child(metric.title()),
                )
                .child(t!("metric.peak", value = metric.display(peak))),
        )
        .child(
            div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(
                format!("{} {}", metric.display(value), metric.unit())
                    .trim_end()
                    .to_string(),
            ),
        )
        .child(
            div().flex_1().min_h_0().child(
                AreaChart::new(data)
                    .id(("metric-chart", ix))
                    .x(|p: &Point| p.label.clone())
                    .y(|p: &Point| p.value)
                    .y_domain(0.0, if peak > 0.0 { peak * 1.15 } else { 1.0 })
                    .stroke(color)
                    .fill(color.opacity(0.18))
                    .linear()
                    .x_axis(false)
                    .y_axis(false)
                    .grid(false)
                    .interactive(false)
                    .appear(false),
            ),
        )
}

pub fn cards(histories: &Histories, cx: &App) -> impl IntoElement {
    h_flex().gap_3().children(
        Metric::ALL
            .into_iter()
            .zip(&histories.0)
            .enumerate()
            .map(|(ix, (metric, history))| card(ix, metric, history, cx)),
    )
}
