//! The row of metric cards: a big current value over a one-minute area chart.

use gpui_kit::component::{ActiveTheme as _, chart::AreaChart, h_flex, v_flex};
use gpui_kit::*;
use peekmq_core::{ClusterSummary, MetricHistory};

use crate::format;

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

    fn title(self) -> &'static str {
        match self {
            Self::Publish => "Publish",
            Self::Deliver => "Deliver",
            Self::Ready => "Ready",
            Self::Unacked => "Unacked",
            Self::Consumers => "Consumers",
        }
    }

    fn unit(self) -> &'static str {
        match self {
            Self::Publish | Self::Deliver => "msg/s",
            Self::Ready | Self::Unacked => "messages",
            Self::Consumers => "",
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
                .child(format!("peak {}", metric.display(peak))),
        )
        .child(
            h_flex()
                .gap_1()
                .items_baseline()
                .child(
                    div()
                        .text_2xl()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(metric.display(value)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(theme.muted_foreground)
                        .child(metric.unit()),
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
