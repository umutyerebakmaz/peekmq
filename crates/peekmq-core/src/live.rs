//! Following one queue as closely as the broker allows.
//!
//! RabbitMQ gathers its statistics every five seconds (its
//! `collect_statistics_interval`), so rates and the counts of quorum queues
//! and streams cannot be fresher than that, however often they are read. The
//! counts of a classic queue can: with `disable_stats` and
//! `enable_queue_totals` the Management API answers from the queue itself.
//! Unlike a passive declare over AMQP, that does not count as using the queue,
//! so a queue with `x-expires` still expires while it is watched.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Deserialize;

use crate::api::{Api, segment};
use crate::detail::ApiQueueStats;
use crate::queue_history::{self, LengthSample, QueueHistory};
use crate::{ConnectionProfile, CoreError, QueueKey};

/// Time between two readings.
const EVERY: Duration = Duration::from_secs(1);
/// Pause after a failed reading.
const RETRY: Duration = Duration::from_secs(5);
/// History read each time: a minute, and enough before it to draw the line
/// that enters the chart on the left.
const LIVE_HISTORY_SECS: u64 = 75;

/// One reading. Every time in it is on this computer's clock.
#[derive(Clone, Debug, PartialEq)]
pub struct QueuePulse {
    /// The broker's own samples.
    pub history: QueueHistory,
    /// The counts at this very moment, for queues that can tell.
    pub now: Option<LengthSample>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiTotals {
    #[serde(rename = "type")]
    kind: String,
    messages_ready: Option<u64>,
    messages_unacknowledged: Option<u64>,
    /// Only in answers with statistics: a broker too old for the query
    /// ignores it, and its counts are the same five second old ones.
    messages_details: Option<serde_json::Value>,
}

impl ApiTotals {
    fn counts(&self, at: u64) -> Option<LengthSample> {
        if self.kind != "classic" || self.messages_details.is_some() {
            return None;
        }
        Some(LengthSample {
            at,
            ready: self.messages_ready?,
            unacked: self.messages_unacknowledged?,
        })
    }
}

/// Reads `key` every second and hands each reading to `on_pulse`, until that
/// returns `false`. A failed reading is skipped and tried again.
pub async fn watch_queue(
    profile: &ConnectionProfile,
    key: &QueueKey,
    mut on_pulse: impl FnMut(QueuePulse) -> bool,
) -> Result<(), CoreError> {
    let api = Api::new(profile)?;
    let base = format!("queues/{}/{}", segment(&key.vhost), segment(&key.name));
    let stats_path = format!("{base}?{}", queue_history::query(LIVE_HISTORY_SECS));
    let totals_path = format!("{base}?disable_stats=true&enable_queue_totals=true");

    // How far the broker's clock is ahead of ours, in milliseconds. Measured
    // once: a new estimate would make the chart jump.
    let mut ahead: Option<i64> = None;
    let mut counts_itself = true;
    loop {
        let started = Instant::now();
        let mut now = None;
        if counts_itself {
            match api.get::<ApiTotals>(&totals_path).await {
                Ok(totals) => {
                    now = totals.counts(unix_ms());
                    counts_itself = now.is_some();
                }
                Err(_) => {
                    tokio::time::sleep(RETRY).await;
                    continue;
                }
            }
        }
        let (stats, date) = match api.get_dated::<ApiQueueStats>(&stats_path).await {
            Ok(answer) => answer,
            Err(_) => {
                tokio::time::sleep(RETRY).await;
                continue;
            }
        };
        let mut history = stats.history();
        let ahead = *ahead.get_or_insert_with(|| clock_ahead(date, &history, unix_ms()));
        history.shift(-ahead);
        if !on_pulse(QueuePulse { history, now }) {
            return Ok(());
        }
        tokio::time::sleep(EVERY.saturating_sub(started.elapsed())).await;
    }
}

/// The broker's clock minus ours. `date` is the answer's `Date` header, cut
/// to whole seconds; without one the newest sample stands in for it.
fn clock_ahead(date: Option<u64>, history: &QueueHistory, now: u64) -> i64 {
    let broker = date
        .map(|d| d + 500)
        .or_else(|| history.rates.last().map(|s| s.at))
        .unwrap_or(now);
    broker as i64 - now as i64
}

fn unix_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn totals(json: serde_json::Value) -> ApiTotals {
        serde_json::from_value(json).unwrap()
    }

    #[test]
    fn only_a_classic_queue_counts_for_itself() {
        let classic =
            totals(json!({"type": "classic", "messages_ready": 7, "messages_unacknowledged": 3}));
        assert_eq!(
            classic.counts(5),
            Some(LengthSample {
                at: 5,
                ready: 7,
                unacked: 3
            })
        );
        let quorum =
            totals(json!({"type": "quorum", "messages_ready": 7, "messages_unacknowledged": 3}));
        assert_eq!(quorum.counts(5), None);
    }

    #[test]
    fn an_old_broker_that_answers_with_statistics_is_not_live() {
        let old = totals(json!({
            "type": "classic", "messages_ready": 7, "messages_unacknowledged": 3,
            "messages_details": {"rate": 0.0}
        }));
        assert_eq!(old.counts(5), None);
    }

    #[test]
    fn the_clock_difference_comes_from_the_date_header() {
        let history = QueueHistory::default();
        assert_eq!(clock_ahead(Some(61_000), &history, 1_500), 60_000);
        assert_eq!(clock_ahead(None, &history, 1_500), 0);
    }
}
