//! Everything the queue detail panel shows: one queue, its consumers and bindings.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::api::{Api, segment};
use crate::features::{FeatureSource, QueueFeature, queue_features};
use crate::queue_history::{self, ApiSample, QueueHistory};
use crate::{ConnectionProfile, CoreError};

/// Identifies one queue.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct QueueKey {
    pub vhost: String,
    pub name: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct QueueDetail {
    pub key: QueueKey,
    pub kind: String,
    pub state: String,
    pub node: String,
    pub features: Vec<QueueFeature>,
    /// `(name, value)` of every argument, sorted by name.
    pub arguments: Vec<(String, String)>,
    pub policy: Option<String>,
    /// The policy keys in effect, `(key, value)`.
    pub effective_policy: Vec<(String, String)>,
    pub messages: u64,
    pub ready: u64,
    pub unacked: u64,
    /// Waiting for their delivery time (quorum queues, RabbitMQ 4.3 and
    /// later).
    pub delayed: u64,
    /// When the next of them becomes ready, in Unix milliseconds.
    pub next_delayed_at: Option<u64>,
    pub message_bytes: u64,
    pub memory: u64,
    pub publish_rate: f64,
    pub deliver_rate: f64,
    pub ack_rate: f64,
    pub redeliver_rate: f64,
    /// The last minutes, for the charts.
    pub history: QueueHistory,
    pub idle_since: Option<String>,
    /// Quorum queues and streams: the leader and the replicas.
    pub leader: Option<String>,
    pub members: Vec<String>,
    pub consumers: Vec<ConsumerInfo>,
    pub bindings: Vec<BindingInfo>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConsumerInfo {
    pub tag: String,
    pub channel: String,
    pub peer: String,
    pub ack_required: bool,
    pub prefetch: u64,
    pub active: bool,
    pub exclusive: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BindingInfo {
    /// Empty for the default exchange binding every queue has.
    pub source: String,
    pub routing_key: String,
    pub arguments: String,
    /// Identifies the binding when deleting it (`routing_key` plus an
    /// arguments hash), as the broker reports it.
    pub properties_key: String,
}

impl BindingInfo {
    pub fn is_default_exchange(&self) -> bool {
        self.source.is_empty()
    }
}

// ------------------------------------------------------------ api shapes

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiQueueDetail {
    name: String,
    vhost: String,
    #[serde(rename = "type")]
    kind: String,
    state: String,
    node: String,
    durable: bool,
    auto_delete: bool,
    exclusive: bool,
    arguments: Map<String, Value>,
    policy: Option<String>,
    operator_policy: Option<String>,
    effective_policy_definition: Map<String, Value>,
    messages: u64,
    messages_ready: u64,
    messages_unacknowledged: u64,
    messages_delayed: Option<u64>,
    next_delayed_at: Option<u64>,
    message_bytes: u64,
    memory: u64,
    idle_since: Option<String>,
    leader: Option<String>,
    members: Option<Vec<String>>,
    #[serde(flatten)]
    stats: ApiQueueStats,
    consumer_details: Vec<ApiConsumer>,
}

/// The part of a queue that changes with every sample.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(crate) struct ApiQueueStats {
    messages_ready_details: ApiRate,
    messages_unacknowledged_details: ApiRate,
    message_stats: ApiStats,
}

impl ApiQueueStats {
    pub(crate) fn history(&self) -> QueueHistory {
        let lengths = queue_history::lengths(
            &self.messages_ready_details.samples,
            &self.messages_unacknowledged_details.samples,
        );
        let stats = &self.message_stats;
        let rates = queue_history::rates(
            &stats.publish_details.samples,
            &stats.deliver_get_details.samples,
            &stats.ack_details.samples,
            &lengths,
        );
        QueueHistory { lengths, rates }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiStats {
    publish_details: ApiRate,
    deliver_get_details: ApiRate,
    ack_details: ApiRate,
    redeliver_details: ApiRate,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiRate {
    rate: f64,
    samples: Vec<ApiSample>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiConsumer {
    consumer_tag: String,
    channel_details: ApiChannelRef,
    ack_required: bool,
    prefetch_count: u64,
    active: bool,
    exclusive: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiChannelRef {
    name: String,
    peer_host: String,
    peer_port: Option<u64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiBinding {
    source: String,
    routing_key: String,
    arguments: Map<String, Value>,
    properties_key: String,
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn pairs(map: &Map<String, Value>) -> Vec<(String, String)> {
    let mut pairs: Vec<(String, String)> = map.iter().map(|(k, v)| (k.clone(), show(v))).collect();
    pairs.sort();
    pairs
}

fn build(q: ApiQueueDetail, bindings: Vec<ApiBinding>) -> QueueDetail {
    let features = queue_features(FeatureSource {
        durable: q.durable,
        auto_delete: q.auto_delete,
        exclusive: q.exclusive,
        arguments: Some(&q.arguments),
        policy: q.policy.as_deref(),
        operator_policy: q.operator_policy.as_deref(),
    });
    let consumers = q
        .consumer_details
        .into_iter()
        .map(|c| ConsumerInfo {
            tag: c.consumer_tag,
            peer: match c.channel_details.peer_port {
                Some(port) if !c.channel_details.peer_host.is_empty() => {
                    format!("{}:{port}", c.channel_details.peer_host)
                }
                _ => c.channel_details.peer_host,
            },
            channel: c.channel_details.name,
            ack_required: c.ack_required,
            prefetch: c.prefetch_count,
            active: c.active,
            exclusive: c.exclusive,
        })
        .collect();
    let mut bindings: Vec<BindingInfo> = bindings
        .into_iter()
        .map(|b| BindingInfo {
            source: b.source,
            routing_key: b.routing_key,
            properties_key: b.properties_key,
            arguments: if b.arguments.is_empty() {
                String::new()
            } else {
                Value::Object(b.arguments).to_string()
            },
        })
        .collect();
    // The default exchange binding first, then by exchange and key.
    bindings.sort_by(|a, b| {
        (!a.is_default_exchange(), &a.source, &a.routing_key).cmp(&(
            !b.is_default_exchange(),
            &b.source,
            &b.routing_key,
        ))
    });

    let history = q.stats.history();
    let stats = q.stats.message_stats;

    QueueDetail {
        key: QueueKey {
            vhost: q.vhost,
            name: q.name,
        },
        kind: q.kind,
        state: q.state,
        node: q.node,
        features,
        arguments: pairs(&q.arguments),
        policy: q.policy.filter(|p| !p.is_empty()),
        effective_policy: pairs(&q.effective_policy_definition),
        messages: q.messages,
        ready: q.messages_ready,
        unacked: q.messages_unacknowledged,
        delayed: q.messages_delayed.unwrap_or_default(),
        next_delayed_at: q.next_delayed_at,
        message_bytes: q.message_bytes,
        memory: q.memory,
        publish_rate: stats.publish_details.rate,
        deliver_rate: stats.deliver_get_details.rate,
        ack_rate: stats.ack_details.rate,
        redeliver_rate: stats.redeliver_details.rate,
        history,
        idle_since: q.idle_since,
        leader: q.leader,
        members: q.members.unwrap_or_default(),
        consumers,
        bindings,
    }
}

/// Reads one queue with its consumers, its bindings and the last
/// `history_secs` seconds of its history.
pub async fn load_queue_detail(
    profile: &ConnectionProfile,
    key: &QueueKey,
    history_secs: u64,
) -> Result<QueueDetail, CoreError> {
    let api = Api::new(profile)?;
    let base = format!("queues/{}/{}", segment(&key.vhost), segment(&key.name));
    let bindings_path = format!("{base}/bindings");
    let queue_path = format!("{base}?{}", queue_history::query(history_secs));
    let (queue, bindings) = futures_join(
        api.get::<ApiQueueDetail>(&queue_path),
        api.get::<Vec<ApiBinding>>(&bindings_path),
    )
    .await;
    Ok(build(queue?, bindings?))
}

/// Runs two futures concurrently without pulling in a runtime-specific join.
async fn futures_join<A, B>(a: A, b: B) -> (A::Output, B::Output)
where
    A: std::future::Future,
    B: std::future::Future,
{
    let mut a = std::pin::pin!(a);
    let mut b = std::pin::pin!(b);
    let mut out_a = None;
    let mut out_b = None;
    std::future::poll_fn(|cx| {
        if out_a.is_none()
            && let std::task::Poll::Ready(v) = a.as_mut().poll(cx)
        {
            out_a = Some(v);
        }
        if out_b.is_none()
            && let std::task::Poll::Ready(v) = b.as_mut().poll(cx)
        {
            out_b = Some(v);
        }
        if out_a.is_some() && out_b.is_some() {
            std::task::Poll::Ready(())
        } else {
            std::task::Poll::Pending
        }
    })
    .await;
    (out_a.unwrap(), out_b.unwrap())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_detail_with_consumers_and_sorted_bindings() {
        let queue: ApiQueueDetail = serde_json::from_value(json!({
            "name": "orders", "vhost": "/", "type": "quorum", "state": "running",
            "node": "rabbit@a", "durable": true,
            "arguments": {"x-queue-type": "quorum", "x-delivery-limit": 20},
            "policy": "", "effective_policy_definition": {"max-length": 1000},
            "messages": 10, "messages_ready": 7, "messages_unacknowledged": 3,
            "leader": "rabbit@a", "members": ["rabbit@a", "rabbit@b"],
            "message_stats": {"ack_details": {"rate": 2.5}},
            "consumer_details": [{
                "consumer_tag": "amq.ctag-1", "ack_required": true, "prefetch_count": 10,
                "active": true,
                "channel_details": {"name": "10.0.0.5:5000 -> 10.0.0.1:5672 (1)",
                                    "peer_host": "10.0.0.5", "peer_port": 5000}
            }]
        }))
        .unwrap();
        let bindings: Vec<ApiBinding> = serde_json::from_value(json!([
            {"source": "orders.x", "routing_key": "b", "arguments": {}},
            {"source": "", "routing_key": "orders", "arguments": {}},
            {"source": "orders.x", "routing_key": "a", "arguments": {"x-match": "all"}}
        ]))
        .unwrap();

        let d = build(queue, bindings);
        assert_eq!(d.key.name, "orders");
        assert_eq!(d.policy, None, "an empty policy name means no policy");
        assert_eq!(
            d.effective_policy,
            [("max-length".to_string(), "1000".to_string())]
        );
        assert_eq!(d.arguments[0], ("x-delivery-limit".into(), "20".into()));
        assert_eq!(d.ack_rate, 2.5);
        assert_eq!(d.members, ["rabbit@a", "rabbit@b"]);

        let c = &d.consumers[0];
        assert_eq!(
            (c.tag.as_str(), c.peer.as_str(), c.prefetch),
            ("amq.ctag-1", "10.0.0.5:5000", 10)
        );

        let keys: Vec<(&str, &str)> = d
            .bindings
            .iter()
            .map(|b| (b.source.as_str(), b.routing_key.as_str()))
            .collect();
        assert_eq!(keys, [("", "orders"), ("orders.x", "a"), ("orders.x", "b")]);
        assert_eq!(d.bindings[1].arguments, r#"{"x-match":"all"}"#);
    }
}
