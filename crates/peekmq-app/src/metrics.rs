//! The row of metric cards: a big current value over the last minute, moving
//! in real time.
//!
//! The broker keeps the history of everything but consumers, so the charts
//! are full as soon as PeekMQ is connected.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::component::{ActiveTheme as _, h_flex, v_flex};
use gpui_kit::*;
use peekmq_core::{ClusterPulse, ClusterSummary, ConnectionProfile, QueueHistory};
use rust_i18n::t;

use crate::live_plot::{LivePlot, Moment, SAMPLES_DELAY, Series, approach, next_frame, unix_ms};
use crate::{format, runtime};

/// Milliseconds of history each card shows.
const WINDOW: u64 = 60_000;
const CARD_HEIGHT: f32 = 124.;
const PLOT_HEIGHT: f32 = 50.;
/// The cards stop reading the broker when not drawn for this long, because
/// another page is open.
const OUT_OF_SIGHT: Duration = Duration::from_secs(5);

#[derive(Clone, Copy)]
enum Metric {
    Publish,
    Deliver,
    Ready,
    Unacked,
    Consumers,
}

impl Metric {
    const ALL: [Self; 5] = [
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

    fn id(self) -> &'static str {
        match self {
            Self::Publish => "metric-publish",
            Self::Deliver => "metric-deliver",
            Self::Ready => "metric-ready",
            Self::Unacked => "metric-unacked",
            Self::Consumers => "metric-consumers",
        }
    }

    fn read(self, c: &ClusterSummary) -> f64 {
        match self {
            Self::Publish => c.publish_rate,
            Self::Deliver => c.deliver_rate,
            Self::Ready => c.ready as f64,
            Self::Unacked => c.unacked as f64,
            Self::Consumers => c.consumers as f64,
        }
    }

    fn display(self) -> fn(f64) -> String {
        match self {
            Self::Publish | Self::Deliver => format::rate,
            _ => |value| format::count(value.max(0.0) as u64),
        }
    }

    fn color(self, cx: &App) -> Hsla {
        let t = cx.theme();
        match self {
            Self::Publish => t.chart_1,
            Self::Deliver => t.chart_2,
            // The theme's darker blues hardly show on a dark background.
            Self::Ready | Self::Unacked | Self::Consumers => t.chart_3,
        }
    }
}

/// The cards. Lives as long as the window; [`MetricCards::set_profile`]
/// starts over with another broker.
pub struct MetricCards {
    profile: Option<ConnectionProfile>,
    /// From the last refresh.
    summary: Option<ClusterSummary>,
    history: QueueHistory,
    /// `(time, consumers)` as read, oldest first.
    consumers: VecDeque<(u64, u64)>,
    /// Automatic refresh is paused: the charts stand still.
    paused: bool,
    /// The moment they stand still at.
    frozen_at: Option<u64>,
    /// The edges of each axis as drawn, on their way to the right ones.
    axes: [Option<(f64, f64)>; 5],
    drawn: Instant,
    _watch: Option<Task<()>>,
    _frame: Option<Task<()>>,
}

impl MetricCards {
    pub fn new() -> Self {
        Self {
            profile: None,
            summary: None,
            history: QueueHistory::default(),
            consumers: VecDeque::new(),
            paused: false,
            frozen_at: None,
            axes: [None; 5],
            drawn: Instant::now(),
            _watch: None,
            _frame: None,
        }
    }

    pub fn set_profile(&mut self, profile: Option<ConnectionProfile>, cx: &mut Context<Self>) {
        *self = Self {
            profile,
            paused: self.paused,
            ..Self::new()
        };
        cx.notify();
    }

    /// The numbers of a refresh.
    pub fn set_summary(&mut self, summary: ClusterSummary, paused: bool, cx: &mut Context<Self>) {
        self.summary = Some(summary);
        self.paused = paused;
        // Also when still paused: a refresh by hand moves the charts on.
        self.frozen_at = None;
        cx.notify();
    }

    fn push(&mut self, pulse: ClusterPulse) {
        self.history = pulse.history;
        self.consumers.push_back((pulse.at, pulse.consumers));
        let oldest = pulse.at.saturating_sub(WINDOW + SAMPLES_DELAY + 5_000);
        while self.consumers.front().is_some_and(|(at, _)| *at < oldest) {
            self.consumers.pop_front();
        }
    }

    /// Reads the broker for as long as the cards are drawn; once, when paused.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some(profile) = self.profile.clone() else {
            return;
        };
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        runtime().spawn(async move {
            // Ends with the first reading after the receiver is dropped.
            let _ = peekmq_core::watch_cluster(&profile, |pulse| tx.send(pulse).is_ok()).await;
        });
        self._watch = Some(cx.spawn(async move |this, cx| {
            while let Some(pulse) = rx.recv().await {
                let go_on = this.update(cx, |this, cx| {
                    let hidden = this.drawn.elapsed() > OUT_OF_SIGHT;
                    if !hidden {
                        this.push(pulse);
                    }
                    if this.paused {
                        this.frozen_at = Some(unix_ms());
                        cx.notify();
                    }
                    if hidden || this.paused {
                        this._watch = None;
                        return false;
                    }
                    true
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    fn moments(&self, metric: Metric) -> Vec<Moment<1>> {
        let history = &self.history;
        let moment = |(at, value)| Moment {
            at,
            values: [value],
        };
        match metric {
            Metric::Publish => history
                .rates
                .iter()
                .map(|s| moment((s.at, s.publish)))
                .collect(),
            Metric::Deliver => history
                .rates
                .iter()
                .map(|s| moment((s.at, s.deliver)))
                .collect(),
            Metric::Ready => history
                .lengths
                .iter()
                .map(|s| moment((s.at, s.ready as f64)))
                .collect(),
            Metric::Unacked => history
                .lengths
                .iter()
                .map(|s| moment((s.at, s.unacked as f64)))
                .collect(),
            Metric::Consumers => self
                .consumers
                .iter()
                .map(|&(at, n)| moment((at, n as f64)))
                .collect(),
        }
    }

    fn card(&mut self, ix: usize, metric: Metric, now: u64, cx: &App) -> impl IntoElement {
        let theme = cx.theme();
        let color = metric.color(cx);
        let display = metric.display();
        let value = self.summary.as_ref().map_or(0.0, |c| metric.read(c));
        let end = now.saturating_sub(SAMPLES_DELAY);
        let series = Series::new(self.moments(metric), WINDOW, end, now);
        // The value on the card can be newer than the chart.
        let peak = series.peak().max(value);

        let goal = axis(series.low(), series.peak());
        let span = goal.1 - goal.0;
        let edges = match self.axes[ix] {
            Some((low, high)) if self.frozen_at.is_none() => {
                (approach(low, goal.0, span), approach(high, goal.1, span))
            }
            _ => goal,
        };
        if !series.moments.is_empty() {
            self.axes[ix] = Some(edges);
        }

        v_flex()
            .flex_1()
            .min_w(px(150.))
            .h(px(CARD_HEIGHT))
            .justify_between()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .bg(theme.secondary.opacity(0.4))
            .child(
                v_flex()
                    .px_3()
                    .pt_3()
                    .gap_1()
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
                            .child(t!("metric.peak", value = display(peak))),
                    )
                    .child(
                        div().text_2xl().font_weight(FontWeight::SEMIBOLD).child(
                            format!("{} {}", display(value), metric.unit())
                                .trim_end()
                                .to_string(),
                        ),
                    ),
            )
            .child(
                // From edge to edge, along the bottom of the card.
                div().h(px(PLOT_HEIGHT)).child(LivePlot {
                    id: metric.id(),
                    title: metric.title().into(),
                    lines: [(metric.title().into(), color)],
                    series,
                    axis: edges,
                    grid: false,
                    display,
                }),
            )
    }
}

impl Render for MetricCards {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = Instant::now();
        if self.profile.is_some() && self.frozen_at.is_none() {
            if self._watch.is_none() {
                self.watch(cx);
            }
            self._frame = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(next_frame()).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            }));
        }
        let now = self.frozen_at.unwrap_or_else(unix_ms);
        let cards: Vec<_> = Metric::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, metric)| self.card(ix, metric, now, cx).into_any_element())
            .collect();
        h_flex().w_full().gap_3().children(cards)
    }
}

/// The bottom and top of a card's chart. It has no scale to read, only a
/// shape, so it zooms in on what changes. But it never spans less than a
/// fifth of the value: a wobble of one percent stays a wobble.
fn axis(low: f64, high: f64) -> (f64, f64) {
    if high <= 0.0 {
        return (0.0, 1.0);
    }
    let span = ((high - low) * 1.25).max(high * 0.2);
    let middle = (low + high) / 2.0;
    ((middle - span / 2.0).max(0.0), middle + span / 2.0)
}

#[cfg(test)]
mod tests {
    // Not a glob: `gpui_kit::*` would bring in GPUI's own `test` attribute.
    use super::axis;

    /// How much of the chart's height a change from `low` to `high` takes.
    fn share(low: f64, high: f64) -> f64 {
        let (bottom, top) = axis(low, high);
        assert!(bottom <= low && top >= high && bottom >= 0.0);
        (high - low) / (top - bottom)
    }

    #[test]
    fn real_changes_fill_the_chart_and_noise_does_not() {
        assert!(share(0.0, 50.0) > 0.8);
        assert!(share(800.0, 1_000.0) > 0.7);
        assert!(share(990.0, 1_000.0) < 0.06);
    }

    #[test]
    fn a_steady_value_runs_through_the_middle() {
        let (bottom, top) = axis(50.0, 50.0);
        assert!((50.0 - bottom - (top - 50.0)).abs() < 1e-9);
        assert_eq!(axis(0.0, 0.0), (0.0, 1.0));
    }
}
