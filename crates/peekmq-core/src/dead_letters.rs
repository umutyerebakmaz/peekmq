//! Dead-letter queues: which queues collect dead letters, why each message
//! ended up there, and sending messages back.
//!
//! Classic and quorum queues cannot be read without taking messages off
//! them. A [`Hold`] therefore takes up to [`MAX_HOLD`] messages and keeps
//! them unacknowledged on an open connection. Nothing is lost whatever
//! happens next: a message leaves the queue only after the broker confirmed
//! the copy that replaces it, and everything else goes back when the hold is
//! released, when its connection drops, or when PeekMQ exits.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use lapin::message::Delivery;
use lapin::options::{
    BasicAckOptions, BasicGetOptions, BasicNackOptions, BasicPublishOptions, ConfirmSelectOptions,
};
use lapin::types::{AMQPValue, FieldTable, ShortString};
use lapin::{BasicProperties, Channel, Confirmation, Connection};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::time::timeout;

use crate::api::{Api, CONNECT_TIMEOUT};
use crate::peek::{amqp_error, close, connect, format_value, to_message};
use crate::{AmqpOptions, ConnectionProfile, CoreError, PeekedMessage, QueueKey, amqp_uri};

/// The most messages one hold takes.
pub const MAX_HOLD: usize = 100;

// ------------------------------------------------------- finding the queues

/// A queue that other queues dead-letter into.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeadLetterQueue {
    pub key: QueueKey,
    /// `classic`, `quorum` or `stream`.
    pub kind: String,
    pub messages: u64,
    /// Names of the queues whose dead letters can arrive here, sorted.
    pub sources: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiQueue {
    name: String,
    vhost: String,
    #[serde(rename = "type")]
    kind: String,
    messages: u64,
    arguments: Map<String, Value>,
    /// `[]` or null when no policy applies.
    effective_policy_definition: Value,
}

impl ApiQueue {
    /// The dead letter exchange and key. A queue argument wins over a policy.
    fn dead_letter_target(&self) -> Option<(&str, Option<&str>)> {
        let setting = |name: &str| {
            self.arguments
                .get(&format!("x-{name}"))
                .or_else(|| self.effective_policy_definition.get(name))
                .and_then(Value::as_str)
        };
        Some((
            setting("dead-letter-exchange")?,
            setting("dead-letter-routing-key"),
        ))
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiBinding {
    source: String,
    vhost: String,
    destination: String,
    destination_type: String,
    routing_key: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiExchange {
    name: String,
    vhost: String,
    #[serde(rename = "type")]
    kind: String,
}

/// Every queue that a dead letter exchange routes to, most messages first.
pub async fn load_dead_letter_queues(
    profile: &ConnectionProfile,
) -> Result<Vec<DeadLetterQueue>, CoreError> {
    let api = Api::new(profile)?;
    let queues: Vec<ApiQueue> = api
        .get("queues?columns=name,vhost,type,messages,arguments,effective_policy_definition")
        .await?;
    let bindings: Vec<ApiBinding> = api
        .get("bindings?columns=source,vhost,destination,destination_type,routing_key")
        .await?;
    let exchanges: Vec<ApiExchange> = api.get("exchanges?columns=name,vhost,type").await?;
    Ok(dead_letter_queues(&queues, &bindings, &exchanges))
}

fn dead_letter_queues(
    queues: &[ApiQueue],
    bindings: &[ApiBinding],
    exchanges: &[ApiExchange],
) -> Vec<DeadLetterQueue> {
    let direct: BTreeSet<(&str, &str)> = exchanges
        .iter()
        .filter(|e| e.kind == "direct")
        .map(|e| (e.vhost.as_str(), e.name.as_str()))
        .collect();
    let mut outgoing: HashMap<(&str, &str), Vec<&ApiBinding>> = HashMap::new();
    for b in bindings.iter().filter(|b| !b.source.is_empty()) {
        outgoing.entry((&b.vhost, &b.source)).or_default().push(b);
    }

    let mut sources: BTreeMap<(&str, &str), BTreeSet<&str>> = BTreeMap::new();
    for queue in queues {
        let Some((exchange, key)) = queue.dead_letter_target() else {
            continue;
        };
        let vhost = queue.vhost.as_str();
        // The default exchange routes by queue name. Without a key of its
        // own the message keeps the one it had, which is not known here.
        if exchange.is_empty() {
            if let Some(key) = key {
                sources.entry((vhost, key)).or_default().insert(&queue.name);
            }
            continue;
        }
        // Follow exchange to exchange bindings; they may form a cycle.
        let mut seen = BTreeSet::from([exchange]);
        let mut open = vec![exchange];
        while let Some(exchange) = open.pop() {
            for b in outgoing.get(&(vhost, exchange)).into_iter().flatten() {
                // Only a direct exchange with a fixed key rules a binding out
                // for sure; topic and headers matches are left in.
                let misses = direct.contains(&(vhost, exchange))
                    && key.is_some_and(|key| key != b.routing_key);
                if misses {
                    continue;
                }
                if b.destination_type != "exchange" {
                    sources
                        .entry((vhost, &b.destination))
                        .or_default()
                        .insert(&queue.name);
                } else if seen.insert(&b.destination) {
                    open.push(&b.destination);
                }
            }
        }
    }

    let mut found: Vec<DeadLetterQueue> = queues
        .iter()
        .filter_map(|q| {
            let sources = sources.get(&(q.vhost.as_str(), q.name.as_str()))?;
            Some(DeadLetterQueue {
                key: QueueKey {
                    vhost: q.vhost.clone(),
                    name: q.name.clone(),
                },
                kind: q.kind.clone(),
                messages: q.messages,
                sources: sources.iter().map(|s| s.to_string()).collect(),
            })
        })
        .collect();
    found.sort_by(|a, b| {
        (b.messages.cmp(&a.messages))
            .then_with(|| a.key.vhost.cmp(&b.key.vhost))
            .then_with(|| a.key.name.cmp(&b.key.name))
    });
    found
}

// ------------------------------------------------------ why a message died

/// Why the broker dead-lettered a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeathReason {
    /// A consumer refused it without requeueing.
    Rejected,
    /// Its time to live ran out.
    Expired,
    /// The queue was at its length limit.
    MaxLen,
    /// A quorum queue delivered it more often than its delivery limit allows.
    DeliveryLimit,
    /// Something newer than this version of PeekMQ, as the broker names it.
    Other(String),
}

impl DeathReason {
    fn from_name(name: &str) -> Self {
        match name {
            "rejected" => Self::Rejected,
            "expired" => Self::Expired,
            "maxlen" => Self::MaxLen,
            "delivery_limit" => Self::DeliveryLimit,
            other => Self::Other(other.to_string()),
        }
    }
}

/// One entry of the `x-death` header: a queue and a reason.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Death {
    /// The queue the message died in.
    pub queue: String,
    pub reason: DeathReason,
    /// The exchange it had been published to; empty for the default one.
    pub exchange: String,
    pub routing_keys: Vec<String>,
    /// How often it died in this queue for this reason.
    pub count: u64,
    /// Unix seconds.
    pub time: Option<u64>,
}

/// The deaths in a message's headers, most recent first as the broker
/// writes them. Empty for a message that was never dead-lettered.
fn deaths(headers: Option<&FieldTable>) -> Vec<Death> {
    let entries = headers.and_then(|h| h.inner().get(&ShortString::from("x-death")));
    let Some(AMQPValue::FieldArray(entries)) = entries else {
        return Vec::new();
    };
    entries
        .as_slice()
        .iter()
        .filter_map(|entry| {
            let AMQPValue::FieldTable(table) = entry else {
                return None;
            };
            let get = |name: &str| table.inner().get(&ShortString::from(name));
            let text = |name: &str| get(name).map(format_value).unwrap_or_default();
            Some(Death {
                queue: text("queue"),
                reason: DeathReason::from_name(&text("reason")),
                exchange: text("exchange"),
                routing_keys: match get("routing-keys") {
                    Some(AMQPValue::FieldArray(keys)) => {
                        keys.as_slice().iter().map(format_value).collect()
                    }
                    _ => Vec::new(),
                },
                count: text("count").parse().unwrap_or(1),
                time: text("time").parse().ok(),
            })
        })
        .collect()
}

/// Headers the broker adds when it dead-letters or delivers a message. They
/// describe the past of this copy, so a message sent again starts without
/// them; old ones could also make the broker see a dead-letter cycle.
fn is_broker_header(name: &str) -> bool {
    matches!(name, "x-death" | "x-delivery-count" | "x-acquired-count")
        || name.starts_with("x-first-death-")
        || name.starts_with("x-last-death-")
}

// ------------------------------------------------ holding and sending back

/// A message taken off the queue but not acknowledged.
#[derive(Clone, Debug, PartialEq)]
pub struct HeldMessage {
    /// Names the message within its hold.
    pub id: u64,
    /// Most recent first.
    pub deaths: Vec<Death>,
    pub redelivered: bool,
    /// Without the headers the broker added; `deaths` has what they say.
    pub message: PeekedMessage,
}

/// Where a held message goes, and with what body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Resend {
    /// Empty for the default exchange, which routes to the queue named by
    /// the routing key and to no other.
    pub exchange: String,
    pub routing_key: String,
    /// `None` sends the body unchanged.
    pub body: Option<Vec<u8>>,
}

/// Messages taken off one queue, waiting to be sent back or released.
pub struct Hold {
    connection: Connection,
    /// The channel the messages are unacknowledged on.
    channel: Channel,
    /// A failed publish closes its channel, so publishing has its own.
    publisher: Option<Channel>,
    profile: ConnectionProfile,
    held: BTreeMap<u64, Delivery>,
}

/// Takes up to `count` messages from the head of a classic or quorum queue
/// and holds them. No other consumer gets them until they are released.
///
/// **Not side-effect free**: released messages are marked redelivered and
/// may change position. Ask before calling.
pub async fn hold_messages(
    profile: &ConnectionProfile,
    key: &QueueKey,
    count: usize,
    options: AmqpOptions,
) -> Result<(Hold, Vec<HeldMessage>), CoreError> {
    let uri = amqp_uri(profile, &key.vhost, options.port)?;
    let connection = connect(profile, uri).await?;
    let taken = async {
        let channel = connection.create_channel().await?;
        let mut deliveries = Vec::new();
        while deliveries.len() < count.clamp(1, MAX_HOLD) {
            let queue = ShortString::from(key.name.as_str());
            match channel.basic_get(queue, BasicGetOptions::default()).await? {
                Some(got) => deliveries.push(got.delivery),
                None => break,
            }
        }
        Ok((channel, deliveries))
    };
    let taken: Result<_, CoreError> = match timeout(CONNECT_TIMEOUT, taken).await {
        Ok(result) => result.map_err(|e: lapin::Error| amqp_error(profile, &e)),
        Err(_) => Err(CoreError::Timeout),
    };
    let (channel, deliveries) = match taken {
        Ok(taken) => taken,
        Err(e) => {
            // Whatever was taken goes back with the connection.
            close(&connection, "peekmq hold failed").await;
            return Err(e);
        }
    };
    let messages = deliveries.iter().map(held_message).collect();
    let hold = Hold {
        connection,
        channel,
        publisher: None,
        profile: profile.clone(),
        held: deliveries
            .into_iter()
            .map(|d| (d.delivery_tag, d))
            .collect(),
    };
    Ok((hold, messages))
}

fn held_message(delivery: &Delivery) -> HeldMessage {
    let mut message = to_message(
        delivery.exchange.as_str(),
        delivery.routing_key.as_str(),
        &delivery.properties,
        delivery.data.clone(),
    );
    message.headers.retain(|(name, _)| !is_broker_header(name));
    HeldMessage {
        id: delivery.delivery_tag,
        deaths: deaths(delivery.properties.headers().as_ref()),
        redelivered: delivery.redelivered,
        message,
    }
}

impl Hold {
    /// `false` once the broker took the messages back, for example because
    /// they were held longer than its consumer timeout.
    pub fn is_alive(&self) -> bool {
        self.channel.status().connected()
    }

    /// Publishes message `id` as `target` says and, once the broker has
    /// confirmed the copy, removes the original from the queue.
    pub async fn resend(&mut self, id: u64, target: &Resend) -> Result<(), CoreError> {
        // Without the original in hand it could not be removed afterwards.
        let delivery = match self.held.get(&id) {
            Some(delivery) if self.channel.status().connected() => delivery,
            _ => return Err(CoreError::HoldLost),
        };
        let properties = resend_properties(&delivery.properties, target, &self.profile.username);
        let body = target.body.as_deref().unwrap_or(&delivery.data);
        let tag = delivery.delivery_tag;

        let publisher = match self.publisher.take() {
            Some(channel) if channel.status().connected() => channel,
            _ => self.open_publisher().await?,
        };
        let confirmed = timeout(
            CONNECT_TIMEOUT,
            publish(&publisher, target, body, properties),
        )
        .await;
        self.publisher = Some(publisher);
        match confirmed {
            // The copy may have arrived; keep the original rather than guess.
            Err(_) => return Err(CoreError::ActionTimeout),
            Ok(Err(e)) => return Err(amqp_error(&self.profile, &e)),
            // An unroutable message is returned, then acknowledged.
            Ok(Ok(Confirmation::Ack(Some(_)) | Confirmation::Nack(Some(_)))) => {
                return Err(CoreError::NotRouted);
            }
            Ok(Ok(Confirmation::Ack(None))) => {}
            Ok(Ok(Confirmation::Nack(None) | Confirmation::NotRequested)) => {
                return Err(CoreError::NotConfirmed);
            }
        }

        self.held.remove(&id);
        self.channel
            .basic_ack(tag, BasicAckOptions::default())
            .await
            .map_err(|_| CoreError::ResentNotRemoved)
    }

    async fn open_publisher(&self) -> Result<Channel, CoreError> {
        let opening = async {
            let channel = self.connection.create_channel().await?;
            channel
                .confirm_select(ConfirmSelectOptions::default())
                .await?;
            Ok(channel)
        };
        match timeout(CONNECT_TIMEOUT, opening).await {
            Ok(result) => result.map_err(|e: lapin::Error| amqp_error(&self.profile, &e)),
            Err(_) => Err(CoreError::Timeout),
        }
    }

    /// Puts every message still held back into the queue.
    pub async fn release(self) {
        // An explicit requeue: on a quorum queue, losing the connection
        // instead would count as a failed delivery.
        for tag in self.held.keys() {
            let options = BasicNackOptions {
                requeue: true,
                multiple: false,
            };
            if self.channel.basic_nack(*tag, options).await.is_err() {
                break;
            }
        }
        close(&self.connection, "peekmq hold released").await;
    }
}

async fn publish(
    channel: &Channel,
    target: &Resend,
    body: &[u8],
    properties: BasicProperties,
) -> Result<Confirmation, lapin::Error> {
    channel
        .basic_publish(
            ShortString::from(target.exchange.as_str()),
            ShortString::from(target.routing_key.as_str()),
            BasicPublishOptions {
                mandatory: true,
                ..Default::default()
            },
            body,
            properties,
        )
        .await?
        .await
}

/// The original properties, with their types, minus what must not be sent
/// again.
fn resend_properties(original: &BasicProperties, target: &Resend, user: &str) -> BasicProperties {
    let mut p = BasicProperties::default();
    macro_rules! copy {
        ($($get:ident => $set:ident),* $(,)?) => {
            $(if let Some(value) = original.$get().clone() { p = p.$set(value); })*
        };
    }
    copy!(
        content_type => with_content_type,
        content_encoding => with_content_encoding,
        delivery_mode => with_delivery_mode,
        priority => with_priority,
        correlation_id => with_correlation_id,
        reply_to => with_reply_to,
        expiration => with_expiration,
        message_id => with_message_id,
        timestamp => with_timestamp,
        kind => with_type,
        app_id => with_app_id,
    );
    // The broker refuses a user id other than the connection's own.
    if let Some(id) = original.user_id().clone()
        && id.as_str() == user
    {
        p = p.with_user_id(id);
    }
    if let Some(headers) = original.headers() {
        let mut kept = FieldTable::default();
        for (name, value) in headers.inner() {
            // CC adds routing keys: through the default exchange the message
            // would reach queues other than the one it is meant for.
            let extra_route = target.exchange.is_empty() && matches!(name.as_str(), "CC" | "BCC");
            if !is_broker_header(name.as_str()) && !extra_route {
                kept.insert(name.clone(), value.clone());
            }
        }
        if !kept.inner().is_empty() {
            p = p.with_headers(kept);
        }
    }
    p
}

#[cfg(test)]
mod tests {
    use super::*;
    use lapin::types::{FieldArray, LongString};
    use serde_json::json;

    fn text(s: &str) -> AMQPValue {
        AMQPValue::LongString(LongString::from(s))
    }

    fn queue(name: &str, arguments: Value, policy: Value) -> ApiQueue {
        ApiQueue {
            name: name.into(),
            vhost: "/".into(),
            kind: "quorum".into(),
            messages: name.len() as u64,
            arguments: arguments.as_object().cloned().unwrap_or_default(),
            effective_policy_definition: policy,
        }
    }

    fn binding(source: &str, destination: &str, kind: &str, key: &str) -> ApiBinding {
        ApiBinding {
            source: source.into(),
            vhost: "/".into(),
            destination: destination.into(),
            destination_type: kind.into(),
            routing_key: key.into(),
        }
    }

    #[test]
    fn finds_dead_letter_queues_through_arguments_policies_and_exchanges() {
        let queues = [
            queue(
                "a",
                json!({"x-dead-letter-exchange": "dlx", "x-dead-letter-routing-key": "a.dead"}),
                json!([]),
            ),
            queue("b", json!({}), json!({"dead-letter-exchange": "fan"})),
            queue(
                "c",
                json!({"x-dead-letter-exchange": "", "x-dead-letter-routing-key": "parking"}),
                Value::Null,
            ),
            queue("a.dlq", json!({}), json!([])),
            queue("other.dlq", json!({}), json!([])),
            queue("parking", json!({}), json!([])),
            queue("unrelated", json!({}), json!([])),
        ];
        let bindings = [
            binding("dlx", "a.dlq", "queue", "a.dead"),
            binding("dlx", "other.dlq", "queue", "other.dead"),
            binding("fan", "loop", "exchange", ""),
            binding("loop", "fan", "exchange", ""),
            binding("loop", "other.dlq", "queue", "x"),
            binding("", "unrelated", "queue", "unrelated"),
        ];
        let exchanges =
            [("dlx", "direct"), ("fan", "fanout"), ("loop", "topic")].map(|(name, kind)| {
                ApiExchange {
                    name: name.into(),
                    vhost: "/".into(),
                    kind: kind.into(),
                }
            });
        let found = dead_letter_queues(&queues, &bindings, &exchanges);
        let summary: Vec<_> = found
            .iter()
            .map(|q| (q.key.name.as_str(), q.sources.join(",")))
            .collect();
        assert_eq!(
            summary,
            [
                ("other.dlq", "b".to_string()),
                ("parking", "c".to_string()),
                ("a.dlq", "a".to_string()),
            ]
        );
    }

    fn dead_headers() -> FieldTable {
        let mut death = FieldTable::default();
        death.insert("queue".into(), text("orders"));
        death.insert("reason".into(), text("delivery_limit"));
        death.insert("exchange".into(), text("shop"));
        death.insert("count".into(), AMQPValue::LongLongInt(3));
        death.insert("time".into(), AMQPValue::Timestamp(1_700_000_000));
        death.insert(
            "routing-keys".into(),
            AMQPValue::FieldArray(FieldArray::from(vec![text("order.created")])),
        );
        let mut headers = FieldTable::default();
        headers.insert(
            "x-death".into(),
            AMQPValue::FieldArray(FieldArray::from(vec![AMQPValue::FieldTable(death)])),
        );
        headers.insert("x-first-death-queue".into(), text("orders"));
        headers.insert("x-acquired-count".into(), AMQPValue::LongLongInt(1));
        headers.insert("attempt".into(), AMQPValue::LongLongInt(7));
        headers.insert(
            "CC".into(),
            AMQPValue::FieldArray(FieldArray::from(vec![text("audit")])),
        );
        headers
    }

    #[test]
    fn reads_why_a_message_died() {
        assert_eq!(
            deaths(Some(&dead_headers())),
            [Death {
                queue: "orders".into(),
                reason: DeathReason::DeliveryLimit,
                exchange: "shop".into(),
                routing_keys: vec!["order.created".into()],
                count: 3,
                time: Some(1_700_000_000),
            }]
        );
        assert!(deaths(None).is_empty());
        assert_eq!(
            DeathReason::from_name("new_one"),
            DeathReason::Other("new_one".into())
        );
    }

    #[test]
    fn a_message_sent_again_keeps_its_own_properties_only() {
        let original = BasicProperties::default()
            .with_message_id("m-1".into())
            .with_user_id("someone".into())
            .with_headers(dead_headers());
        let names = |exchange: &str| {
            let target = Resend {
                exchange: exchange.into(),
                routing_key: "orders".into(),
                body: None,
            };
            let p = resend_properties(&original, &target, "guest");
            assert_eq!(p.message_id().as_ref().unwrap().as_str(), "m-1");
            assert!(p.user_id().is_none());
            let headers = p.headers().clone().unwrap();
            assert_eq!(
                headers.inner().get(&ShortString::from("attempt")),
                Some(&AMQPValue::LongLongInt(7)),
                "header types survive"
            );
            let names: Vec<_> = headers.inner().keys().map(|k| k.to_string()).collect();
            names
        };
        assert_eq!(names(""), ["attempt"]);
        assert_eq!(names("shop"), ["CC", "attempt"]);
    }
}
