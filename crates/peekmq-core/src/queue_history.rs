//! The last minutes of one queue, from the samples the broker itself keeps.
//!
//! Reading them from the broker means a chart is full the moment a queue is
//! selected, instead of filling up while the user waits.

use std::collections::BTreeMap;

use serde::Deserialize;

/// The longest history a queue can be read with, in seconds: the broker keeps
/// ten minutes at [`STEP_SECS`] with its default retention policy.
pub const MAX_QUEUE_HISTORY_SECS: u64 = 600;

/// Seconds between two samples.
const STEP_SECS: u64 = 5;

/// How many messages the queue held at one moment.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LengthSample {
    /// Milliseconds since the Unix epoch, on the broker's clock.
    pub at: u64,
    pub ready: u64,
    pub unacked: u64,
}

/// Messages per second over the step that ends at `at`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RateSample {
    /// Milliseconds since the Unix epoch, on the broker's clock.
    pub at: u64,
    pub publish: f64,
    pub deliver: f64,
    pub ack: f64,
}

/// Oldest first. Empty when the broker keeps no statistics.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct QueueHistory {
    pub lengths: Vec<LengthSample>,
    pub rates: Vec<RateSample>,
}

impl QueueHistory {
    /// Moves every sample in time, to another clock.
    pub(crate) fn shift(&mut self, ms: i64) {
        for s in &mut self.lengths {
            s.at = s.at.saturating_add_signed(ms);
        }
        for s in &mut self.rates {
            s.at = s.at.saturating_add_signed(ms);
        }
    }
}

/// One point of a series; for a rate it is the running total, not the rate.
#[derive(Clone, Copy, Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ApiSample {
    sample: f64,
    timestamp: u64,
}

/// The query that makes the broker add its samples to a queue.
pub(crate) fn query(secs: u64) -> String {
    let secs = secs.min(MAX_QUEUE_HISTORY_SECS);
    // A rate needs the total before it, so one more step of those.
    let rates = secs + STEP_SECS;
    format!(
        "lengths_age={secs}&lengths_incr={STEP_SECS}\
         &msg_rates_age={rates}&msg_rates_incr={STEP_SECS}"
    )
}

/// Lines up several series by time. A series without a sample at some
/// moment gets `None` there.
fn align<const N: usize>(series: [&[ApiSample]; N]) -> BTreeMap<u64, [Option<f64>; N]> {
    let mut rows = BTreeMap::new();
    for (ix, samples) in series.into_iter().enumerate() {
        for s in samples {
            rows.entry(s.timestamp).or_insert([None; N])[ix] = Some(s.sample);
        }
    }
    rows
}

pub(crate) fn lengths(ready: &[ApiSample], unacked: &[ApiSample]) -> Vec<LengthSample> {
    let count = |v: Option<f64>| v.unwrap_or(0.0).max(0.0) as u64;
    align([ready, unacked])
        .into_iter()
        .map(|(at, [ready, unacked])| LengthSample {
            at,
            ready: count(ready),
            unacked: count(unacked),
        })
        .collect()
}

/// Turns running totals into rates.
///
/// A queue that never saw a message has no totals at all; `quiet` (the
/// moments of its length samples) then gives a flat line at zero.
pub(crate) fn rates(
    publish: &[ApiSample],
    deliver: &[ApiSample],
    ack: &[ApiSample],
    quiet: &[LengthSample],
) -> Vec<RateSample> {
    let rows: Vec<(u64, [Option<f64>; 3])> = align([publish, deliver, ack]).into_iter().collect();
    if rows.is_empty() {
        return quiet
            .iter()
            .map(|s| RateSample {
                at: s.at,
                publish: 0.0,
                deliver: 0.0,
                ack: 0.0,
            })
            .collect();
    }
    rows.windows(2)
        .map(|pair| {
            let ((from, before), (at, after)) = (pair[0], pair[1]);
            let secs = (at - from) as f64 / 1000.0;
            // Totals start over when the queue is recreated: not a negative rate.
            let rate = |ix: usize| match (before[ix], after[ix]) {
                (Some(before), Some(after)) => ((after - before) / secs).max(0.0),
                _ => 0.0,
            };
            RateSample {
                at,
                publish: rate(0),
                deliver: rate(1),
                ack: rate(2),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Samples as the broker sends them: newest first, five seconds apart.
    fn samples(oldest_first: &[f64]) -> Vec<ApiSample> {
        let mut out: Vec<ApiSample> = oldest_first
            .iter()
            .enumerate()
            .map(|(ix, &sample)| ApiSample {
                sample,
                timestamp: 1_000_000 + ix as u64 * 5_000,
            })
            .collect();
        out.reverse();
        out
    }

    #[test]
    fn lengths_are_oldest_first() {
        let got = lengths(&samples(&[3.0, 7.0]), &samples(&[0.0, 2.0]));
        assert_eq!(
            got,
            [
                LengthSample {
                    at: 1_000_000,
                    ready: 3,
                    unacked: 0
                },
                LengthSample {
                    at: 1_005_000,
                    ready: 7,
                    unacked: 2
                },
            ]
        );
    }

    #[test]
    fn totals_become_rates() {
        let got = rates(
            &samples(&[100.0, 150.0, 150.0]),
            &samples(&[0.0, 10.0, 35.0]),
            &[],
            &[],
        );
        let shape: Vec<_> = got
            .iter()
            .map(|r| (r.at, r.publish, r.deliver, r.ack))
            .collect();
        assert_eq!(
            shape,
            [(1_005_000, 10.0, 2.0, 0.0), (1_010_000, 0.0, 5.0, 0.0)]
        );
    }

    #[test]
    fn a_counter_that_starts_over_is_not_a_negative_rate() {
        let got = rates(&samples(&[900.0, 0.0, 5.0]), &[], &[], &[]);
        assert_eq!((got[0].publish, got[1].publish), (0.0, 1.0));
    }

    #[test]
    fn a_queue_without_traffic_gets_a_flat_line() {
        let quiet = lengths(&samples(&[0.0, 0.0, 0.0]), &[]);
        let got = rates(&[], &[], &[], &quiet);
        assert_eq!(got.len(), 3);
        assert!(got.iter().all(|r| r.publish == 0.0 && r.ack == 0.0));
    }

    #[test]
    fn no_statistics_means_no_history() {
        assert!(lengths(&[], &[]).is_empty());
        assert!(rates(&[], &[], &[], &[]).is_empty());
    }
}
