//! Two charts of the selected queue's last minutes: how many messages it
//! holds, and how fast they come and go. Counts and rates have different
//! units, so they never share an axis.

use gpui_kit::component::{ActiveTheme as _, chart::AreaChart, h_flex, v_flex};
use gpui_kit::*;
use peekmq_core::{QUEUE_HISTORY_SECS, QueueDetail};

use super::detail_panel::section_title;
use crate::format;
use rust_i18n::t;

const PLOT_HEIGHT: f32 = 68.;

/// Next to the theme's blue. The theme's own chart colors are shades of one
/// blue, too close to tell crossing lines apart; these three stay distinct on
/// both backgrounds, also with a color vision deficiency.
const AMBER: u32 = 0xd97706;
const PINK: u32 = 0xdb2777;

/// One moment: a value per series, in the order of the chart's series.
struct Moment<const N: usize> {
    at: u64,
    values: [f64; N],
}

struct Chart<const N: usize> {
    id: &'static str,
    title: String,
    series: [(String, Hsla); N],
    moments: Vec<Moment<N>>,
    display: fn(f64) -> String,
}

/// Nothing when the broker keeps no statistics.
pub(super) fn queue_charts(d: &QueueDetail, cx: &App) -> Option<AnyElement> {
    let history = &d.history;
    if history.lengths.len() < 2 && history.rates.len() < 2 {
        return None;
    }
    let blue = cx.theme().chart_2;
    let (amber, pink): (Hsla, Hsla) = (rgb(AMBER).into(), rgb(PINK).into());

    let lengths = Chart {
        id: "queue-lengths-chart",
        title: t!("chart.queue_messages").into(),
        series: [
            (t!("metric.ready").into(), blue),
            (t!("metric.unacked").into(), amber),
        ],
        moments: history
            .lengths
            .iter()
            .map(|s| Moment {
                at: s.at,
                values: [s.ready as f64, s.unacked as f64],
            })
            .collect(),
        display: |v| format::count(v as u64),
    };
    let rates = Chart {
        id: "queue-rates-chart",
        title: t!("chart.queue_rates").into(),
        series: [
            (t!("detail.publish_rate").into(), blue),
            (t!("detail.deliver_rate").into(), amber),
            (t!("detail.ack_rate").into(), pink),
        ],
        moments: history
            .rates
            .iter()
            .map(|s| Moment {
                at: s.at,
                values: [s.publish, s.deliver, s.ack],
            })
            .collect(),
        display: format::rate,
    };

    Some(
        v_flex()
            .gap_2()
            .child(section_title(
                &t!("detail.section.history", minutes = QUEUE_HISTORY_SECS / 60),
                cx,
            ))
            .child(card(lengths, d, cx))
            .child(card(rates, d, cx))
            .into_any_element(),
    )
}

fn card<const N: usize>(chart: Chart<N>, d: &QueueDetail, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    let peak = chart
        .moments
        .iter()
        .flat_map(|m| m.values)
        .fold(0.0, f64::max);
    let top = ceiling(peak);
    let last = chart.moments.last().map_or(0, |m| m.at);
    let display = chart.display;

    let legend = h_flex()
        .min_w_0()
        .flex_wrap()
        .gap_x_3()
        .children(chart.series.iter().map(|(name, color)| {
            h_flex()
                .gap_1p5()
                .items_center()
                .child(div().size(px(7.)).rounded_full().bg(*color))
                .child(name.clone())
        }));

    let mut plot = AreaChart::new(chart.moments)
        .id(chart.id)
        .accessibility_label(chart.title)
        .appear_key((d.key.vhost.clone(), d.key.name.clone()))
        .x(|m: &Moment<N>| m.at.to_string())
        .y_domain(0.0, top)
        .y_padding(1., 0.)
        .y_tick_count(3)
        .x_axis(false)
        .tooltip_title(move |m| ago(last.saturating_sub(m.at) / 1000).into())
        .tooltip_value(move |_, _, value| display(value).into());
    for (ix, (name, color)) in chart.series.into_iter().enumerate() {
        plot = plot
            .y(move |m: &Moment<N>| m.values[ix])
            .name(name)
            .stroke(color)
            .fill(linear_gradient(
                180.,
                linear_color_stop(color.opacity(0.16), 0.),
                linear_color_stop(color.opacity(0.), 1.),
            ))
            .linear();
    }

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
                // The value of the top grid line.
                .child(div().flex_none().child(display(top))),
        )
        .child(div().h(px(PLOT_HEIGHT)).child(plot))
}

/// The top of the axis: the next round number, so that the scale does not
/// change with every refresh.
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

/// `Now`, `0:35 ago`, `4:05 ago`.
fn ago(secs: u64) -> String {
    if secs == 0 {
        return t!("chart.now").into();
    }
    let time = format!("{}:{:02}", secs / 60, secs % 60);
    t!("chart.ago", time = time).into()
}

#[cfg(test)]
mod tests {
    // Not a glob: `gpui_kit::*` would bring in GPUI's own `test` attribute.
    use super::ceiling;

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
}
