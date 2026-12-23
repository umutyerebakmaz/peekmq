//! Two charts of the selected queue: how many messages it holds, and how fast
//! they come and go. Counts and rates have different units, so they never
//! share an axis.
//!
//! The live range reads the queue every second and slides over time. It shows
//! each moment a little late, once the reading after it is in, so the line
//! always runs between two real values and never ahead of them. The longer
//! ranges are drawn from the broker's history at every refresh.

use std::collections::VecDeque;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    plot::{
        Curve, Grid, IntoPlot, Plot, TooltipState,
        shape::Area,
        tooltip::{CrossLine, Dot, Tooltip},
    },
    v_flex,
};
use gpui_kit::*;
use peekmq_core::{
    ConnectionProfile, LengthSample, QueueHistory, QueueKey, QueuePulse, RateSample,
};

use super::PeekMq;
use super::detail_panel::section_title;
use crate::settings::ChartRange;
use crate::{format, runtime};
use rust_i18n::t;

const PLOT_HEIGHT: f32 = 68.;

/// How late the live charts are, in milliseconds: long enough for the next
/// value to have arrived. Exact counts come every second. The broker's own
/// samples come every five, are read up to a second later, and its clock is
/// only known to about a second.
const COUNTS_DELAY: u64 = 2_000;
const SAMPLES_DELAY: u64 = 7_500;

/// Time between two frames. A minute spans about 400 pixels, so the chart
/// moves less than half a pixel in this time: more frames would look the same.
const FRAME: Duration = Duration::from_millis(66);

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
            cx.background_executor().timer(FRAME).await;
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
        for (top, goal) in self.tops.iter_mut().zip([lengths.top(), rates.top()]) {
            *top = match live && *top > 0.0 {
                true => approach(*top, goal),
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
                    top: self.tops[0],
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
                    top: self.tops[1],
                    display: format::rate,
                },
                cx,
            ))
    }
}

/// One moment: a value per line of the chart.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Moment<const N: usize> {
    at: u64,
    values: [f64; N],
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

/// The moments a chart shows and the stretch of time it spans. All times are
/// in milliseconds on one clock.
struct Series<const N: usize> {
    moments: Vec<Moment<N>>,
    start: u64,
    end: u64,
    now: u64,
}

impl<const N: usize> Series<N> {
    /// Keeps what lies in the last `span` before `end`, and one moment beyond
    /// each edge so that the lines run off the chart.
    fn new(mut moments: Vec<Moment<N>>, span: u64, end: u64, now: u64) -> Self {
        let start = end.saturating_sub(span);
        let first = moments.partition_point(|m| m.at <= start).saturating_sub(1);
        let last = (moments.partition_point(|m| m.at < end) + 1).min(moments.len());
        moments.truncate(last);
        moments.drain(..first.min(last));
        Self {
            moments,
            start,
            end,
            now,
        }
    }

    fn top(&self) -> f64 {
        ceiling(
            self.moments
                .iter()
                .flat_map(|m| m.values)
                .fold(0.0, f64::max),
        )
    }

    /// Where `at` lies across a plot of this width; outside it for a moment
    /// beyond an edge.
    fn x(&self, at: u64, width: f32) -> f32 {
        let span = (self.end - self.start).max(1) as f64;
        ((at as f64 - self.start as f64) / span) as f32 * width
    }

    /// The visible moment nearest to `x`.
    fn nearest(&self, x: f32, width: f32) -> Option<usize> {
        self.moments
            .iter()
            .enumerate()
            .filter(|(_, m)| (self.start..=self.end).contains(&m.at))
            .min_by(|(_, a), (_, b)| {
                let off = |m: &Moment<N>| (self.x(m.at, width) - x).abs();
                off(a).total_cmp(&off(b))
            })
            .map(|(ix, _)| ix)
    }
}

/// An area chart over real time instead of evenly spaced points.
#[derive(IntoPlot)]
struct LivePlot<const N: usize> {
    id: &'static str,
    title: SharedString,
    lines: [(SharedString, Hsla); N],
    series: Series<N>,
    top: f64,
    display: fn(f64) -> String,
}

impl<const N: usize> LivePlot<N> {
    fn y(&self, value: f64, height: f32) -> f32 {
        // One pixel stays free above, for the line at the very top.
        height - (value / self.top.max(1.0)) as f32 * (height - 1.0)
    }
}

impl<const N: usize> Plot for LivePlot<N> {
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        Grid::new()
            .y([px(1.), px(height / 2.), px(height)])
            .stroke(cx.theme().border)
            .dash_array(&[px(4.), px(2.)])
            .paint(&bounds, window);

        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for (ix, (_, color)) in self.lines.iter().enumerate() {
                let points: Vec<(f32, f32)> = self
                    .series
                    .moments
                    .iter()
                    .map(|m| (self.series.x(m.at, width), self.y(m.values[ix], height)))
                    .collect();
                Area::new()
                    .data(points)
                    .x(|p| Some(p.0))
                    .y0(height)
                    .y1(|p| Some(p.1))
                    .stroke(*color)
                    .fill(linear_gradient(
                        180.,
                        linear_color_stop(color.opacity(0.16), 0.),
                        linear_color_stop(color.opacity(0.), 1.),
                    ))
                    .curve(Curve::Linear)
                    .paint(&bounds, window);
            }
        });
    }

    fn id(&self) -> Option<ElementId> {
        Some(self.id.into())
    }

    fn accessibility_label(&self) -> Option<SharedString> {
        Some(self.title.clone())
    }

    fn tooltip_state(
        &self,
        position: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _: &App,
    ) -> Option<TooltipState> {
        let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        let ix = self.series.nearest(position.x.as_f32(), width)?;
        let moment = &self.series.moments[ix];
        let x = px(self.series.x(moment.at, width));
        let dots = moment
            .values
            .iter()
            .map(|v| point(x, px(self.y(*v, height))))
            .collect();
        Some(TooltipState::new(ix, point(x, position.y), dots))
    }

    fn tooltip(
        &self,
        state: &TooltipState,
        cursor: Point<Pixels>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        cx: &mut App,
    ) -> Option<AnyElement> {
        let moment = self.series.moments.get(state.index)?;
        let ring = cx.theme().background;
        let mut tooltip = Tooltip::new(cursor, bounds.size)
            .gap(px(8.))
            .cross_line(CrossLine::new(state.cross_line).height(bounds.size.height.as_f32()))
            .dots(state.dots.iter().zip(&self.lines).map(|(p, (_, color))| {
                Dot::new(*p)
                    .size(px(8.))
                    .halo(px(20.))
                    .stroke(ring)
                    .fill(*color)
            }))
            .title(ago(self.series.now.saturating_sub(moment.at) / 1000));
        for ((name, color), value) in self.lines.iter().zip(moment.values) {
            tooltip = tooltip.row(*color, name.clone(), (self.display)(value));
        }
        Some(tooltip.into_any_element())
    }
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
    let top = (plot.display)(plot.series.top());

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

/// One frame of the axis easing to a new top.
fn approach(top: f64, goal: f64) -> f64 {
    let next = top + (goal - top) * 0.3;
    match (goal - next).abs() < goal * 0.005 {
        true => goal,
        false => next,
    }
}

/// `Now`, `0:35 ago`, `4:05 ago`.
fn ago(secs: u64) -> String {
    if secs == 0 {
        return t!("chart.now").into();
    }
    let time = format!("{}:{:02}", secs / 60, secs % 60);
    t!("chart.ago", time = time).into()
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    // Not a glob: `gpui_kit::*` would bring in GPUI's own `test` attribute.
    use super::{Live, Moment, Series, approach, ceiling};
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

    #[test]
    fn the_axis_settles_on_its_top() {
        let mut top = 1_000.0;
        for _ in 0..40 {
            top = approach(top, 20.0);
        }
        assert_eq!(top, 20.0);
    }

    fn moments(times: &[u64]) -> Vec<Moment<1>> {
        times
            .iter()
            .map(|&at| Moment { at, values: [1.0] })
            .collect()
    }

    #[test]
    fn lines_run_off_both_edges() {
        let all = moments(&[0, 5, 10, 15, 20, 25, 30]);
        let series = Series::new(all, 10, 22, 22);
        let kept: Vec<u64> = series.moments.iter().map(|m| m.at).collect();
        assert_eq!(kept, [10, 15, 20, 25]);
        assert!(series.x(10, 100.0) < 0.0 && series.x(25, 100.0) > 100.0);
        // Hovering an edge picks a moment that can be seen.
        assert_eq!(series.nearest(0.0, 100.0), Some(1));
        assert_eq!(series.nearest(100.0, 100.0), Some(2));
    }

    #[test]
    fn a_series_without_moments_is_empty() {
        let series = Series::new(moments(&[]), 10, 22, 22);
        assert!(series.moments.is_empty());
        assert_eq!(series.nearest(5.0, 100.0), None);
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
