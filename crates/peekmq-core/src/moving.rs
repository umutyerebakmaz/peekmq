//! Moving every message from one queue to another, the way the Management
//! UI does it: a dynamic shovel that deletes itself once the source queue's
//! messages (as counted when it starts) have been moved.
//!
//! Needs the `rabbitmq_shovel` and `rabbitmq_shovel_management` plugins.

use serde_json::{Value, json};

use crate::api::{Api, segment};
use crate::{ConnectionProfile, CoreError, QueueKey};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum MoveInputError {
    #[error("enter a destination queue")]
    NoDestination,
    #[error("the destination is the source queue")]
    SameQueue,
}

/// The shovel's name; one move per source queue runs at a time.
pub fn shovel_name(source: &QueueKey) -> String {
    format!("PeekMQ move from {}", source.name)
}

/// Checks the form before anything reaches the broker.
pub fn validate_move(source: &QueueKey, destination: &str) -> Result<(), MoveInputError> {
    let destination = destination.trim();
    if destination.is_empty() {
        return Err(MoveInputError::NoDestination);
    }
    if destination == source.name {
        return Err(MoveInputError::SameQueue);
    }
    Ok(())
}

/// The `PUT /api/parameters/shovel/{vhost}/{name}` body. Both ends are in the
/// source's virtual host, reached through the broker's own node.
fn shovel_body(source: &QueueKey, destination: &str) -> Value {
    let uri = format!("amqp:///{}", segment(&source.vhost));
    json!({
        "value": {
            "src-protocol": "amqp091",
            "src-uri": uri,
            "src-queue": source.name,
            "src-prefetch-count": 1000,
            "src-delete-after": "queue-length",
            "dest-protocol": "amqp091",
            "dest-uri": uri,
            "dest-queue": destination.trim(),
            "dest-add-forward-headers": false,
            "ack-mode": "on-confirm",
        }
    })
}

/// `true` when the broker can run shovels (the management extension is on).
pub async fn shovel_available(profile: &ConnectionProfile) -> Result<bool, CoreError> {
    let extensions: Vec<Value> = Api::new(profile)?.get("extensions").await?;
    // Each entry is `{"javascript": "x.js"}` or `{"javascript": ["a.js", "x.js"]}`.
    let has_shovel = |v: &Value| match v {
        Value::String(s) => s == "shovel.js",
        Value::Array(items) => items.iter().any(|i| i.as_str() == Some("shovel.js")),
        _ => false,
    };
    Ok(extensions
        .iter()
        .filter_map(|e| e.get("javascript"))
        .any(has_shovel))
}

/// Starts moving every message from `source` to `destination` (same virtual
/// host). Returns once the shovel is created; it finishes in the background.
pub async fn move_messages(
    profile: &ConnectionProfile,
    source: &QueueKey,
    destination: &str,
) -> Result<(), CoreError> {
    validate_move(source, destination)?;
    let api = Api::new(profile)?;
    let target = QueueKey {
        vhost: source.vhost.clone(),
        name: destination.trim().to_string(),
    };
    // Without this the shovel would start and keep failing to publish.
    if !api
        .exists(&format!(
            "queues/{}/{}",
            segment(&target.vhost),
            segment(&target.name)
        ))
        .await?
    {
        return Err(CoreError::QueueMissing(target));
    }
    if !shovel_available(profile).await? {
        return Err(CoreError::ShovelUnavailable);
    }
    let path = format!(
        "parameters/shovel/{}/{}",
        segment(&source.vhost),
        segment(&shovel_name(source))
    );
    if api.exists(&path).await? {
        return Err(CoreError::MoveInProgress(source.clone()));
    }
    api.put_json(&path, &shovel_body(source, destination)).await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(vhost: &str, name: &str) -> QueueKey {
        QueueKey {
            vhost: vhost.into(),
            name: name.into(),
        }
    }

    #[test]
    fn validates_destination() {
        let source = key("/", "orders");
        assert_eq!(
            validate_move(&source, "  "),
            Err(MoveInputError::NoDestination)
        );
        assert_eq!(
            validate_move(&source, " orders "),
            Err(MoveInputError::SameQueue)
        );
        assert_eq!(validate_move(&source, "orders.retry"), Ok(()));
    }

    #[test]
    fn shovel_stays_in_the_source_vhost_and_deletes_itself() {
        let body = shovel_body(&key("/", "orders"), " orders.retry ");
        let value = &body["value"];
        assert_eq!(value["src-uri"], json!("amqp:///%2F"));
        assert_eq!(value["dest-uri"], json!("amqp:///%2F"));
        assert_eq!(value["src-queue"], json!("orders"));
        assert_eq!(value["dest-queue"], json!("orders.retry"));
        assert_eq!(value["src-delete-after"], json!("queue-length"));
        assert_eq!(value["ack-mode"], json!("on-confirm"));

        let other = shovel_body(&key("prod eu", "q"), "r");
        assert_eq!(other["value"]["src-uri"], json!("amqp:///prod%20eu"));
    }
}
