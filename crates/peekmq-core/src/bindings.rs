//! Adding and removing a queue's bindings, and listing exchanges to bind to.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::{Api, segment};
use crate::{BindingInfo, ConnectionProfile, CoreError, QueueKey};

/// What the "Add binding" form collects. The queue is the destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewBinding {
    pub queue: QueueKey,
    pub exchange: String,
    pub routing_key: String,
    /// A JSON object, or empty for none (headers exchanges match on these).
    pub arguments: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum BindingInputError {
    #[error("choose an exchange")]
    NoExchange,
    #[error("every queue is bound to the default exchange; it takes no other bindings")]
    DefaultExchange,
    #[error("arguments must be a JSON object")]
    InvalidArguments,
}

impl NewBinding {
    pub fn argument_map(&self) -> Result<Map<String, Value>, BindingInputError> {
        let text = self.arguments.trim();
        if text.is_empty() {
            return Ok(Map::new());
        }
        match serde_json::from_str(text) {
            Ok(Value::Object(map)) => Ok(map),
            _ => Err(BindingInputError::InvalidArguments),
        }
    }

    pub fn validate(&self) -> Result<(), BindingInputError> {
        let exchange = self.exchange.trim();
        if exchange.is_empty() {
            return Err(BindingInputError::NoExchange);
        }
        if exchange == "amq.default" {
            return Err(BindingInputError::DefaultExchange);
        }
        self.argument_map().map(drop)
    }

    pub fn body(&self) -> Result<Value, BindingInputError> {
        self.validate()?;
        Ok(json!({
            "routing_key": self.routing_key,
            "arguments": self.argument_map()?,
        }))
    }
}

fn binding_path(queue: &QueueKey, exchange: &str) -> String {
    format!(
        "bindings/{}/e/{}/q/{}",
        segment(&queue.vhost),
        segment(exchange),
        segment(&queue.name)
    )
}

/// Binds the queue to an exchange. Binding twice with the same key and
/// arguments is a no-op on the broker.
pub async fn add_binding(
    profile: &ConnectionProfile,
    binding: &NewBinding,
) -> Result<(), CoreError> {
    let body = binding.body()?;
    Api::new(profile)?
        .post(
            &binding_path(&binding.queue, binding.exchange.trim()),
            &body,
        )
        .await
}

/// Removes one binding. The default exchange binding cannot be removed.
pub async fn remove_binding(
    profile: &ConnectionProfile,
    queue: &QueueKey,
    binding: &BindingInfo,
) -> Result<(), CoreError> {
    if binding.is_default_exchange() {
        return Err(BindingInputError::DefaultExchange.into());
    }
    let path = format!(
        "{}/{}",
        binding_path(queue, &binding.source),
        segment(&binding.properties_key)
    );
    Api::new(profile)?.delete(&path).await
}

/// An exchange, for pickers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExchangeRef {
    /// Empty for the default exchange.
    pub name: String,
    pub kind: String,
    /// Internal exchanges take no publishes from clients.
    pub internal: bool,
}

#[derive(Deserialize)]
struct ApiExchange {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    internal: bool,
}

/// Exchanges in a virtual host, the default exchange first, then by name.
pub async fn list_exchanges(
    profile: &ConnectionProfile,
    vhost: &str,
) -> Result<Vec<ExchangeRef>, CoreError> {
    let path = format!("exchanges/{}?columns=name,type,internal", segment(vhost));
    let exchanges: Vec<ApiExchange> = Api::new(profile)?.get(&path).await?;
    let mut exchanges: Vec<ExchangeRef> = exchanges
        .into_iter()
        .map(|e| ExchangeRef {
            name: e.name,
            kind: e.kind,
            internal: e.internal,
        })
        .collect();
    exchanges.sort_by(|a, b| (!a.name.is_empty(), &a.name).cmp(&(!b.name.is_empty(), &b.name)));
    Ok(exchanges)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn binding(exchange: &str, arguments: &str) -> NewBinding {
        NewBinding {
            queue: QueueKey {
                vhost: "/".into(),
                name: "orders".into(),
            },
            exchange: exchange.into(),
            routing_key: "order.*".into(),
            arguments: arguments.into(),
        }
    }

    #[test]
    fn validates_exchange_and_arguments() {
        assert_eq!(
            binding(" ", "").validate(),
            Err(BindingInputError::NoExchange)
        );
        assert_eq!(
            binding("amq.default", "").validate(),
            Err(BindingInputError::DefaultExchange)
        );
        assert_eq!(
            binding("amq.topic", "[1]").validate(),
            Err(BindingInputError::InvalidArguments)
        );
        assert_eq!(
            binding("amq.topic", "{oops").validate(),
            Err(BindingInputError::InvalidArguments)
        );
        assert_eq!(
            binding("amq.headers", r#"{"x-match":"all","tenant":"acme"}"#)
                .body()
                .unwrap(),
            json!({
                "routing_key": "order.*",
                "arguments": {"x-match": "all", "tenant": "acme"}
            })
        );
    }

    #[test]
    fn binding_paths_encode_every_segment() {
        let q = QueueKey {
            vhost: "/".into(),
            name: "a b".into(),
        };
        assert_eq!(
            binding_path(&q, "amq.topic"),
            "bindings/%2F/e/amq.topic/q/a%20b"
        );
    }
}
