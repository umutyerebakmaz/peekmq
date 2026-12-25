use serde::Deserialize;
use serde_json::{Map, Value};

use crate::api::Api;
use crate::features::{FeatureSource, QueueFeature, queue_features};
use crate::{ConnectionProfile, CoreError};

/// One row of the queue list.
#[derive(Clone, Debug, PartialEq)]
pub struct QueueSummary {
    pub vhost: String,
    pub name: String,
    /// `classic`, `quorum` or `stream`.
    pub kind: String,
    pub state: String,
    pub node: String,
    pub messages: u64,
    pub ready: u64,
    pub unacked: u64,
    /// Waiting in a quorum queue for their delivery time, neither ready nor
    /// unacknowledged (RabbitMQ 4.3 and later).
    pub delayed: u64,
    pub consumers: u64,
    /// Messages published into the queue per second.
    pub publish_rate: f64,
    /// Messages delivered or fetched from the queue per second.
    pub deliver_rate: f64,
    /// `D`, `TTL`, `DLX`, … from the queue's flags and arguments.
    pub features: Vec<QueueFeature>,
}

/// How healthy a queue's reported state is, for the status dot next to it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueHealth {
    /// `running`: serving normally.
    Ok,
    /// `idle` or an empty state: nothing wrong, nothing happening.
    Idle,
    /// `flow`, `minority`: working but throttled or short of quorum members.
    Degraded,
    /// `crashed`, `down`, `stopped`, `terminated` and anything unknown.
    Down,
}

impl QueueHealth {
    pub fn from_state(state: &str) -> Self {
        match state {
            "running" => Self::Ok,
            "idle" | "" => Self::Idle,
            "flow" | "minority" => Self::Degraded,
            _ => Self::Down,
        }
    }
}

impl QueueSummary {
    pub fn health(&self) -> QueueHealth {
        QueueHealth::from_state(&self.state)
    }

    /// Case-insensitive match on the queue name or its vhost. Empty matches all.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim();
        if query.is_empty() {
            return true;
        }
        let query = query.to_lowercase();
        self.name.to_lowercase().contains(&query) || self.vhost.to_lowercase().contains(&query)
    }
}

/// Sums over a set of queues, for group rows and column headers.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Totals {
    pub queues: usize,
    pub messages: u64,
    pub ready: u64,
    pub unacked: u64,
    pub delayed: u64,
    pub consumers: u64,
    pub publish_rate: f64,
    pub deliver_rate: f64,
}

impl<'a> FromIterator<&'a QueueSummary> for Totals {
    fn from_iter<I: IntoIterator<Item = &'a QueueSummary>>(iter: I) -> Self {
        iter.into_iter().fold(Self::default(), |mut t, q| {
            t.queues += 1;
            t.messages += q.messages;
            t.ready += q.ready;
            t.unacked += q.unacked;
            t.delayed += q.delayed;
            t.consumers += q.consumers;
            t.publish_rate += q.publish_rate;
            t.deliver_rate += q.deliver_rate;
            t
        })
    }
}

/// The queues of one vhost.
#[derive(Clone, Debug, PartialEq)]
pub struct VhostGroup {
    pub vhost: String,
    pub queues: Vec<QueueSummary>,
}

impl VhostGroup {
    pub fn totals(&self) -> Totals {
        self.queues.iter().collect()
    }
}

/// Groups queues by vhost, keeping vhosts and queues in name order.
pub fn group_by_vhost(queues: &[QueueSummary]) -> Vec<VhostGroup> {
    let mut sorted: Vec<&QueueSummary> = queues.iter().collect();
    sorted.sort_by(|a, b| a.vhost.cmp(&b.vhost).then_with(|| a.name.cmp(&b.name)));

    let mut groups: Vec<VhostGroup> = Vec::new();
    for q in sorted {
        match groups.last_mut() {
            Some(g) if g.vhost == q.vhost => g.queues.push(q.clone()),
            _ => groups.push(VhostGroup {
                vhost: q.vhost.clone(),
                queues: vec![q.clone()],
            }),
        }
    }
    groups
}

/// How "hot" a value is next to the largest one in its column, from 0 to 1.
///
/// Uses a square root so that a queue with a tenth of the backlog of the
/// worst one is still clearly tinted, not nearly invisible.
pub fn heat(value: f64, max: f64) -> f32 {
    if value <= 0.0 || max <= 0.0 {
        return 0.0;
    }
    (value / max).sqrt().clamp(0.0, 1.0) as f32
}

// ------------------------------------------------------------ http access

/// The fields PeekMQ needs from `GET /api/queues`, nothing more.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiQueue {
    name: String,
    vhost: String,
    #[serde(rename = "type")]
    kind: String,
    state: String,
    node: String,
    messages: u64,
    messages_ready: u64,
    messages_unacknowledged: u64,
    /// Only quorum queues have it.
    messages_delayed: Option<u64>,
    consumers: u64,
    durable: bool,
    auto_delete: bool,
    exclusive: bool,
    arguments: Map<String, Value>,
    /// `null` when no policy applies.
    policy: Option<String>,
    operator_policy: Option<String>,
    message_stats: ApiMessageStats,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiMessageStats {
    publish_details: ApiRate,
    deliver_get_details: ApiRate,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiRate {
    rate: f64,
}

impl From<ApiQueue> for QueueSummary {
    fn from(q: ApiQueue) -> Self {
        let features = queue_features(FeatureSource {
            durable: q.durable,
            auto_delete: q.auto_delete,
            exclusive: q.exclusive,
            arguments: Some(&q.arguments),
            policy: q.policy.as_deref(),
            operator_policy: q.operator_policy.as_deref(),
        });
        Self {
            features,
            vhost: q.vhost,
            name: q.name,
            kind: q.kind,
            state: q.state,
            node: q.node,
            messages: q.messages,
            ready: q.messages_ready,
            unacked: q.messages_unacknowledged,
            delayed: q.messages_delayed.unwrap_or_default(),
            consumers: q.consumers,
            publish_rate: q.message_stats.publish_details.rate,
            deliver_rate: q.message_stats.deliver_get_details.rate,
        }
    }
}

/// Only these columns are requested, which keeps the response small on
/// brokers with thousands of queues.
const QUEUE_COLUMNS: &str = "name,vhost,type,state,node,messages,messages_ready,\
messages_unacknowledged,messages_delayed,consumers,durable,auto_delete,exclusive,arguments,\
policy,operator_policy,\
message_stats.publish_details.rate,\
message_stats.deliver_get_details.rate";

pub(crate) async fn fetch(profile: &ConnectionProfile) -> Result<Vec<QueueSummary>, CoreError> {
    // The column list is plain ASCII (letters, `_`, `.`, `,`): safe unescaped.
    let rows: Vec<ApiQueue> = Api::new(profile)?
        .get(&format!("queues?columns={QUEUE_COLUMNS}"))
        .await?;
    Ok(parse(rows))
}

fn parse(rows: Vec<ApiQueue>) -> Vec<QueueSummary> {
    let mut queues: Vec<QueueSummary> = rows.into_iter().map(QueueSummary::from).collect();
    queues.sort_by(|a, b| a.vhost.cmp(&b.vhost).then_with(|| a.name.cmp(&b.name)));
    queues
}

#[cfg(test)]
mod tests {
    use super::*;

    fn api(json: serde_json::Value) -> Vec<QueueSummary> {
        parse(serde_json::from_value(json).expect("fixture matches the api shape"))
    }

    fn q(vhost: &str, name: &str, messages: u64) -> QueueSummary {
        QueueSummary {
            vhost: vhost.into(),
            name: name.into(),
            kind: "classic".into(),
            state: "running".into(),
            node: "rabbit@a".into(),
            messages,
            ready: messages,
            unacked: 0,
            delayed: 0,
            consumers: 1,
            publish_rate: 1.5,
            deliver_rate: 0.5,
            features: Vec::new(),
        }
    }

    #[test]
    fn delayed_messages_are_counted_where_the_broker_has_them() {
        let rows = api(serde_json::json!([
            { "name": "a", "vhost": "/", "messages": 12, "messages_ready": 5,
              "messages_delayed": 7 },
            { "name": "b", "vhost": "/", "messages_delayed": null },
            { "name": "c", "vhost": "/" }
        ]));
        let delayed: Vec<_> = rows.iter().map(|q| q.delayed).collect();
        assert_eq!(delayed, [7, 0, 0]);
        assert_eq!(rows.iter().collect::<Totals>().delayed, 7);
    }

    #[test]
    fn parses_columns_and_rates_and_sorts() {
        let rows = api(serde_json::json!([
            {
                "name": "orders", "vhost": "/", "type": "quorum", "state": "running",
                "node": "rabbit@a", "messages": 10, "messages_ready": 7,
                "messages_unacknowledged": 3, "consumers": 2,
                "durable": true, "auto_delete": false, "exclusive": false,
                "arguments": {"x-queue-type": "quorum", "x-dead-letter-exchange": "dlx"},
                "message_stats": {
                    "publish_details": {"rate": 4.5},
                    "deliver_get_details": {"rate": 3.0}
                }
            },
            // idle queues have no message_stats at all
            { "name": "emails", "vhost": "/", "type": "classic", "state": "running",
              "messages": 0, "consumers": 0 }
        ]));
        assert_eq!(rows[0].name, "emails");
        assert_eq!((rows[0].publish_rate, rows[0].deliver_rate), (0.0, 0.0));

        let orders = &rows[1];
        assert_eq!((orders.messages, orders.ready, orders.unacked), (10, 7, 3));
        assert_eq!((orders.publish_rate, orders.deliver_rate), (4.5, 3.0));
        assert_eq!(orders.kind, "quorum");
        let labels: Vec<&str> = orders.features.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["D", "DLX", "Args"]);
        assert!(rows[0].features.is_empty());
    }

    #[test]
    fn queue_health_from_state() {
        assert_eq!(QueueHealth::from_state("running"), QueueHealth::Ok);
        assert_eq!(QueueHealth::from_state("idle"), QueueHealth::Idle);
        assert_eq!(QueueHealth::from_state(""), QueueHealth::Idle);
        assert_eq!(QueueHealth::from_state("flow"), QueueHealth::Degraded);
        assert_eq!(QueueHealth::from_state("minority"), QueueHealth::Degraded);
        for s in ["crashed", "down", "stopped", "terminated", "something-new"] {
            assert_eq!(QueueHealth::from_state(s), QueueHealth::Down, "{s}");
        }
    }

    #[test]
    fn groups_by_vhost_in_order_with_totals() {
        let groups = group_by_vhost(&[q("b", "x", 5), q("/", "z", 1), q("/", "a", 2)]);
        let shape: Vec<(&str, Vec<&str>)> = groups
            .iter()
            .map(|g| {
                (
                    g.vhost.as_str(),
                    g.queues.iter().map(|q| q.name.as_str()).collect(),
                )
            })
            .collect();
        assert_eq!(shape, [("/", vec!["a", "z"]), ("b", vec!["x"])]);

        let t = groups[0].totals();
        assert_eq!((t.queues, t.messages, t.consumers), (2, 3, 2));
        assert_eq!(t.publish_rate, 3.0);
    }

    #[test]
    fn search_matches_name_or_vhost_case_insensitively() {
        let queue = q("Billing", "Invoice.Created", 0);
        assert!(queue.matches(""));
        assert!(queue.matches("  invoice "));
        assert!(queue.matches("billing"));
        assert!(!queue.matches("orders"));
    }

    #[test]
    fn heat_is_zero_for_nothing_and_one_for_the_max() {
        assert_eq!(heat(0.0, 100.0), 0.0);
        assert_eq!(heat(5.0, 0.0), 0.0);
        assert_eq!(heat(100.0, 100.0), 1.0);
        assert!((heat(25.0, 100.0) - 0.5).abs() < 1e-6);
    }
}
