//! Broker access layer for PeekMQ.
//!
//! This crate knows nothing about the UI: it talks to RabbitMQ through the
//! Management HTTP API and returns plain data types the app renders.

use rabbitmq_http_client::api::Client;
use rabbitmq_http_client::responses::{Overview, QueueInfo};

/// Where and how to reach one RabbitMQ node's Management API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionProfile {
    /// Management UI address as the user typed it, e.g. `http://localhost:15672`.
    pub url: String,
    pub username: String,
    pub password: String,
}

impl ConnectionProfile {
    /// The local default RabbitMQ ships with (`guest` only works from localhost).
    pub fn local_default() -> Self {
        Self {
            url: "http://localhost:15672".into(),
            username: "guest".into(),
            password: "guest".into(),
        }
    }

    /// The HTTP API endpoint for this profile, always ending in `/api`.
    pub fn api_endpoint(&self) -> Result<String, CoreError> {
        api_endpoint(&self.url)
    }

    fn client(&self) -> Result<Client<String, String, String>, CoreError> {
        Ok(Client::new(
            self.api_endpoint()?,
            self.username.clone(),
            self.password.clone(),
        ))
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("address is empty")]
    EmptyUrl,
    #[error("address must start with http:// or https://")]
    UnsupportedScheme,
    #[error("{0}")]
    Http(String),
}

/// Normalizes what a user types into the Management API endpoint.
///
/// `localhost:15672`, `http://localhost:15672/` and `http://localhost:15672/api`
/// all become `http://localhost:15672/api`.
pub fn api_endpoint(input: &str) -> Result<String, CoreError> {
    let trimmed = input.trim().trim_end_matches('/');
    if trimmed.is_empty() {
        return Err(CoreError::EmptyUrl);
    }
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };
    if !(with_scheme.starts_with("http://") || with_scheme.starts_with("https://")) {
        return Err(CoreError::UnsupportedScheme);
    }
    if with_scheme.ends_with("/api") {
        Ok(with_scheme)
    } else {
        Ok(format!("{with_scheme}/api"))
    }
}

/// Cluster facts shown in the status bar after connecting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClusterSummary {
    pub cluster_name: String,
    pub rabbitmq_version: String,
}

impl From<&Overview> for ClusterSummary {
    fn from(o: &Overview) -> Self {
        Self {
            cluster_name: o.cluster_name.clone(),
            rabbitmq_version: o.rabbitmq_version.clone(),
        }
    }
}

/// One row of the queue list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueSummary {
    pub vhost: String,
    pub name: String,
    /// `classic`, `quorum` or `stream`.
    pub kind: String,
    pub state: String,
    pub messages: u64,
    pub ready: u64,
    pub unacked: u64,
    pub consumers: u16,
}

impl From<&QueueInfo> for QueueSummary {
    fn from(q: &QueueInfo) -> Self {
        Self {
            vhost: q.vhost.clone(),
            name: q.name.clone(),
            kind: q.queue_type.clone(),
            state: q.state.clone(),
            messages: q.message_count,
            ready: q
                .message_count
                .saturating_sub(q.unacknowledged_message_count),
            unacked: q.unacknowledged_message_count,
            consumers: q.consumer_count,
        }
    }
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
}

/// Connects, reads the cluster overview and every queue, sorted by vhost and name.
pub async fn load_queues(
    profile: &ConnectionProfile,
) -> Result<(ClusterSummary, Vec<QueueSummary>), CoreError> {
    let client = profile.client()?;
    let overview = client
        .overview()
        .await
        .map_err(|e| CoreError::Http(e.to_string()))?;
    let queues = client
        .list_queues()
        .await
        .map_err(|e| CoreError::Http(e.to_string()))?;
    Ok((ClusterSummary::from(&overview), summarize(&queues)))
}

/// Maps API rows to list rows, sorted by vhost, then name.
pub fn summarize(queues: &[QueueInfo]) -> Vec<QueueSummary> {
    let mut rows: Vec<QueueSummary> = queues.iter().map(QueueSummary::from).collect();
    rows.sort_by(|a, b| a.vhost.cmp(&b.vhost).then_with(|| a.name.cmp(&b.name)));
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn api_endpoint_accepts_common_inputs() {
        for input in [
            "localhost:15672",
            "http://localhost:15672",
            "http://localhost:15672/",
            "http://localhost:15672/api",
            "  http://localhost:15672/api/  ",
        ] {
            assert_eq!(
                api_endpoint(input).unwrap(),
                "http://localhost:15672/api",
                "{input}"
            );
        }
        assert_eq!(
            api_endpoint("https://mq.example.com").unwrap(),
            "https://mq.example.com/api"
        );
    }

    #[test]
    fn api_endpoint_rejects_bad_inputs() {
        assert!(matches!(api_endpoint("   "), Err(CoreError::EmptyUrl)));
        assert!(matches!(
            api_endpoint("amqp://localhost:5672"),
            Err(CoreError::UnsupportedScheme)
        ));
    }

    fn queue(vhost: &str, name: &str, messages: u64, unacked: u64) -> QueueInfo {
        serde_json::from_value(serde_json::json!({
            "name": name,
            "vhost": vhost,
            "type": "quorum",
            "durable": true,
            "auto_delete": false,
            "exclusive": false,
            "arguments": {},
            "state": "running",
            "consumers": 2,
            "messages": messages,
            "messages_unacknowledged": unacked
        }))
        .expect("fixture matches the Management API shape")
    }

    #[test]
    fn summarize_maps_counts_and_sorts() {
        let rows = summarize(&[
            queue("/", "orders", 10, 3),
            queue("/", "emails", 0, 0),
            queue("billing", "invoices", 5, 9),
        ]);
        let names: Vec<_> = rows
            .iter()
            .map(|r| (r.vhost.as_str(), r.name.as_str()))
            .collect();
        assert_eq!(
            names,
            [("/", "emails"), ("/", "orders"), ("billing", "invoices")]
        );

        let orders = &rows[1];
        assert_eq!((orders.messages, orders.ready, orders.unacked), (10, 7, 3));
        assert_eq!(orders.kind, "quorum");
        assert_eq!(orders.consumers, 2);
        // unacked can briefly exceed the total in API snapshots; never underflow
        assert_eq!(rows[2].ready, 0);
    }
}
