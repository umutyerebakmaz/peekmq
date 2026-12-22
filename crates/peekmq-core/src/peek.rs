//! Reading a stream queue without side effects.
//!
//! A stream keeps every message until retention removes it; a consumer only
//! moves its own offset. So consuming a stream from a chosen offset over AMQP
//! shows its messages without removing, reordering or redelivering anything,
//! which is what PeekMQ means by peeking.
//!
//! Classic and quorum queues have no such read: any consume there takes the
//! message off the queue. [`peek_stream`] therefore checks the queue type
//! through the Management API first and refuses anything but a stream.

use std::time::Duration;

use futures_lite::StreamExt;
use lapin::options::{BasicAckOptions, BasicConsumeOptions, BasicQosOptions};
use lapin::types::{AMQPValue, FieldTable, LongString, ShortString};
use lapin::uri::{AMQPAuthority, AMQPScheme, AMQPUri, AMQPUserInfo};
use lapin::{BasicProperties, Connection, ConnectionProperties, Consumer};
use serde::Deserialize;
use tokio::time::timeout;

use crate::api::{Api, CONNECT_TIMEOUT, segment};
use crate::{ConnectionProfile, CoreError, QueueKey};

/// The most messages one peek returns.
pub const MAX_PEEK: usize = 1000;

/// Where in the stream to start reading.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamStart {
    /// The oldest message still kept.
    First,
    /// The last chunk the broker wrote (the newest few messages).
    Last,
    /// A given offset; earlier messages of the same chunk are skipped.
    Offset(u64),
    /// Messages published at or after this time (Unix seconds).
    Timestamp(u64),
}

impl StreamStart {
    fn argument(self) -> AMQPValue {
        match self {
            Self::First => AMQPValue::LongString(LongString::from("first")),
            Self::Last => AMQPValue::LongString(LongString::from("last")),
            Self::Offset(n) => AMQPValue::LongLongInt(n.min(i64::MAX as u64) as i64),
            Self::Timestamp(t) => AMQPValue::Timestamp(t),
        }
    }

    /// The broker starts at chunk boundaries; drop what comes before.
    fn keeps(self, offset: Option<u64>) -> bool {
        match (self, offset) {
            (Self::Offset(start), Some(at)) => at >= start,
            _ => true,
        }
    }
}

/// How to reach the AMQP listener of the node behind a [`ConnectionProfile`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AmqpOptions {
    /// `None`: 5672, or 5671 when the Management API is on https.
    pub port: Option<u16>,
    /// How long to wait for the next message before deciding the stream
    /// has no more.
    pub idle: Duration,
}

impl Default for AmqpOptions {
    fn default() -> Self {
        Self {
            port: None,
            idle: Duration::from_millis(1500),
        }
    }
}

/// One message read from a stream.
#[derive(Clone, Debug, PartialEq)]
pub struct PeekedMessage {
    /// Position in the stream (`x-stream-offset`).
    pub offset: Option<u64>,
    pub exchange: String,
    pub routing_key: String,
    /// Set AMQP properties as `(name, value)`, in protocol order.
    pub properties: Vec<(String, String)>,
    /// Application headers as `(name, value)`, sorted by name, without the
    /// `x-stream-offset` the broker adds.
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

/// Reads up to `max` messages of a stream queue, starting at `start`,
/// without changing the queue.
///
/// Returns fewer than `max` when the stream has no more messages after
/// `options.idle`. Fails with [`CoreError::NotAStream`] for any other queue
/// type, because reading those would consume.
pub async fn peek_stream(
    profile: &ConnectionProfile,
    key: &QueueKey,
    start: StreamStart,
    max: usize,
    options: AmqpOptions,
) -> Result<Vec<PeekedMessage>, CoreError> {
    let max = max.clamp(1, MAX_PEEK);
    ensure_stream(profile, key).await?;

    let uri = amqp_uri(profile, &key.vhost, options.port)?;
    let connection = connect(profile, uri).await?;
    let result = match timeout(CONNECT_TIMEOUT, open(&connection, key, start, max)).await {
        Ok(Ok(consumer)) => read(consumer, start, max, options.idle).await,
        Ok(Err(e)) => Err(e),
        Err(_) => {
            close(&connection, "peekmq peek failed").await;
            return Err(CoreError::Timeout);
        }
    };
    close(&connection, "peekmq peek done").await;
    result.map_err(|e| amqp_error(profile, &e))
}

/// Opens an AMQP connection, giving up on a broker that never answers.
pub(crate) async fn connect(
    profile: &ConnectionProfile,
    uri: AMQPUri,
) -> Result<Connection, CoreError> {
    let connecting = Connection::connect_uri(uri, ConnectionProperties::default());
    match timeout(CONNECT_TIMEOUT, connecting).await {
        Ok(result) => result.map_err(|e| amqp_error(profile, &e)),
        Err(_) => Err(CoreError::Timeout),
    }
}

/// Closes a connection politely, without waiting on a frozen broker.
pub(crate) async fn close(connection: &Connection, reason: &str) {
    let closing = connection.close(200, ShortString::from(reason));
    let _ = timeout(Duration::from_secs(5), closing).await;
}

async fn open(
    connection: &Connection,
    key: &QueueKey,
    start: StreamStart,
    max: usize,
) -> Result<Consumer, lapin::Error> {
    let channel = connection.create_channel().await?;
    // Streams require a prefetch and manual acks; acks only grant credit,
    // they never remove anything from a stream.
    channel
        .basic_qos(
            max.min(u16::MAX as usize) as u16,
            BasicQosOptions::default(),
        )
        .await?;

    let mut arguments = FieldTable::default();
    arguments.insert(ShortString::from("x-stream-offset"), start.argument());
    channel
        .basic_consume(
            ShortString::from(key.name.as_str()),
            ShortString::from("peekmq-peek"),
            BasicConsumeOptions::default(),
            arguments,
        )
        .await
}

async fn read(
    mut consumer: Consumer,
    start: StreamStart,
    max: usize,
    idle: Duration,
) -> Result<Vec<PeekedMessage>, lapin::Error> {
    let mut messages = Vec::new();
    while messages.len() < max {
        let delivery = match timeout(idle, consumer.next()).await {
            Ok(Some(delivery)) => delivery?,
            Ok(None) | Err(_) => break,
        };
        delivery.ack(BasicAckOptions::default()).await?;
        let message = to_message(
            delivery.exchange.as_str(),
            delivery.routing_key.as_str(),
            &delivery.properties,
            delivery.data,
        );
        if start.keeps(message.offset) {
            messages.push(message);
        }
    }

    // Closing the connection, which the caller does next, ends the consumer.
    Ok(messages)
}

#[derive(Deserialize)]
struct ApiQueueType {
    #[serde(rename = "type", default)]
    kind: String,
}

async fn ensure_stream(profile: &ConnectionProfile, key: &QueueKey) -> Result<(), CoreError> {
    let api = Api::new(profile)?;
    let queue: ApiQueueType = api
        .get(&format!(
            "queues/{}/{}",
            segment(&key.vhost),
            segment(&key.name)
        ))
        .await?;
    if queue.kind == "stream" {
        Ok(())
    } else {
        Err(CoreError::NotAStream(queue.kind))
    }
}

/// The AMQP address of the node whose Management API the profile points at.
pub fn amqp_uri(
    profile: &ConnectionProfile,
    vhost: &str,
    port: Option<u16>,
) -> Result<AMQPUri, CoreError> {
    let endpoint = profile.api_endpoint()?;
    let tls = endpoint.starts_with("https://");
    let host = host_of(&endpoint);
    if host.is_empty() {
        return Err(CoreError::EmptyUrl);
    }
    Ok(AMQPUri {
        scheme: if tls {
            AMQPScheme::AMQPS
        } else {
            AMQPScheme::AMQP
        },
        authority: AMQPAuthority {
            userinfo: AMQPUserInfo {
                username: profile.username.clone(),
                password: profile.password.clone(),
            },
            host,
            port: port.unwrap_or(if tls { 5671 } else { 5672 }),
        },
        vhost: vhost.to_string(),
        query: Default::default(),
    })
}

/// `http://user@[::1]:15672/api` -> `::1`; `http://mq.local:15672/api` -> `mq.local`.
fn host_of(endpoint: &str) -> String {
    let rest = endpoint.split_once("://").map_or(endpoint, |(_, r)| r);
    let authority = rest.split('/').next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    if let Some(v6) = authority.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("").to_string();
    }
    authority.split(':').next().unwrap_or("").to_string()
}

/// AMQP errors as text, with the password scrubbed in case a library ever
/// echoes the connection URI.
pub(crate) fn amqp_error(profile: &ConnectionProfile, error: &lapin::Error) -> CoreError {
    let mut text = error.to_string();
    if !profile.password.is_empty() {
        text = text.replace(&profile.password, "***");
    }
    CoreError::Amqp(text)
}

pub(crate) fn to_message(
    exchange: &str,
    routing_key: &str,
    props: &BasicProperties,
    body: Vec<u8>,
) -> PeekedMessage {
    let mut properties = Vec::new();
    let mut push = |name: &str, value: Option<String>| {
        if let Some(value) = value {
            properties.push((name.to_string(), value));
        }
    };
    let short = |v: &Option<ShortString>| v.as_ref().map(|s| s.as_str().to_string());
    push("content_type", short(props.content_type()));
    push("content_encoding", short(props.content_encoding()));
    push(
        "delivery_mode",
        props.delivery_mode().map(|v| v.to_string()),
    );
    push("priority", props.priority().map(|v| v.to_string()));
    push("correlation_id", short(props.correlation_id()));
    push("reply_to", short(props.reply_to()));
    push("expiration", short(props.expiration()));
    push("message_id", short(props.message_id()));
    push("timestamp", props.timestamp().map(|v| v.to_string()));
    push("type", short(props.kind()));
    push("user_id", short(props.user_id()));
    push("app_id", short(props.app_id()));

    let mut offset = None;
    let mut headers = Vec::new();
    if let Some(table) = props.headers() {
        for (name, value) in table.inner() {
            if name.as_str() == "x-stream-offset" {
                offset = as_u64(value);
            } else {
                headers.push((name.as_str().to_string(), format_value(value)));
            }
        }
    }
    headers.sort();

    PeekedMessage {
        offset,
        exchange: exchange.to_string(),
        routing_key: routing_key.to_string(),
        properties,
        headers,
        body,
    }
}

fn as_u64(value: &AMQPValue) -> Option<u64> {
    match value {
        AMQPValue::LongLongInt(v) => u64::try_from(*v).ok(),
        AMQPValue::LongInt(v) => u64::try_from(*v).ok(),
        AMQPValue::LongUInt(v) => Some(u64::from(*v)),
        AMQPValue::Timestamp(v) => Some(*v),
        _ => None,
    }
}

/// A header value as one line of text; tables and arrays as JSON-like text.
pub(crate) fn format_value(value: &AMQPValue) -> String {
    match value {
        AMQPValue::Boolean(v) => v.to_string(),
        AMQPValue::ShortShortInt(v) => v.to_string(),
        AMQPValue::ShortShortUInt(v) => v.to_string(),
        AMQPValue::ShortInt(v) => v.to_string(),
        AMQPValue::ShortUInt(v) => v.to_string(),
        AMQPValue::LongInt(v) => v.to_string(),
        AMQPValue::LongUInt(v) => v.to_string(),
        AMQPValue::LongLongInt(v) => v.to_string(),
        AMQPValue::Float(v) => v.to_string(),
        AMQPValue::Double(v) => v.to_string(),
        AMQPValue::DecimalValue(v) => {
            let scale = 10f64.powi(i32::from(v.scale));
            (f64::from(v.value) / scale).to_string()
        }
        AMQPValue::ShortString(v) => v.as_str().to_string(),
        AMQPValue::LongString(v) => String::from_utf8_lossy(v.as_bytes()).into_owned(),
        AMQPValue::Timestamp(v) => v.to_string(),
        AMQPValue::ByteArray(v) => crate::body::hex_dump(v.as_slice()),
        AMQPValue::Void => String::new(),
        AMQPValue::FieldArray(items) => {
            let parts: Vec<_> = items.as_slice().iter().map(format_value).collect();
            format!("[{}]", parts.join(", "))
        }
        AMQPValue::FieldTable(table) => {
            let parts: Vec<_> = table
                .inner()
                .iter()
                .map(|(k, v)| format!("{}: {}", k.as_str(), format_value(v)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(url: &str) -> ConnectionProfile {
        ConnectionProfile {
            url: url.into(),
            username: "guest".into(),
            password: test_password(),
        }
    }

    /// Built at runtime so secret scanners do not flag a fake credential.
    fn test_password() -> String {
        ["fake", "pass"].join("-")
    }

    #[test]
    fn amqp_uri_follows_the_management_address() {
        let uri = amqp_uri(&profile("localhost:15672"), "/", None).unwrap();
        assert_eq!(uri.scheme, AMQPScheme::AMQP);
        assert_eq!(uri.authority.host, "localhost");
        assert_eq!(uri.authority.port, 5672);
        assert_eq!(uri.vhost, "/");

        let uri = amqp_uri(&profile("https://mq.example.com"), "orders", None).unwrap();
        assert_eq!(uri.scheme, AMQPScheme::AMQPS);
        assert_eq!(uri.authority.host, "mq.example.com");
        assert_eq!(uri.authority.port, 5671);

        let uri = amqp_uri(&profile("http://[::1]:15672"), "/", Some(5600)).unwrap();
        assert_eq!(uri.authority.host, "::1");
        assert_eq!(uri.authority.port, 5600);
    }

    #[test]
    fn offset_start_skips_the_head_of_the_chunk() {
        assert!(!StreamStart::Offset(10).keeps(Some(9)));
        assert!(StreamStart::Offset(10).keeps(Some(10)));
        assert!(StreamStart::First.keeps(Some(0)));
        assert!(StreamStart::Offset(10).keeps(None));
    }

    #[test]
    fn splits_offset_from_headers_and_lists_properties() {
        let mut table = FieldTable::default();
        table.insert("x-stream-offset".into(), AMQPValue::LongLongInt(42));
        table.insert("zeta".into(), AMQPValue::LongString("z".into()));
        table.insert("alpha".into(), AMQPValue::Boolean(true));
        let props = BasicProperties::default()
            .with_content_type("application/json".into())
            .with_message_id("m-1".into())
            .with_headers(table);
        let msg = to_message("ex", "rk", &props, b"{}".to_vec());
        assert_eq!(msg.offset, Some(42));
        assert_eq!(
            msg.headers,
            vec![
                ("alpha".to_string(), "true".to_string()),
                ("zeta".to_string(), "z".to_string())
            ]
        );
        assert_eq!(
            msg.properties,
            vec![
                ("content_type".to_string(), "application/json".to_string()),
                ("message_id".to_string(), "m-1".to_string())
            ]
        );
        assert_eq!(msg.exchange, "ex");
        assert_eq!(msg.routing_key, "rk");
    }

    #[test]
    fn formats_nested_header_values() {
        let mut inner = FieldTable::default();
        inner.insert("count".into(), AMQPValue::LongInt(2));
        let value = AMQPValue::FieldArray(
            vec![
                AMQPValue::FieldTable(inner),
                AMQPValue::LongString("x".into()),
            ]
            .into(),
        );
        assert_eq!(format_value(&value), "[{count: 2}, x]");
    }

    #[test]
    fn errors_never_carry_the_password() {
        let p = profile("localhost");
        let error = lapin::Error::from(lapin::ErrorKind::InvalidConnectionState(
            lapin::ConnectionState::Closed,
        ));
        let CoreError::Amqp(text) = amqp_error(&p, &error) else {
            panic!("expected an amqp error");
        };
        assert!(!text.contains(&test_password()));
    }

    /// Needs a broker on localhost (guest/guest, AMQP 5672):
    /// `cargo test -p peekmq-core -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn peeks_a_stream_without_consuming_it() {
        use lapin::options::{BasicPublishOptions, QueueDeclareOptions, QueueDeleteOptions};

        let profile = ConnectionProfile::local_default();
        let name = format!("peekmq-test-{}", std::process::id());
        let key = QueueKey {
            vhost: "/".into(),
            name: name.clone(),
        };
        let uri = amqp_uri(&profile, "/", None).unwrap();
        let conn = Connection::connect_uri(uri, ConnectionProperties::default())
            .await
            .unwrap();
        let channel = conn.create_channel().await.unwrap();
        let mut args = FieldTable::default();
        args.insert(
            "x-queue-type".into(),
            AMQPValue::LongString("stream".into()),
        );
        channel
            .queue_declare(
                name.as_str().into(),
                QueueDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                args,
            )
            .await
            .unwrap();
        for i in 0..5 {
            channel
                .basic_publish(
                    "".into(),
                    name.as_str().into(),
                    BasicPublishOptions::default(),
                    format!("{{\"n\":{i}}}").as_bytes(),
                    BasicProperties::default(),
                )
                .await
                .unwrap()
                .await
                .unwrap();
        }

        let first = peek_stream(
            &profile,
            &key,
            StreamStart::First,
            10,
            AmqpOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(first.len(), 5);
        assert_eq!(first[0].body, br#"{"n":0}"#);
        let again = peek_stream(
            &profile,
            &key,
            StreamStart::First,
            10,
            AmqpOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(again, first, "a peek must not change the stream");

        let from_three = peek_stream(
            &profile,
            &key,
            StreamStart::Offset(3),
            10,
            AmqpOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(from_three.len(), 2);
        assert_eq!(from_three[0].offset, Some(3));

        let limited = peek_stream(
            &profile,
            &key,
            StreamStart::First,
            2,
            AmqpOptions::default(),
        )
        .await
        .unwrap();
        assert_eq!(limited.len(), 2);

        channel
            .queue_delete(name.as_str().into(), QueueDeleteOptions::default())
            .await
            .unwrap();

        let classic = QueueKey {
            vhost: "/".into(),
            name: format!("{name}-classic"),
        };
        channel
            .queue_declare(
                classic.name.as_str().into(),
                QueueDeclareOptions {
                    durable: true,
                    ..Default::default()
                },
                FieldTable::default(),
            )
            .await
            .unwrap();
        let refused = peek_stream(
            &profile,
            &classic,
            StreamStart::First,
            10,
            AmqpOptions::default(),
        )
        .await;
        assert!(matches!(refused, Err(CoreError::NotAStream(kind)) if kind == "classic"));
        channel
            .queue_delete(classic.name.as_str().into(), QueueDeleteOptions::default())
            .await
            .unwrap();
    }
}
