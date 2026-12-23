//! An area chart over real time, shared by the queue charts and the metric
//! cards.
//!
//! A live chart shows each moment a little late, once the reading after it is
//! in, so the line always runs between two real values and never ahead of
//! them.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use gpui_kit::component::{
    ActiveTheme as _,
    plot::{
        Curve, Grid, IntoPlot, Plot, TooltipState,
        shape::Area,
        tooltip::{CrossLine, Dot, Tooltip},
    },
};
use gpui_kit::*;
use rust_i18n::t;

/// How late a live chart draws the broker's samples, in milliseconds: long
/// enough for the next one to have arrived. They come every five seconds and
/// are read up to two seconds later, and the broker's clock is only known to
/// about a second.
pub const SAMPLES_DELAY: u64 = 8_500;

/// Time between two frames, in milliseconds. A minute spans about 400 pixels, so the chart
/// moves less than half a pixel in this time: more frames would look the same.
const FRAME: u64 = 66;

/// The wait until the next frame. Frames follow the clock, so that several
/// charts redraw together and not one after the other.
pub fn next_frame() -> Duration {
    Duration::from_millis(FRAME - unix_ms() % FRAME)
}

/// One moment: a value per line of the chart.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moment<const N: usize> {
    pub at: u64,
    pub values: [f64; N],
}

/// The moments a chart shows and the stretch of time it spans. All times are
/// in milliseconds on one clock.
pub struct Series<const N: usize> {
    pub moments: Vec<Moment<N>>,
    start: u64,
    end: u64,
    now: u64,
}

impl<const N: usize> Series<N> {
    /// Keeps what lies in the last `span` before `end`, and one moment beyond
    /// each edge so that the lines run off the chart.
    pub fn new(mut moments: Vec<Moment<N>>, span: u64, end: u64, now: u64) -> Self {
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

    pub fn peak(&self) -> f64 {
        self.moments
            .iter()
            .flat_map(|m| m.values)
            .fold(0.0, f64::max)
    }

    pub fn low(&self) -> f64 {
        self.moments
            .iter()
            .flat_map(|m| m.values)
            .reduce(f64::min)
            .unwrap_or(0.0)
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
pub struct LivePlot<const N: usize> {
    pub id: &'static str,
    pub title: SharedString,
    pub lines: [(SharedString, Hsla); N],
    pub series: Series<N>,
    /// The values at the bottom and the top edge.
    pub axis: (f64, f64),
    pub grid: bool,
    pub display: fn(f64) -> String,
}

impl<const N: usize> LivePlot<N> {
    fn y(&self, value: f64, height: f32) -> f32 {
        // One pixel stays free above, for the line at the very top.
        let (low, high) = self.axis;
        let share = match high > low {
            true => ((value - low) / (high - low)) as f32,
            false => 0.0,
        };
        height - share * (height - 1.0)
    }
}

impl<const N: usize> Plot for LivePlot<N> {
    fn paint(&mut self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let (width, height) = (bounds.size.width.as_f32(), bounds.size.height.as_f32());
        if self.grid {
            Grid::new()
                .y([px(1.), px(height / 2.), px(height)])
                .stroke(cx.theme().border)
                .dash_array(&[px(4.), px(2.)])
                .paint(&bounds, window);
        }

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

/// One frame of an axis easing to a new edge; `span` is how much it covers.
pub fn approach(from: f64, goal: f64, span: f64) -> f64 {
    let next = from + (goal - from) * 0.3;
    match (goal - next).abs() < span * 0.005 {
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

pub fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    // Not a glob: `gpui_kit::*` would bring in GPUI's own `test` attribute.
    use super::{Moment, Series, approach};

    #[test]
    fn the_axis_settles_on_its_top() {
        let mut top = 1_000.0;
        for _ in 0..40 {
            top = approach(top, 20.0, 20.0);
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
}
