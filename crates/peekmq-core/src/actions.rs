//! Actions that change the broker: create, purge and delete queues.
//!
//! The app asks the user to confirm destructive actions before calling these;
//! this module only validates input and talks to the Management API.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::{Api, segment};
use crate::{ConnectionProfile, CoreError, QueueKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueType {
    Classic,
    Quorum,
    Stream,
}

impl QueueType {
    pub const ALL: [Self; 3] = [Self::Classic, Self::Quorum, Self::Stream];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Quorum => "quorum",
            Self::Stream => "stream",
        }
    }

    /// Quorum queues and streams are replicated and always durable.
    pub fn requires_durable(self) -> bool {
        !matches!(self, Self::Classic)
    }
}

/// Why the "New queue" form cannot be sent yet. The app words these in the
/// user's language.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum QueueInputError {
    #[error("choose a virtual host")]
    NoVhost,
    #[error("enter a queue name")]
    EmptyName,
    #[error("queue names are at most 255 bytes long")]
    NameTooLong,
    #[error("names starting with \"amq.\" are reserved")]
    ReservedName,
    #[error("{} queues are always durable", .0.as_str())]
    MustBeDurable(QueueType),
    #[error("{} queues cannot be auto-delete", .0.as_str())]
    CannotAutoDelete(QueueType),
    #[error("streams use retention, not message TTL or max length")]
    StreamLimits,
    #[error("streams do not support dead lettering")]
    StreamDeadLetter,
    #[error("a dead letter routing key needs a dead letter exchange")]
    RoutingKeyWithoutExchange,
}

/// What the "New queue" form collects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewQueue {
    pub vhost: String,
    pub name: String,
    pub kind: QueueType,
    pub durable: bool,
    pub auto_delete: bool,
    pub message_ttl_ms: Option<u64>,
    pub max_length: Option<u64>,
    pub dead_letter_exchange: Option<String>,
    pub dead_letter_routing_key: Option<String>,
}

impl NewQueue {
    pub fn key(&self) -> QueueKey {
        QueueKey {
            vhost: self.vhost.clone(),
            name: self.name.trim().to_string(),
        }
    }

    /// Checks what the broker would reject, so the form can say why up front.
    pub fn validate(&self) -> Result<(), QueueInputError> {
        use QueueInputError as E;
        let name = self.name.trim();
        if self.vhost.is_empty() {
            return Err(E::NoVhost);
        }
        if name.is_empty() {
            return Err(E::EmptyName);
        }
        if name.len() > 255 {
            return Err(E::NameTooLong);
        }
        if name.starts_with("amq.") {
            return Err(E::ReservedName);
        }
        if self.kind.requires_durable() && !self.durable {
            return Err(E::MustBeDurable(self.kind));
        }
        if self.kind.requires_durable() && self.auto_delete {
            return Err(E::CannotAutoDelete(self.kind));
        }
        if self.kind == QueueType::Stream {
            if self.message_ttl_ms.is_some() || self.max_length.is_some() {
                return Err(E::StreamLimits);
            }
            if self.dead_letter_exchange.is_some() || self.dead_letter_routing_key.is_some() {
                return Err(E::StreamDeadLetter);
            }
        }
        if self.dead_letter_routing_key.is_some() && self.dead_letter_exchange.is_none() {
            return Err(E::RoutingKeyWithoutExchange);
        }
        Ok(())
    }

    /// The `PUT /api/queues/{vhost}/{name}` body.
    pub fn body(&self) -> Value {
        let mut arguments = Map::new();
        arguments.insert("x-queue-type".into(), json!(self.kind.as_str()));
        if let Some(ttl) = self.message_ttl_ms {
            arguments.insert("x-message-ttl".into(), json!(ttl));
        }
        if let Some(max) = self.max_length {
            arguments.insert("x-max-length".into(), json!(max));
        }
        if let Some(dlx) = &self.dead_letter_exchange {
            arguments.insert("x-dead-letter-exchange".into(), json!(dlx));
        }
        if let Some(dlk) = &self.dead_letter_routing_key {
            arguments.insert("x-dead-letter-routing-key".into(), json!(dlk));
        }
        json!({
            "durable": self.durable,
            "auto_delete": self.auto_delete,
            "arguments": arguments,
        })
    }
}

fn queue_path(key: &QueueKey) -> String {
    format!("queues/{}/{}", segment(&key.vhost), segment(&key.name))
}

/// Creates a queue. Refuses when a queue with that name already exists: a
/// `PUT` on an existing queue would silently succeed or fail with a
/// confusing "inequivalent argument" error.
pub async fn create_queue(profile: &ConnectionProfile, queue: &NewQueue) -> Result<(), CoreError> {
    queue.validate()?;
    let api = Api::new(profile)?;
    let path = queue_path(&queue.key());
    if api.exists(&path).await? {
        return Err(CoreError::QueueExists(queue.key()));
    }
    api.put_json(&path, &queue.body()).await
}

/// Removes every ready message. Unacknowledged messages stay with their consumers.
pub async fn purge_queue(profile: &ConnectionProfile, key: &QueueKey) -> Result<(), CoreError> {
    Api::new(profile)?
        .delete(&format!("{}/contents", queue_path(key)))
        .await
}

/// Deletes the queue and every message in it.
pub async fn delete_queue(profile: &ConnectionProfile, key: &QueueKey) -> Result<(), CoreError> {
    Api::new(profile)?.delete(&queue_path(key)).await
}

#[derive(Deserialize)]
struct ApiVhost {
    name: String,
}

/// Virtual host names, sorted, for pickers.
pub async fn list_vhosts(profile: &ConnectionProfile) -> Result<Vec<String>, CoreError> {
    let vhosts: Vec<ApiVhost> = Api::new(profile)?.get("vhosts?columns=name").await?;
    let mut names: Vec<String> = vhosts.into_iter().map(|v| v.name).collect();
    names.sort();
    Ok(names)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn classic(name: &str) -> NewQueue {
        NewQueue {
            vhost: "/".into(),
            name: name.into(),
            kind: QueueType::Classic,
            durable: true,
            auto_delete: false,
            message_ttl_ms: None,
            max_length: None,
            dead_letter_exchange: None,
            dead_letter_routing_key: None,
        }
    }

    #[test]
    fn rejects_what_the_broker_would() {
        assert!(classic("orders").validate().is_ok());
        assert!(classic("  ").validate().is_err());
        assert!(classic("amq.mine").validate().is_err());
        assert!(classic(&"x".repeat(256)).validate().is_err());

        let mut quorum = classic("q");
        quorum.kind = QueueType::Quorum;
        quorum.durable = false;
        assert!(quorum.validate().is_err());

        let mut stream = classic("s");
        stream.kind = QueueType::Stream;
        stream.message_ttl_ms = Some(1000);
        assert!(stream.validate().is_err());

        let mut dlk_only = classic("d");
        dlk_only.dead_letter_routing_key = Some("k".into());
        assert!(dlk_only.validate().is_err());
    }

    #[test]
    fn body_carries_type_and_only_the_arguments_set() {
        let mut q = classic(" orders ");
        q.message_ttl_ms = Some(60_000);
        q.dead_letter_exchange = Some(String::new()); // the default exchange is valid
        assert_eq!(
            q.body(),
            json!({
                "durable": true,
                "auto_delete": false,
                "arguments": {
                    "x-queue-type": "classic",
                    "x-message-ttl": 60000,
                    "x-dead-letter-exchange": ""
                }
            })
        );
        assert_eq!(q.key().name, "orders");
    }
}
