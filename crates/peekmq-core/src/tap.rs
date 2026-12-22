//! Watching what reaches a classic or quorum queue, without touching it.
//!
//! Messages already in such a queue cannot be read without consuming them.
//! What can be done side-effect free is a tap: a temporary, exclusive queue
//! with the same bindings as the watched queue receives a copy of every
//! message routed to it from now on. The watched queue keeps its messages,
//! order and redelivery flags; the tap queue disappears with its connection.
//!
//! Messages published to the default exchange with the queue's name as the
//! routing key go to that queue only; no binding can copy them. A tap can
//! still see them through the broker's firehose tracer when asked to
//! (`direct`): tracing is turned on for the virtual host while the tap runs
//! and off again afterwards, unless it was already on.

use std::time::{SystemTime, UNIX_EPOCH};

use futures_lite::StreamExt;
use lapin::options::{BasicConsumeOptions, QueueBindOptions, QueueDeclareOptions};
use lapin::types::{AMQPValue, FieldArray, FieldTable, LongString, ShortString};
use lapin::{Connection, Consumer};
use serde::Deserialize;
use serde_json::{Map, Value};
use tokio::time::timeout;

use crate::api::{Api, CONNECT_TIMEOUT, segment};
use crate::peek::{amqp_error, close, connect, format_value, to_message};
use crate::{
    AmqpOptions, ConnectionProfile, CoreError, PeekedMessage, QueueKey, amqp_uri, set_vhost_tracing,
};

/// The tap queue keeps at most this many unread copies (oldest dropped).
pub const TAP_BACKLOG: i64 = 10_000;

/// The firehose exchange of every virtual host. With tracing on, it gets a
/// copy of each published message, keyed `publish.<exchange>`.
const TRACE_EXCHANGE: &str = "amq.rabbitmq.trace";
/// What was published to the default exchange (whose name is empty).
const TRACE_DEFAULT_PUBLISH: &str = "publish.";

/// AMQP basic properties, in protocol order, as the tracer names them.
const TRACE_PROPERTIES: [&str; 12] = [
    "content_type",
    "content_encoding",
    "delivery_mode",
    "priority",
    "correlation_id",
    "reply_to",
    "expiration",
    "message_id",
    "timestamp",
    "type",
    "user_id",
    "app_id",
];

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
    queue: String,
    /// The virtual host whose tracing this tap turned on and must turn off.
    restore_tracing: Option<String>,
    /// The bindings being copied.
    pub bindings: Vec<TapBinding>,
    /// Messages sent straight to the queue are copied too (firehose).
    pub direct: bool,
}

impl Tap {
    /// The next copied message, or `None` once the tap has ended.
    pub async fn next(&mut self) -> Option<Result<PeekedMessage, CoreError>> {
        loop {
            let delivery = match self.consumer.next().await? {
                Ok(d) => d,
                Err(e) => return Some(Err(amqp_error(&self.profile, &e))),
            };
            if self.direct
                && delivery.exchange.as_str() == TRACE_EXCHANGE
                && delivery.routing_key.as_str() == TRACE_DEFAULT_PUBLISH
            {
                // The tracer copies every direct publish in the virtual
                // host; keep the ones that went to this queue.
                match traced_message(
                    &self.queue,
                    delivery.properties.headers().as_ref(),
                    delivery.data,
                ) {
                    Some(message) => return Some(Ok(message)),
                    None => continue,
                }
            }
            return Some(Ok(to_message(
                delivery.exchange.as_str(),
                delivery.routing_key.as_str(),
                &delivery.properties,
                delivery.data,
            )));
        }
    }

    pub async fn stop(mut self) {
        close(&self.connection, "peekmq tap stopped").await;
        if let Some(vhost) = self.restore_tracing.take() {
            let _ = set_vhost_tracing(&self.profile, &vhost, false).await;
        }
    }
}

impl Drop for Tap {
    /// A tap dropped without [`Tap::stop`] (its task was aborted) still turns
    /// tracing off, on the runtime it ran on.
    fn drop(&mut self) {
        let Some(vhost) = self.restore_tracing.take() else {
            return;
        };
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            let profile = self.profile.clone();
            runtime.spawn(async move {
                let _ = set_vhost_tracing(&profile, &vhost, false).await;
            });
        }
    }
}

/// A firehose copy of a message published to the default exchange, as the
/// message itself, when it was routed to `queue`.
fn traced_message(queue: &str, trace: Option<&FieldTable>, body: Vec<u8>) -> Option<PeekedMessage> {
    let trace = trace?.inner();
    let routing_keys: Vec<String> = match trace.get(&ShortString::from("routing_keys"))? {
        AMQPValue::FieldArray(keys) => keys.as_slice().iter().map(format_value).collect(),
        _ => return None,
    };
    if !routing_keys.iter().any(|k| k == queue) {
        return None;
    }
    let exchange = trace
        .get(&ShortString::from("exchange_name"))
        .map(format_value)
        .unwrap_or_default();

    let mut properties = Vec::new();
    let mut headers = Vec::new();
    if let Some(AMQPValue::FieldTable(props)) = trace.get(&ShortString::from("properties")) {
        let props = props.inner();
        for name in TRACE_PROPERTIES {
            if let Some(value) = props.get(&ShortString::from(name)) {
                properties.push((name.to_string(), format_value(value)));
            }
        }
        if let Some(AMQPValue::FieldTable(table)) = props.get(&ShortString::from("headers")) {
            headers = table
                .inner()
                .iter()
                .map(|(k, v)| (k.as_str().to_string(), format_value(v)))
                .collect();
            headers.sort();
        }
    }
    Some(PeekedMessage {
        offset: None,
        exchange,
        routing_key: queue.to_string(),
        properties,
        headers,
        body,
    })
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
/// queue is bound to no exchange but the default one and `direct` is off.
///
/// With `direct`, messages published straight to the queue are copied too,
/// through the firehose tracer: this turns tracing on for the queue's virtual
/// host (it needs the administrator tag) until the tap stops.
pub async fn start_tap(
    profile: &ConnectionProfile,
    key: &QueueKey,
    options: AmqpOptions,
    direct: bool,
) -> Result<Tap, CoreError> {
    let bindings = tap_bindings(profile, key).await?;
    if bindings.is_empty() && !direct {
        return Err(CoreError::NothingToTap);
    }
    let uri = amqp_uri(profile, &key.vhost, options.port)?;

    let restore_tracing = if direct && !set_vhost_tracing(profile, &key.vhost, true).await? {
        Some(key.vhost.clone())
    } else {
        None
    };
    let turn_back = async || {
        if restore_tracing.is_some() {
            let _ = set_vhost_tracing(profile, &key.vhost, false).await;
        }
    };

    let connection = match connect(profile, uri).await {
        Ok(connection) => connection,
        Err(e) => {
            turn_back().await;
            return Err(e);
        }
    };
    let opened = match timeout(CONNECT_TIMEOUT, open(&connection, &bindings, direct)).await {
        Ok(result) => result.map_err(|e| amqp_error(profile, &e)),
        Err(_) => Err(CoreError::Timeout),
    };
    match opened {
        Ok(consumer) => Ok(Tap {
            connection,
            consumer,
            profile: profile.clone(),
            queue: key.name.clone(),
            restore_tracing,
            bindings,
            direct,
        }),
        Err(e) => {
            close(&connection, "peekmq tap failed").await;
            turn_back().await;
            Err(e)
        }
    }
}

async fn open(
    connection: &Connection,
    bindings: &[TapBinding],
    direct: bool,
) -> Result<Consumer, lapin::Error> {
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
    if direct {
        channel
            .queue_bind(
                ShortString::from(name.as_str()),
                ShortString::from(TRACE_EXCHANGE),
                ShortString::from(TRACE_DEFAULT_PUBLISH),
                QueueBindOptions::default(),
                FieldTable::default(),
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
    fn traced_messages_are_unwrapped_and_filtered_by_queue() {
        let mut props = FieldTable::default();
        props.insert(
            "content_type".into(),
            AMQPValue::LongString("application/json".into()),
        );
        props.insert("delivery_mode".into(), AMQPValue::ShortShortUInt(2));
        let mut app = FieldTable::default();
        app.insert("tenant".into(), AMQPValue::LongString("eu".into()));
        props.insert("headers".into(), AMQPValue::FieldTable(app));
        let mut trace = FieldTable::default();
        trace.insert("exchange_name".into(), AMQPValue::LongString("".into()));
        trace.insert(
            "routing_keys".into(),
            AMQPValue::FieldArray(FieldArray::from(vec![AMQPValue::LongString(
                "orders".into(),
            )])),
        );
        trace.insert("properties".into(), AMQPValue::FieldTable(props));

        let message = traced_message("orders", Some(&trace), b"hi".to_vec()).unwrap();
        assert_eq!(message.exchange, "");
        assert_eq!(message.routing_key, "orders");
        assert_eq!(
            message.properties,
            [
                ("content_type".to_string(), "application/json".to_string()),
                ("delivery_mode".to_string(), "2".to_string()),
            ]
        );
        assert_eq!(message.headers, [("tenant".to_string(), "eu".to_string())]);
        assert_eq!(message.body, b"hi");

        assert!(traced_message("invoices", Some(&trace), Vec::new()).is_none());
        assert!(traced_message("orders", None, Vec::new()).is_none());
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
        let conn = Connection::connect_uri(uri, lapin::ConnectionProperties::default())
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

        let refused = start_tap(&profile, &lone, AmqpOptions::default(), false).await;
        assert!(matches!(refused, Err(CoreError::NothingToTap)));

        let mut tap = start_tap(&profile, &key, AmqpOptions::default(), false)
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

        // `direct` copies what is sent straight to a queue through the
        // default exchange (firehose), and turns tracing off again.
        let traced = |on| async move {
            let profile = ConnectionProfile::local_default();
            let api = Api::new(&profile).unwrap();
            let v: Value = api.get("vhosts/%2F").await.unwrap();
            assert_eq!(v["tracing"], Value::Bool(on));
        };
        traced(false).await;
        let mut tap = start_tap(&profile, &lone, AmqpOptions::default(), true)
            .await
            .unwrap();
        assert!(tap.bindings.is_empty());
        traced(true).await;
        for (queue, body) in [(&key.name, "elsewhere"), (&lone.name, "direct")] {
            ch.basic_publish(
                "".into(),
                queue.as_str().into(),
                BasicPublishOptions::default(),
                body.as_bytes(),
                BasicProperties::default().with_message_id("m-1".into()),
            )
            .await
            .unwrap()
            .await
            .unwrap();
        }
        let message = tokio::time::timeout(Duration::from_secs(5), tap.next())
            .await
            .expect("a direct copy within 5 s")
            .unwrap()
            .unwrap();
        assert_eq!(message.body, b"direct");
        assert_eq!(message.routing_key, lone.name);
        assert_eq!(
            message.properties,
            [("message_id".to_string(), "m-1".to_string())]
        );
        tap.stop().await;
        traced(false).await;
        // A tap dropped without `stop` (an aborted task) turns it off too.
        let tap = start_tap(&profile, &lone, AmqpOptions::default(), true)
            .await
            .unwrap();
        traced(true).await;
        drop(tap);
        tokio::time::sleep(Duration::from_millis(500)).await;
        traced(false).await;
        let lone_count = ch
            .queue_declare(
                lone.name.as_str().into(),
                QueueDeclareOptions {
                    passive: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        assert_eq!(lone_count.message_count(), 1);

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
