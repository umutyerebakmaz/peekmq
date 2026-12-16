//! Replicas of quorum queues and streams: who leads, which members are
//! online and how far each is behind, plus a stream's segments and the
//! offsets of its stream-protocol consumers.

use serde::Deserialize;

use crate::api::{Api, segment};
use crate::{ConnectionProfile, CoreError, QueueKey};

/// One member of a quorum queue or stream.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Replica {
    pub node: String,
    pub leader: bool,
    pub online: bool,
    /// Quorum queues only, from the Raft status: `leader`, `follower`, …
    pub raft_state: Option<String>,
    /// `voter`, `promotable` or `non_voter`.
    pub membership: Option<String>,
    pub commit_index: Option<i64>,
    pub last_applied: Option<i64>,
    pub term: Option<i64>,
    /// Log entries this member has yet to apply compared with the leader's
    /// commit index; `None` when unknown.
    pub lag: Option<u64>,
    /// Streams only: readers (consumers) attached on this node.
    pub readers: Option<u64>,
}

/// A consumer that reads a stream over the stream protocol (port 5552).
/// AMQP consumers of a stream are under the queue's consumers instead.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamConsumer {
    pub connection: String,
    pub subscription_id: u64,
    pub offset: u64,
    /// How far the consumer is behind the end of the stream.
    pub offset_lag: u64,
    pub credits: u64,
    pub consumed: u64,
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamPublisher {
    pub connection: String,
    pub publisher_id: u64,
    pub reference: String,
    pub published: u64,
    pub confirmed: u64,
    pub errored: u64,
}

/// What a stream has on top of its replicas.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StreamInfo {
    pub segments: u64,
    /// Milliseconds since the epoch of the first message kept; `None` when
    /// the stream is empty.
    pub first_timestamp: Option<u64>,
    /// `None` when the `rabbitmq_stream_management` plugin is off.
    pub consumers: Option<Vec<StreamConsumer>>,
    pub publishers: Option<Vec<StreamPublisher>>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct QueueReplicas {
    /// Sorted by node, the leader first.
    pub replicas: Vec<Replica>,
    /// `None` for quorum queues.
    pub stream: Option<StreamInfo>,
}

impl QueueReplicas {
    pub fn online(&self) -> usize {
        self.replicas.iter().filter(|r| r.online).count()
    }

    /// A quorum queue or stream needs a majority of its members to accept
    /// writes.
    pub fn has_quorum(&self) -> bool {
        self.online() * 2 > self.replicas.len()
    }
}

// ------------------------------------------------------------ api shapes

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiQueue {
    #[serde(rename = "type")]
    kind: String,
    leader: Option<String>,
    members: Vec<String>,
    online: Vec<String>,
    segments: Option<u64>,
    first_timestamp: Option<u64>,
    readers: Option<std::collections::BTreeMap<String, u64>>,
}

/// One row of `GET /api/queues/quorum/{vhost}/{name}/status`. The keys are
/// the same as `rabbitmq-queues quorum_status` prints.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiRaftMember {
    #[serde(rename = "Node Name")]
    node: String,
    #[serde(rename = "Raft State")]
    raft_state: String,
    #[serde(rename = "Membership")]
    membership: Option<String>,
    #[serde(rename = "Commit Index")]
    commit_index: Option<i64>,
    #[serde(rename = "Last Applied")]
    last_applied: Option<i64>,
    #[serde(rename = "Term")]
    term: Option<i64>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiConnectionDetails {
    name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiQueueRef {
    name: String,
    vhost: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiStreamConsumer {
    connection_details: ApiConnectionDetails,
    queue: ApiQueueRef,
    subscription_id: u64,
    offset: u64,
    offset_lag: u64,
    credits: u64,
    messages_consumed: u64,
    active: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiStreamPublisher {
    connection_details: ApiConnectionDetails,
    queue: ApiQueueRef,
    publisher_id: u64,
    reference: String,
    messages_published: u64,
    messages_confirmed: u64,
    messages_errored: u64,
}

fn build(
    key: &QueueKey,
    queue: ApiQueue,
    raft: Vec<ApiRaftMember>,
    consumers: Option<Vec<ApiStreamConsumer>>,
    publishers: Option<Vec<ApiStreamPublisher>>,
) -> QueueReplicas {
    let leader_commit = raft
        .iter()
        .find(|m| m.raft_state == "leader")
        .and_then(|m| m.commit_index);
    let mut nodes = queue.members.clone();
    // A Raft member the queue record does not list yet still counts.
    for member in &raft {
        if !nodes.contains(&member.node) {
            nodes.push(member.node.clone());
        }
    }
    let mut replicas: Vec<Replica> = nodes
        .into_iter()
        .map(|node| {
            let status = raft.iter().find(|m| m.node == node);
            Replica {
                leader: queue.leader.as_deref() == Some(node.as_str()),
                online: queue.online.contains(&node),
                raft_state: status.map(|m| m.raft_state.clone()),
                membership: status.and_then(|m| m.membership.clone()),
                commit_index: status.and_then(|m| m.commit_index),
                last_applied: status.and_then(|m| m.last_applied),
                term: status.and_then(|m| m.term),
                lag: match (leader_commit, status.and_then(|m| m.last_applied)) {
                    (Some(commit), Some(applied)) => {
                        Some(commit.saturating_sub(applied).max(0) as u64)
                    }
                    _ => None,
                },
                readers: queue
                    .readers
                    .as_ref()
                    .map(|r| r.get(&node).copied().unwrap_or(0)),
                node,
            }
        })
        .collect();
    replicas.sort_by(|a, b| b.leader.cmp(&a.leader).then(a.node.cmp(&b.node)));

    let ours = |q: &ApiQueueRef| q.vhost == key.vhost && q.name == key.name;
    let stream = (queue.kind == "stream").then(|| StreamInfo {
        segments: queue.segments.unwrap_or(0),
        first_timestamp: queue.first_timestamp.filter(|t| *t > 0),
        consumers: consumers.map(|list| {
            list.into_iter()
                .filter(|c| ours(&c.queue))
                .map(|c| StreamConsumer {
                    connection: c.connection_details.name,
                    subscription_id: c.subscription_id,
                    offset: c.offset,
                    offset_lag: c.offset_lag,
                    credits: c.credits,
                    consumed: c.messages_consumed,
                    active: c.active.unwrap_or(true),
                })
                .collect()
        }),
        publishers: publishers.map(|list| {
            list.into_iter()
                .filter(|p| ours(&p.queue))
                .map(|p| StreamPublisher {
                    connection: p.connection_details.name,
                    publisher_id: p.publisher_id,
                    reference: p.reference,
                    published: p.messages_published,
                    confirmed: p.messages_confirmed,
                    errored: p.messages_errored,
                })
                .collect()
        }),
    });
    QueueReplicas { replicas, stream }
}

/// Reads the replicas of a quorum queue or stream. Classic queues have none.
pub async fn load_replicas(
    profile: &ConnectionProfile,
    key: &QueueKey,
) -> Result<QueueReplicas, CoreError> {
    let api = Api::new(profile)?;
    let (vhost, name) = (segment(&key.vhost), segment(&key.name));
    let queue: ApiQueue = api
        .get_optional(&format!(
            "queues/{vhost}/{name}?columns=type,leader,members,online,segments,first_timestamp,readers"
        ))
        .await?
        .ok_or_else(|| CoreError::QueueMissing(key.clone()))?;
    let (raft, consumers, publishers) = match queue.kind.as_str() {
        // Brokers before 3.13 have no status endpoint; the members still show.
        "quorum" => (
            api.get_optional::<Vec<ApiRaftMember>>(&format!("queues/quorum/{vhost}/{name}/status"))
                .await
                .ok()
                .flatten()
                .unwrap_or_default(),
            None,
            None,
        ),
        // Only with the stream management plugin.
        "stream" => {
            let consumers_path = format!("stream/consumers/{vhost}");
            let publishers_path = format!("stream/publishers/{vhost}");
            let (c, p) = tokio::try_join!(
                api.get_optional::<Vec<ApiStreamConsumer>>(&consumers_path),
                api.get_optional::<Vec<ApiStreamPublisher>>(&publishers_path),
            )?;
            (Vec::new(), c, p)
        }
        _ => (Vec::new(), None, None),
    };
    Ok(build(key, queue, raft, consumers, publishers))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn key(name: &str) -> QueueKey {
        QueueKey {
            vhost: "/".into(),
            name: name.into(),
        }
    }

    #[test]
    fn quorum_members_with_raft_status_and_lag() {
        let queue: ApiQueue = serde_json::from_value(json!({
            "type": "quorum", "leader": "rabbit@b",
            "members": ["rabbit@a", "rabbit@b", "rabbit@c"],
            "online": ["rabbit@a", "rabbit@b"],
        }))
        .unwrap();
        let raft: Vec<ApiRaftMember> = serde_json::from_value(json!([
            {"Node Name": "rabbit@b", "Raft State": "leader", "Membership": "voter",
             "Commit Index": 120, "Last Applied": 120, "Term": 4},
            {"Node Name": "rabbit@a", "Raft State": "follower", "Membership": "voter",
             "Commit Index": 118, "Last Applied": 100, "Term": 4},
        ]))
        .unwrap();
        let r = build(&key("q"), queue, raft, None, None);
        let nodes: Vec<_> = r.replicas.iter().map(|m| m.node.as_str()).collect();
        assert_eq!(nodes, ["rabbit@b", "rabbit@a", "rabbit@c"]);
        assert!(r.replicas[0].leader && r.replicas[0].lag == Some(0));
        assert_eq!(r.replicas[1].lag, Some(20));
        assert_eq!(r.replicas[1].raft_state.as_deref(), Some("follower"));
        let c = &r.replicas[2];
        assert!(!c.online && c.raft_state.is_none() && c.lag.is_none());
        assert_eq!(r.online(), 2);
        assert!(r.has_quorum());
        assert!(r.stream.is_none());
    }

    #[test]
    fn stream_segments_readers_and_consumers() {
        let queue: ApiQueue = serde_json::from_value(json!({
            "type": "stream", "leader": "rabbit@a", "members": ["rabbit@a"],
            "online": ["rabbit@a"], "segments": 3, "first_timestamp": 0,
            "readers": {"rabbit@a": 2},
        }))
        .unwrap();
        let consumers: Vec<ApiStreamConsumer> = serde_json::from_value(json!([
            {"connection_details": {"name": "c1"}, "queue": {"name": "s", "vhost": "/"},
             "subscription_id": 1, "offset": 40, "offset_lag": 2, "credits": 10,
             "messages_consumed": 41, "active": true},
            {"connection_details": {"name": "c2"}, "queue": {"name": "other", "vhost": "/"},
             "subscription_id": 1, "offset": 0},
        ]))
        .unwrap();
        let r = build(&key("s"), queue, Vec::new(), Some(consumers), None);
        assert_eq!(r.replicas[0].readers, Some(2));
        let s = r.stream.expect("stream info");
        assert_eq!(s.segments, 3);
        assert_eq!(s.first_timestamp, None);
        let c = s.consumers.expect("plugin on");
        assert_eq!(c.len(), 1);
        assert_eq!((c[0].offset, c[0].offset_lag), (40, 2));
        assert!(s.publishers.is_none());
    }
}
