//! Watching what reaches a classic or quorum queue, without touching it.
//!
//! Messages already in such a queue cannot be read without consuming them.
//! What can be done side-effect free is a tap: a temporary, exclusive queue
//! with the same bindings as the watched queue receives a copy of every
//! message routed to it from now on. The watched queue keeps its messages,
//! order and redelivery flags; the tap queue disappears with its connection.
//!
//! Messages published to the default exchange with the queue's name as the
//! routing key go to that queue only and cannot be tapped.

use std::time::{SystemTime, UNIX_EPOCH};

use futures_lite::StreamExt;
use lapin::options::{BasicConsumeOptions, QueueBindOptions, QueueDeclareOptions};
use lapin::types::{AMQPValue, FieldArray, FieldTable, LongString, ShortString};
use lapin::{Connection, ConnectionProperties, Consumer};
use serde::Deserialize;
use serde_json::{Map, Value};

use crate::api::{Api, segment};
use crate::peek::{amqp_error, to_message};
use crate::{AmqpOptions, ConnectionProfile, CoreError, PeekedMessage, QueueKey, amqp_uri};

/// The tap queue keeps at most this many unread copies (oldest dropped).
pub const TAP_BACKLOG: i64 = 10_000;

/// One binding the tap copies: messages from `exchange` with `routing_key`.
#[derive(Clone, Debug, PartialEq)]
pub struct TapBinding {
    pub exchange: String,
    pub routing_key: String,
    pub arguments: Map<String, Value>,
}

/// A running tap. Read copies with [`Tap::next`]; [`Tap::stop`] (or dropping
/// it) closes the connection, and the broker deletes the tap queue.
pub struct Tap {
    connection: Connection,
    consumer: Consumer,
    profile: ConnectionProfile,
    /// The bindings being copied.
    pub bindings: Vec<TapBinding>,
}

impl Tap {
    /// The next copied message, or `None` once the tap has ended.
    pub async fn next(&mut self) -> Option<Result<PeekedMessage, CoreError>> {
        let delivery = self.consumer.next().await?;
        Some(match delivery {
            Ok(d) => Ok(to_message(
                d.exchange.as_str(),
                d.routing_key.as_str(),
                &d.properties,
                d.data,
            )),
            Err(e) => Err(amqp_error(&self.profile, &e)),
        })
    }

    pub async fn stop(self) {
        let _ = self
            .connection
            .close(200, ShortString::from("peekmq tap stopped"))
            .await;
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiBinding {
    source: String,
    routing_key: String,
    arguments: Map<String, Value>,
}

/// The bindings of `key` a tap can copy: every one except the default
/// exchange's, which only ever routes to the queue itself.
pub async fn tap_bindings(
    profile: &ConnectionProfile,
    key: &QueueKey,
) -> Result<Vec<TapBinding>, CoreError> {
    let api = Api::new(profile)?;
    let bindings: Vec<ApiBinding> = api
        .get(&format!(
            "queues/{}/{}/bindings",
            segment(&key.vhost),
            segment(&key.name)
        ))
        .await?;
    Ok(tappable(bindings))
}

fn tappable(bindings: Vec<ApiBinding>) -> Vec<TapBinding> {
    bindings
        .into_iter()
        .filter(|b| !b.source.is_empty())
        .map(|b| TapBinding {
            exchange: b.source,
            routing_key: b.routing_key,
            arguments: b.arguments,
        })
        .collect()
}

/// Starts a tap on `key`. Fails with [`CoreError::NothingToTap`] when the
/// queue is bound to no exchange but the default one.
pub async fn start_tap(
    profile: &ConnectionProfile,
    key: &QueueKey,
    options: AmqpOptions,
) -> Result<Tap, CoreError> {
    let bindings = tap_bindings(profile, key).await?;
    if bindings.is_empty() {
        return Err(CoreError::NothingToTap);
    }

    let uri = amqp_uri(profile, &key.vhost, options.port)?;
    let connection = Connection::connect_uri(uri, ConnectionProperties::default())
        .await
        .map_err(|e| amqp_error(profile, &e))?;
    match open(&connection, &bindings).await {
        Ok(consumer) => Ok(Tap {
            connection,
            consumer,
            profile: profile.clone(),
            bindings,
        }),
        Err(e) => {
            let _ = connection
                .close(200, ShortString::from("peekmq tap failed"))
                .await;
            Err(amqp_error(profile, &e))
        }
    }
}

async fn open(connection: &Connection, bindings: &[TapBinding]) -> Result<Consumer, lapin::Error> {
    let channel = connection.create_channel().await?;
    let name = tap_queue_name();

    let mut arguments = FieldTable::default();
    arguments.insert("x-max-length".into(), AMQPValue::LongLongInt(TAP_BACKLOG));
    arguments.insert(
        "x-overflow".into(),
        AMQPValue::LongString(LongString::from("drop-head")),
    );
    channel
        .queue_declare(
            ShortString::from(name.as_str()),
            QueueDeclareOptions {
                exclusive: true,
                auto_delete: true,
                ..Default::default()
            },
            arguments,
        )
        .await?;

    for binding in bindings {
        channel
            .queue_bind(
                ShortString::from(name.as_str()),
                ShortString::from(binding.exchange.as_str()),
                ShortString::from(binding.routing_key.as_str()),
                QueueBindOptions::default(),
                to_table(&binding.arguments),
            )
            .await?;
    }

    // The tap queue is ours alone, so automatic acks are fine here.
    channel
        .basic_consume(
            ShortString::from(name.as_str()),
            ShortString::from("peekmq-tap"),
            BasicConsumeOptions {
                no_ack: true,
                exclusive: true,
                ..Default::default()
            },
            FieldTable::default(),
        )
        .await
}

/// `peekmq.tap.<pid>.<nanos>`: recognisable in the broker's queue list.
fn tap_queue_name() -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    format!("peekmq.tap.{}.{nanos}", std::process::id())
}

/// Binding arguments (headers exchanges match on them) as an AMQP table.
fn to_table(map: &Map<String, Value>) -> FieldTable {
    let mut table = FieldTable::default();
    for (key, value) in map {
        table.insert(ShortString::from(key.as_str()), to_value(value));
    }
    table
}

fn to_value(value: &Value) -> AMQPValue {
    match value {
        Value::Null => AMQPValue::Void,
        Value::Bool(b) => AMQPValue::Boolean(*b),
        Value::Number(n) => match n.as_i64() {
            Some(i) => AMQPValue::LongLongInt(i),
            None => AMQPValue::Double(n.as_f64().unwrap_or_default()),
        },
        Value::String(s) => AMQPValue::LongString(LongString::from(s.as_str())),
        Value::Array(items) => AMQPValue::FieldArray(FieldArray::from(
            items.iter().map(to_value).collect::<Vec<_>>(),
        )),
        Value::Object(map) => AMQPValue::FieldTable(to_table(map)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn default_exchange_bindings_are_not_tappable() {
        let bindings: Vec<ApiBinding> = serde_json::from_value(json!([
            {"source": "", "routing_key": "orders", "arguments": {}},
            {"source": "orders.topic", "routing_key": "order.*", "arguments": {}},
        ]))
        .unwrap();
        let tappable = tappable(bindings);
        assert_eq!(tappable.len(), 1);
        assert_eq!(tappable[0].exchange, "orders.topic");
        assert_eq!(tappable[0].routing_key, "order.*");
    }

    #[test]
    fn binding_arguments_become_amqp_values() {
        let args = json!({"x-match": "all", "n": 3, "f": 1.5, "on": true, "list": ["a"], "nested": {"k": null}});
        let table = to_table(args.as_object().unwrap());
        let inner = table.inner();
        assert_eq!(
            inner.get(&ShortString::from("x-match")),
            Some(&AMQPValue::LongString("all".into()))
        );
        assert_eq!(
            inner.get(&ShortString::from("n")),
            Some(&AMQPValue::LongLongInt(3))
        );
        assert_eq!(
            inner.get(&ShortString::from("f")),
            Some(&AMQPValue::Double(1.5))
        );
        assert_eq!(
            inner.get(&ShortString::from("on")),
            Some(&AMQPValue::Boolean(true))
        );
        assert!(matches!(
            inner.get(&ShortString::from("list")),
            Some(AMQPValue::FieldArray(_))
        ));
        assert!(matches!(
            inner.get(&ShortString::from("nested")),
            Some(AMQPValue::FieldTable(_))
        ));
    }

    #[test]
    fn tap_queue_names_are_marked() {
        assert!(tap_queue_name().starts_with("peekmq.tap."));
    }

    /// Needs a broker on localhost (guest/guest, AMQP 5672):
    /// `cargo test -p peekmq-core --lib -- --ignored tap`.
    #[tokio::test]
    #[ignore]
    async fn taps_copies_without_touching_the_queue() {
        use lapin::BasicProperties;
        use lapin::options::{
            BasicPublishOptions, ExchangeDeclareOptions, ExchangeDeleteOptions, QueueDeleteOptions,
        };
        use std::time::Duration;

        let profile = ConnectionProfile::local_default();
        let suffix = std::process::id();
        let exchange = format!("peekmq-test-ex-{suffix}");
        let key = QueueKey {
            vhost: "/".into(),
            name: format!("peekmq-test-q-{suffix}"),
        };
        let lone = QueueKey {
            vhost: "/".into(),
            name: format!("peekmq-test-lone-{suffix}"),
        };

        let uri = amqp_uri(&profile, "/", None).unwrap();
        let conn = Connection::connect_uri(uri, ConnectionProperties::default())
            .await
            .unwrap();
        let ch = conn.create_channel().await.unwrap();
        ch.exchange_declare(
            exchange.as_str().into(),
            lapin::ExchangeKind::Topic,
            ExchangeDeclareOptions::default(),
            FieldTable::default(),
        )
        .await
        .unwrap();
        for (q, args) in [
            (&key.name, {
                let mut t = FieldTable::default();
                t.insert(
                    "x-queue-type".into(),
                    AMQPValue::LongString("quorum".into()),
                );
                t
            }),
            (&lone.name, FieldTable::default()),
        ] {
            ch.queue_declare(
                q.as_str().into(),
                QueueDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                args,
            )
            .await
            .unwrap();
        }
        ch.queue_bind(
            key.name.as_str().into(),
            exchange.as_str().into(),
            "order.*".into(),
            QueueBindOptions::default(),
            FieldTable::default(),
        )
        .await
        .unwrap();

        let refused = start_tap(&profile, &lone, AmqpOptions::default()).await;
        assert!(matches!(refused, Err(CoreError::NothingToTap)));

        let mut tap = start_tap(&profile, &key, AmqpOptions::default())
            .await
            .unwrap();
        assert_eq!(tap.bindings.len(), 1);

        for rk in ["order.created", "invoice.created", "order.paid"] {
            ch.basic_publish(
                exchange.as_str().into(),
                rk.into(),
                BasicPublishOptions::default(),
                rk.as_bytes(),
                BasicProperties::default(),
            )
            .await
            .unwrap()
            .await
            .unwrap();
        }

        let mut seen = Vec::new();
        for _ in 0..2 {
            let message = tokio::time::timeout(Duration::from_secs(5), tap.next())
                .await
                .expect("a copy within 5 s")
                .unwrap()
                .unwrap();
            seen.push(message.routing_key);
        }
        assert_eq!(seen, ["order.created", "order.paid"]);
        tap.stop().await;

        // The watched queue still holds both originals, untouched. A passive
        // declare reads the live count; Management stats lag behind.
        let watched = ch
            .queue_declare(
                key.name.as_str().into(),
                QueueDeclareOptions {
                    passive: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        assert_eq!(watched.message_count(), 2);

        for q in [&key.name, &lone.name] {
            ch.queue_delete(q.as_str().into(), QueueDeleteOptions::default())
                .await
                .unwrap();
        }
        ch.exchange_delete(exchange.as_str().into(), ExchangeDeleteOptions::default())
            .await
            .unwrap();
    }
}
