//! Two charts of the selected queue: how many messages it holds, and how fast
//! they come and go. Counts and rates have different units, so they never
//! share an axis.
//!
//! The live range reads the queue every second and slides over time. It shows
//! each moment a little late, once the reading after it is in, so the line
//! always runs between two real values and never ahead of them. The longer
//! ranges are drawn from the broker's history at every refresh.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::*;
use peekmq_core::{
    ConnectionProfile, LengthSample, QueueHistory, QueueKey, QueuePulse, RateSample,
};

use super::PeekMq;
use super::detail_panel::section_title;
use crate::live_plot::{LivePlot, Moment, SAMPLES_DELAY, Series, approach, next_frame, unix_ms};
use crate::settings::ChartRange;
use crate::{format, runtime};
use rust_i18n::t;

const PLOT_HEIGHT: f32 = 68.;

/// How late exact counts are drawn, in milliseconds. They come every second;
/// the broker's own samples need [`SAMPLES_DELAY`].
const COUNTS_DELAY: u64 = 2_000;

/// The charts stop reading the queue when not drawn for this long, because
/// another tab or page is open.
const OUT_OF_SIGHT: Duration = Duration::from_secs(3);

/// Next to the theme's blue. The theme's own chart colors are shades of one
/// blue, too close to tell crossing lines apart; these three stay distinct on
/// both backgrounds, also with a color vision deficiency.
const AMBER: u32 = 0xd97706;
const PINK: u32 = 0xdb2777;

/// What the charts of one queue show.
pub(super) struct QueueCharts {
    app: WeakEntity<PeekMq>,
    source: Option<(ConnectionProfile, QueueKey)>,
    range: ChartRange,
    /// Automatic refresh is paused: nothing moves.
    paused: bool,
    /// From the last refresh, on the broker's clock.
    history: QueueHistory,
    live: Live,
    /// The top of each axis as drawn, on its way to the round number.
    tops: [f64; 2],
    drawn: Instant,
    watching_since: Instant,
    _watch: Option<Task<()>>,
    _frame: Option<Task<()>>,
}

/// What the live range has read, on this computer's clock.
#[derive(Default)]
struct Live {
    samples: QueueHistory,
    counts: VecDeque<LengthSample>,
}

impl Live {
    fn push(&mut self, pulse: QueuePulse) {
        self.samples = pulse.history;
        if let Some(now) = pulse.now
            && self.counts.back().is_none_or(|last| last.at < now.at)
        {
            self.counts.push_back(now);
            let oldest = now
                .at
                .saturating_sub(ChartRange::Live.secs() * 1000 + 10_000);
            while self.counts.front().is_some_and(|s| s.at < oldest) {
                self.counts.pop_front();
            }
        }
    }

    fn is_empty(&self) -> bool {
        self.samples.lengths.is_empty() && self.counts.is_empty()
    }

    /// The broker's samples, then the exact counts. The sample just before the
    /// first exact count is left out: until the next one arrives it repeats an
    /// older value, and would draw a cliff that never was.
    fn lengths(&self) -> Vec<LengthSample> {
        let exact_from = self.counts.front().map_or(u64::MAX, |s| s.at);
        self.samples
            .lengths
            .iter()
            .filter(|s| s.at.saturating_add(5_000) <= exact_from)
            .chain(&self.counts)
            .copied()
            .collect()
    }
}

impl QueueCharts {
    pub(super) fn new(app: WeakEntity<PeekMq>, range: ChartRange) -> Self {
        Self {
            app,
            source: None,
            range,
            paused: false,
            history: QueueHistory::default(),
            live: Live::default(),
            tops: [0.0; 2],
            drawn: Instant::now(),
            watching_since: Instant::now(),
            _watch: None,
            _frame: None,
        }
    }

    /// Shows another queue, or none.
    pub(super) fn set_queue(&mut self, source: Option<(ConnectionProfile, QueueKey)>) {
        self.source = source;
        self.history = QueueHistory::default();
        self.tops = [0.0; 2];
        self.stop();
    }

    pub(super) fn set_history(
        &mut self,
        history: QueueHistory,
        paused: bool,
        cx: &mut Context<Self>,
    ) {
        self.history = history;
        self.set_paused(paused, cx);
    }

    pub(super) fn set_paused(&mut self, paused: bool, cx: &mut Context<Self>) {
        self.paused = paused;
        if paused {
            self.stop();
        }
        cx.notify();
    }

    pub(super) fn set_range(&mut self, range: ChartRange, cx: &mut Context<Self>) {
        self.range = range;
        self.stop();
        cx.notify();
    }

    /// The exact counts read within the last seconds, while live.
    pub(super) fn counts(&self) -> Option<LengthSample> {
        let recent = unix_ms().saturating_sub(5_000);
        self.live.counts.back().copied().filter(|s| s.at >= recent)
    }

    fn stop(&mut self) {
        self._watch = None;
        self._frame = None;
        self.live = Live::default();
    }

    /// Reads the queue every second for as long as the charts are drawn.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some((profile, key)) = self.source.clone() else {
            return;
        };
        self.watching_since = Instant::now();
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        runtime().spawn(async move {
            // Ends with the first reading after the receiver is dropped.
            let _ = peekmq_core::watch_queue(&profile, &key, |pulse| tx.send(pulse).is_ok()).await;
        });
        self._watch = Some(cx.spawn(async move |this, cx| {
            while let Some(pulse) = rx.recv().await {
                let go_on = this.update(cx, |this, _| {
                    if this.drawn.elapsed() > OUT_OF_SIGHT {
                        this.stop();
                        return false;
                    }
                    this.live.push(pulse);
                    true
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
        }));
    }

    /// Draws the next frame in a moment. Nothing is scheduled once the charts
    /// are not drawn any more.
    fn schedule_frame(&mut self, cx: &mut Context<Self>) {
        self._frame = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(next_frame()).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        }));
    }

    /// The two charts' data and time spans for this frame.
    fn frames(&self) -> Option<(Series<2>, Series<3>)> {
        let span = self.range.secs() * 1000;
        if self.range == ChartRange::Live && !self.paused {
            if !self.live.is_empty() {
                let now = unix_ms();
                let delay = match self.live.counts.is_empty() {
                    true => SAMPLES_DELAY,
                    false => COUNTS_DELAY,
                };
                return Some((
                    Series::new(
                        lengths(&self.live.lengths()),
                        span,
                        now.saturating_sub(delay),
                        now,
                    ),
                    Series::new(
                        rates(&self.live.samples.rates),
                        span,
                        now.saturating_sub(SAMPLES_DELAY),
                        now,
                    ),
                ));
            }
            // The first reading is on its way: an empty frame for a moment,
            // rather than a chart that jumps when it arrives.
            if self.watching_since.elapsed() < Duration::from_secs(2) {
                let (now, none) = (unix_ms(), QueueHistory::default());
                return Some((
                    Series::new(lengths(&none.lengths), span, now, now),
                    Series::new(rates(&none.rates), span, now, now),
                ));
            }
        }
        let history = &self.history;
        if history.lengths.len() < 2 && history.rates.len() < 2 {
            return None; // the broker keeps no statistics
        }
        let lengths_end = history.lengths.last().map_or(0, |s| s.at);
        let rates_end = history.rates.last().map_or(0, |s| s.at);
        Some((
            Series::new(lengths(&history.lengths), span, lengths_end, lengths_end),
            Series::new(rates(&history.rates), span, rates_end, rates_end),
        ))
    }

    fn range_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .flex_none()
            .gap_1()
            .children(ChartRange::ALL.into_iter().map(|range| {
                Button::new(range.id())
                    .ghost()
                    .xsmall()
                    .label(range.label())
                    .tooltip(range.hint())
                    .selected(range == self.range)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let _ = this
                            .app
                            .update(cx, |app, cx| app.set_chart_range(range, cx));
                        this.set_range(range, cx);
                    }))
            }))
    }
}

impl Render for QueueCharts {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.drawn = Instant::now();
        let live = self.range == ChartRange::Live && !self.paused && self.source.is_some();
        if live {
            if self._watch.is_none() {
                self.watch(cx);
            }
            self.schedule_frame(cx);
        }

        let Some((lengths, rates)) = self.frames() else {
            return div();
        };
        for (top, goal) in self
            .tops
            .iter_mut()
            .zip([ceiling(lengths.peak()), ceiling(rates.peak())])
        {
            *top = match live && *top > 0.0 {
                true => approach(*top, goal, goal),
                false => goal,
            };
        }

        let blue = cx.theme().chart_2;
        let (amber, pink): (Hsla, Hsla) = (rgb(AMBER).into(), rgb(PINK).into());
        v_flex()
            .gap_2()
            .child(
                h_flex()
                    .justify_between()
                    .items_end()
                    .child(section_title(&t!("detail.section.history"), cx))
                    .child(self.range_buttons(cx)),
            )
            .child(card(
                LivePlot {
                    id: "queue-lengths-chart",
                    title: t!("chart.queue_messages").to_string().into(),
                    lines: [
                        (t!("metric.ready").to_string().into(), blue),
                        (t!("metric.unacked").to_string().into(), amber),
                    ],
                    series: lengths,
                    axis: (0.0, self.tops[0]),
                    grid: true,
                    display: |v| format::count(v as u64),
                },
                cx,
            ))
            .child(card(
                LivePlot {
                    id: "queue-rates-chart",
                    title: t!("chart.queue_rates").to_string().into(),
                    lines: [
                        (t!("detail.publish_rate").to_string().into(), blue),
                        (t!("detail.deliver_rate").to_string().into(), amber),
                        (t!("detail.ack_rate").to_string().into(), pink),
                    ],
                    series: rates,
                    axis: (0.0, self.tops[1]),
                    grid: true,
                    display: format::rate,
                },
                cx,
            ))
    }
}

fn lengths(samples: &[LengthSample]) -> Vec<Moment<2>> {
    let moment = |s: &LengthSample| Moment {
        at: s.at,
        values: [s.ready as f64, s.unacked as f64],
    };
    samples.iter().map(moment).collect()
}

fn rates(samples: &[RateSample]) -> Vec<Moment<3>> {
    let moment = |s: &RateSample| Moment {
        at: s.at,
        values: [s.publish, s.deliver, s.ack],
    };
    samples.iter().map(moment).collect()
}

fn card<const N: usize>(plot: LivePlot<N>, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let legend = h_flex()
        .min_w_0()
        .flex_wrap()
        .gap_x_3()
        .children(plot.lines.iter().map(|(name, color)| {
            h_flex()
                .gap_1p5()
                .items_center()
                .child(div().size(px(7.)).rounded_full().bg(*color))
                .child(name.clone())
        }));
    // The value of the top grid line.
    let top = (plot.display)(ceiling(plot.series.peak()));

    v_flex()
        .p_2()
        .gap_1p5()
        .rounded_md()
        .bg(theme.secondary.opacity(0.5))
        .child(
            h_flex()
                .justify_between()
                .items_end()
                .gap_2()
                .text_xs()
                .text_color(theme.muted_foreground)
                .child(legend)
                .child(div().flex_none().child(top)),
        )
        .child(div().h(px(PLOT_HEIGHT)).child(plot))
}

/// The top of the axis: the next round number, so that the scale does not
/// change with every value.
fn ceiling(peak: f64) -> f64 {
    if peak <= 1.0 {
        return 1.0;
    }
    let unit = 10f64.powf(peak.log10().floor());
    [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 8.0]
        .into_iter()
        .map(|step| step * unit)
        .find(|&top| top >= peak)
        .unwrap_or(10.0 * unit)
}

#[cfg(test)]
mod tests {
    // Not a glob: `gpui_kit::*` would bring in GPUI's own `test` attribute.
    use super::{Live, ceiling};
    use peekmq_core::{LengthSample, QueueHistory, QueuePulse};

    #[test]
    fn the_axis_ends_at_a_round_number() {
        for (peak, top) in [
            (0.0, 1.0),
            (0.4, 1.0),
            (1.0, 1.0),
            (2.2, 3.0),
            (10.0, 10.0),
            (61.0, 80.0),
            (99.0, 100.0),
            (337.0, 400.0),
            (12_500.0, 20_000.0),
        ] {
            assert_eq!(ceiling(peak), top, "{peak}");
        }
    }

    fn count(at: u64, ready: u64) -> LengthSample {
        LengthSample {
            at,
            ready,
            unacked: 0,
        }
    }

    #[test]
    fn exact_counts_take_over_from_the_samples() {
        let mut live = Live::default();
        let history = QueueHistory {
            lengths: vec![count(5_000, 1), count(10_000, 2), count(15_000, 2)],
            rates: Vec::new(),
        };
        for (at, ready) in [(12_000, 9), (13_000, 8)] {
            live.push(QueuePulse {
                history: history.clone(),
                now: Some(count(at, ready)),
            });
        }
        let shape: Vec<_> = live.lengths().iter().map(|s| (s.at, s.ready)).collect();
        assert_eq!(shape, [(5_000, 1), (12_000, 9), (13_000, 8)]);
    }
}
