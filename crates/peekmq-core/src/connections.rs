//! Client connections and their channels: lists, details and closing a
//! connection with a reason the client sees.

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::api::{Api, segment};
use crate::{ConnectionProfile, CoreError, QueueKey};

/// One row of the connection list.
#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionSummary {
    /// The broker's name for it, e.g. `10.0.0.5:51234 -> 10.0.0.1:5672`.
    pub name: String,
    /// The name the client gave itself (`connection_name`), if any.
    pub client_name: Option<String>,
    pub vhost: String,
    pub user: String,
    pub node: String,
    pub state: String,
    /// `AMQP 0-9-1`, `AMQP 1.0`, `MQTT 5-0`, …
    pub protocol: String,
    /// Client library and version, e.g. `lapin 4.13.0`.
    pub client: Option<String>,
    /// `host:port` of the client.
    pub peer: String,
    pub tls: bool,
    pub channels: u64,
    /// Bytes per second from the client.
    pub recv_rate: f64,
    /// Bytes per second to the client.
    pub send_rate: f64,
    /// Milliseconds since the Unix epoch.
    pub connected_at: Option<u64>,
}

impl ConnectionSummary {
    /// Case-insensitive match on the names, user, vhost, peer or client.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        if query.is_empty() {
            return true;
        }
        [
            Some(self.name.as_str()),
            self.client_name.as_deref(),
            Some(self.user.as_str()),
            Some(self.vhost.as_str()),
            Some(self.peer.as_str()),
            self.client.as_deref(),
        ]
        .into_iter()
        .flatten()
        .any(|field| field.to_lowercase().contains(&query))
    }
}

/// TLS facts of a connection, when it uses TLS.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TlsInfo {
    pub protocol: Option<String>,
    pub cipher: Option<String>,
    pub key_exchange: Option<String>,
    pub hash: Option<String>,
    /// The client certificate, when it presented one.
    pub peer_cert_subject: Option<String>,
    pub peer_cert_issuer: Option<String>,
    pub peer_cert_validity: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ConnectionDetail {
    pub summary: ConnectionSummary,
    pub auth_mechanism: Option<String>,
    /// Heartbeat timeout in seconds; 0 means off.
    pub heartbeat: Option<u64>,
    pub frame_max: Option<u64>,
    pub channel_max: Option<u64>,
    /// Every client property except capabilities, `(name, value)` by name.
    pub client_properties: Vec<(String, String)>,
    /// Capabilities the client announced as supported, by name.
    pub capabilities: Vec<String>,
    pub tls: Option<TlsInfo>,
    pub channels: Vec<ChannelSummary>,
}

/// One row of the channel list.
#[derive(Clone, Debug, PartialEq)]
pub struct ChannelSummary {
    /// The broker's name for it: the connection name and ` (number)`.
    pub name: String,
    pub connection: String,
    pub number: u64,
    pub vhost: String,
    pub user: String,
    pub node: String,
    pub state: String,
    /// Per-consumer prefetch limit; 0 is unlimited.
    pub prefetch: u64,
    pub consumers: u64,
    pub unacked: u64,
    pub unconfirmed: u64,
    /// Publisher confirms are on.
    pub confirm: bool,
    pub transactional: bool,
    pub publish_rate: f64,
    pub deliver_rate: f64,
    pub ack_rate: f64,
}

impl ChannelSummary {
    /// Case-insensitive match on the name, user or vhost.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.user.to_lowercase().contains(&query)
            || self.vhost.to_lowercase().contains(&query)
    }
}

/// A consumer on a channel.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChannelConsumer {
    pub tag: String,
    pub queue: QueueKey,
    pub ack_required: bool,
    pub prefetch: u64,
    pub active: bool,
    pub exclusive: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChannelDetail {
    pub summary: ChannelSummary,
    pub consumers: Vec<ChannelConsumer>,
}

// ------------------------------------------------------------ api shapes

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiConnection {
    name: String,
    vhost: String,
    user: String,
    node: String,
    state: String,
    protocol: String,
    peer_host: Option<String>,
    peer_port: Option<u64>,
    ssl: bool,
    channels: u64,
    connected_at: Option<u64>,
    user_provided_name: Option<String>,
    client_properties: Map<String, Value>,
    recv_oct_details: ApiRate,
    send_oct_details: ApiRate,
    auth_mechanism: Option<String>,
    timeout: Option<u64>,
    frame_max: Option<u64>,
    channel_max: Option<u64>,
    ssl_protocol: Option<String>,
    ssl_cipher: Option<String>,
    ssl_key_exchange: Option<String>,
    ssl_hash: Option<String>,
    peer_cert_subject: Option<String>,
    peer_cert_issuer: Option<String>,
    peer_cert_validity: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiRate {
    rate: f64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiChannel {
    name: String,
    number: u64,
    vhost: String,
    user: String,
    node: String,
    state: String,
    prefetch_count: u64,
    consumer_count: u64,
    messages_unacknowledged: u64,
    messages_unconfirmed: u64,
    confirm: bool,
    transactional: bool,
    connection_details: ApiConnectionRef,
    message_stats: ApiChannelStats,
    consumer_details: Vec<ApiConsumer>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiConnectionRef {
    name: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiChannelStats {
    publish_details: ApiRate,
    deliver_get_details: ApiRate,
    ack_details: ApiRate,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiConsumer {
    consumer_tag: String,
    queue: ApiQueueRef,
    ack_required: bool,
    prefetch_count: u64,
    active: bool,
    exclusive: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiQueueRef {
    name: String,
    vhost: String,
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|v| !v.is_empty())
}

impl From<&ApiConnection> for ConnectionSummary {
    fn from(c: &ApiConnection) -> Self {
        let props = &c.client_properties;
        let text = |key: &str| props.get(key).map(show).filter(|v| !v.is_empty());
        let client = match (text("product"), text("version")) {
            (Some(product), Some(version)) => Some(format!("{product} {version}")),
            (product, _) => product,
        };
        let peer = match (&c.peer_host, c.peer_port) {
            (Some(host), Some(port)) => format!("{host}:{port}"),
            (Some(host), None) => host.clone(),
            _ => String::new(),
        };
        Self {
            name: c.name.clone(),
            client_name: non_empty(c.user_provided_name.clone())
                .or_else(|| text("connection_name")),
            vhost: c.vhost.clone(),
            user: c.user.clone(),
            node: c.node.clone(),
            state: c.state.clone(),
            protocol: c.protocol.clone(),
            client,
            peer,
            tls: c.ssl,
            channels: c.channels,
            recv_rate: c.recv_oct_details.rate,
            send_rate: c.send_oct_details.rate,
            connected_at: c.connected_at,
        }
    }
}

impl From<&ApiChannel> for ChannelSummary {
    fn from(c: &ApiChannel) -> Self {
        Self {
            name: c.name.clone(),
            connection: c.connection_details.name.clone(),
            number: c.number,
            vhost: c.vhost.clone(),
            user: c.user.clone(),
            node: c.node.clone(),
            state: c.state.clone(),
            prefetch: c.prefetch_count,
            consumers: c.consumer_count,
            unacked: c.messages_unacknowledged,
            unconfirmed: c.messages_unconfirmed,
            confirm: c.confirm,
            transactional: c.transactional,
            publish_rate: c.message_stats.publish_details.rate,
            deliver_rate: c.message_stats.deliver_get_details.rate,
            ack_rate: c.message_stats.ack_details.rate,
        }
    }
}

fn build_connection(c: ApiConnection, channels: &[ApiChannel]) -> ConnectionDetail {
    let summary = ConnectionSummary::from(&c);
    let mut client_properties: Vec<(String, String)> = c
        .client_properties
        .iter()
        .filter(|(k, _)| k.as_str() != "capabilities")
        .map(|(k, v)| (k.clone(), show(v)))
        .collect();
    client_properties.sort();
    let mut capabilities: Vec<String> = c
        .client_properties
        .get("capabilities")
        .and_then(Value::as_object)
        .map(|caps| {
            caps.iter()
                .filter(|(_, v)| v.as_bool() == Some(true))
                .map(|(k, _)| k.clone())
                .collect()
        })
        .unwrap_or_default();
    capabilities.sort();
    let tls = c.ssl.then(|| TlsInfo {
        protocol: non_empty(c.ssl_protocol),
        cipher: non_empty(c.ssl_cipher),
        key_exchange: non_empty(c.ssl_key_exchange),
        hash: non_empty(c.ssl_hash),
        peer_cert_subject: non_empty(c.peer_cert_subject),
        peer_cert_issuer: non_empty(c.peer_cert_issuer),
        peer_cert_validity: non_empty(c.peer_cert_validity),
    });
    let mut channels: Vec<ChannelSummary> = channels.iter().map(ChannelSummary::from).collect();
    channels.sort_by_key(|c| c.number);
    ConnectionDetail {
        summary,
        auth_mechanism: non_empty(c.auth_mechanism),
        heartbeat: c.timeout,
        frame_max: c.frame_max,
        channel_max: c.channel_max,
        client_properties,
        capabilities,
        tls,
        channels,
    }
}

fn build_channel(c: &ApiChannel) -> ChannelDetail {
    let mut consumers: Vec<ChannelConsumer> = c
        .consumer_details
        .iter()
        .map(|k| ChannelConsumer {
            tag: k.consumer_tag.clone(),
            queue: QueueKey {
                vhost: k.queue.vhost.clone(),
                name: k.queue.name.clone(),
            },
            ack_required: k.ack_required,
            prefetch: k.prefetch_count,
            active: k.active,
            exclusive: k.exclusive,
        })
        .collect();
    consumers.sort_by(|a, b| a.tag.cmp(&b.tag));
    ChannelDetail {
        summary: ChannelSummary::from(c),
        consumers,
    }
}

// ------------------------------------------------------------ http access

const CONNECTION_COLUMNS: &str = "name,vhost,user,node,state,protocol,peer_host,peer_port,ssl,\
channels,connected_at,user_provided_name,client_properties,\
recv_oct_details.rate,send_oct_details.rate";

const CHANNEL_COLUMNS: &str = "name,number,vhost,user,node,state,prefetch_count,consumer_count,\
messages_unacknowledged,messages_unconfirmed,confirm,transactional,connection_details.name,\
message_stats.publish_details.rate,message_stats.deliver_get_details.rate,\
message_stats.ack_details.rate";

/// Every client connection, by vhost, then name.
pub(crate) async fn fetch_connections(
    profile: &ConnectionProfile,
) -> Result<Vec<ConnectionSummary>, CoreError> {
    let rows: Vec<ApiConnection> = Api::new(profile)?
        .get(&format!("connections?columns={CONNECTION_COLUMNS}"))
        .await?;
    let mut list: Vec<ConnectionSummary> = rows.iter().map(ConnectionSummary::from).collect();
    list.sort_by(|a, b| a.vhost.cmp(&b.vhost).then_with(|| a.name.cmp(&b.name)));
    Ok(list)
}

/// Every channel, by connection, then number.
pub(crate) async fn fetch_channels(
    profile: &ConnectionProfile,
) -> Result<Vec<ChannelSummary>, CoreError> {
    let rows: Vec<ApiChannel> = Api::new(profile)?
        .get(&format!("channels?columns={CHANNEL_COLUMNS}"))
        .await?;
    let mut list: Vec<ChannelSummary> = rows.iter().map(ChannelSummary::from).collect();
    list.sort_by(|a, b| {
        a.connection
            .cmp(&b.connection)
            .then_with(|| a.number.cmp(&b.number))
    });
    Ok(list)
}

/// Reads one connection with its channels.
pub async fn load_connection_detail(
    profile: &ConnectionProfile,
    name: &str,
) -> Result<ConnectionDetail, CoreError> {
    let api = Api::new(profile)?;
    let path = format!("connections/{}", segment(name));
    if !api.exists(&path).await? {
        return Err(CoreError::ConnectionMissing(name.to_string()));
    }
    let connection: ApiConnection = api.get(&path).await?;
    let channels: Vec<ApiChannel> = api.get(&format!("{path}/channels")).await?;
    Ok(build_connection(connection, &channels))
}

/// Reads one channel with its consumers.
pub async fn load_channel_detail(
    profile: &ConnectionProfile,
    name: &str,
) -> Result<ChannelDetail, CoreError> {
    let api = Api::new(profile)?;
    let path = format!("channels/{}", segment(name));
    if !api.exists(&path).await? {
        return Err(CoreError::ChannelMissing(name.to_string()));
    }
    let channel: ApiChannel = api.get(&path).await?;
    Ok(build_channel(&channel))
}

/// Why a close reason cannot be sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum CloseReasonError {
    /// The Management API reads the `X-Reason` header as Latin-1 bytes, so
    /// anything outside printable ASCII would reach the client garbled.
    #[error("the reason can only use ASCII letters, digits and punctuation")]
    NotAscii,
    #[error("the reason is too long (at most {MAX_REASON} characters)")]
    TooLong,
}

/// AMQP's close frame carries the reason as a short string (255 bytes);
/// the broker adds its own prefix, so keep well under that.
pub const MAX_REASON: usize = 200;

/// Checks a close reason before anything is sent.
pub fn validate_close_reason(reason: &str) -> Result<(), CloseReasonError> {
    let reason = reason.trim();
    if !reason.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
        return Err(CloseReasonError::NotAscii);
    }
    if reason.len() > MAX_REASON {
        return Err(CloseReasonError::TooLong);
    }
    Ok(())
}

/// Closes a client connection. The broker sends `reason` to the client in
/// the close frame; an empty reason sends the broker's default text.
pub async fn close_connection(
    profile: &ConnectionProfile,
    name: &str,
    reason: &str,
) -> Result<(), CoreError> {
    validate_close_reason(reason)?;
    let reason = reason.trim();
    Api::new(profile)?
        .delete_with_reason(
            &format!("connections/{}", segment(name)),
            Some(reason).filter(|r| !r.is_empty()),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn connection(value: Value) -> ApiConnection {
        serde_json::from_value(value).unwrap()
    }

    fn channel(value: Value) -> ApiChannel {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn connection_summary_and_detail() {
        let c = connection(json!({
            "name": "10.0.0.5:51234 -> 10.0.0.1:5672", "vhost": "/", "user": "app",
            "node": "rabbit@a", "state": "running", "protocol": "AMQP 0-9-1",
            "peer_host": "10.0.0.5", "peer_port": 51234, "ssl": true, "channels": 2,
            "connected_at": 1797411979263u64, "user_provided_name": "",
            "client_properties": {
                "product": "lapin", "version": "4.13.0", "connection_name": "billing",
                "capabilities": {"basic.nack": true, "connection.blocked": false}
            },
            "recv_oct_details": {"rate": 22.5}, "send_oct_details": {"rate": 19.0},
            "auth_mechanism": "PLAIN", "timeout": 60, "ssl_protocol": "tlsv1.3",
            "ssl_cipher": "aes_256_gcm", "peer_cert_subject": null
        }));
        let s = ConnectionSummary::from(&c);
        assert_eq!(s.client.as_deref(), Some("lapin 4.13.0"));
        assert_eq!(s.client_name.as_deref(), Some("billing"));
        assert_eq!(s.peer, "10.0.0.5:51234");
        assert_eq!(s.recv_rate, 22.5);
        assert!(s.matches("BILL"));
        assert!(s.matches("lapin"));
        assert!(!s.matches("orders"));

        let d = build_connection(
            c,
            &[
                channel(json!({"name": "x (2)", "number": 2})),
                channel(json!({"name": "x (1)", "number": 1})),
            ],
        );
        assert_eq!(d.capabilities, ["basic.nack"]);
        assert!(d.client_properties.iter().all(|(k, _)| k != "capabilities"));
        assert_eq!(
            d.client_properties[0],
            ("connection_name".to_string(), "billing".to_string())
        );
        let tls = d.tls.expect("tls");
        assert_eq!(tls.protocol.as_deref(), Some("tlsv1.3"));
        assert_eq!(tls.peer_cert_subject, None);
        assert_eq!(d.channels[0].number, 1);
        assert_eq!(d.heartbeat, Some(60));
    }

    #[test]
    fn plain_connection_has_no_tls_and_prefers_user_provided_name() {
        let c = connection(json!({
            "name": "c", "ssl": false, "user_provided_name": "given",
            "client_properties": {"connection_name": "other", "product": "pika"}
        }));
        let d = build_connection(c, &[]);
        assert!(d.tls.is_none());
        assert_eq!(d.summary.client_name.as_deref(), Some("given"));
        assert_eq!(d.summary.client.as_deref(), Some("pika"));
        assert_eq!(d.summary.peer, "");
    }

    #[test]
    fn close_reasons_must_be_short_printable_ascii() {
        assert_eq!(validate_close_reason(""), Ok(()));
        assert_eq!(validate_close_reason("  deploy #42: restart  "), Ok(()));
        assert_eq!(
            validate_close_reason("bakım"),
            Err(CloseReasonError::NotAscii)
        );
        assert_eq!(
            validate_close_reason("a\nb"),
            Err(CloseReasonError::NotAscii)
        );
        assert_eq!(
            validate_close_reason(&"x".repeat(MAX_REASON + 1)),
            Err(CloseReasonError::TooLong)
        );
    }

    #[test]
    fn channel_detail_with_consumers() {
        let c = channel(json!({
            "name": "c (1)", "number": 1, "vhost": "/", "prefetch_count": 10,
            "consumer_count": 2, "messages_unacknowledged": 3, "confirm": true,
            "connection_details": {"name": "c"},
            "message_stats": {"publish_details": {"rate": 4.0}, "ack_details": {"rate": 1.5}},
            "consumer_details": [
                {"consumer_tag": "b", "queue": {"name": "orders", "vhost": "/"},
                 "ack_required": true, "prefetch_count": 10, "active": true},
                {"consumer_tag": "a", "queue": {"name": "audit", "vhost": "/"}}
            ]
        }));
        let d = build_channel(&c);
        assert_eq!(d.summary.connection, "c");
        assert_eq!(d.summary.publish_rate, 4.0);
        assert_eq!(d.summary.deliver_rate, 0.0);
        assert_eq!(d.summary.ack_rate, 1.5);
        assert!(d.summary.confirm);
        assert_eq!(d.consumers[0].tag, "a");
        assert_eq!(d.consumers[1].queue.name, "orders");
        assert!(d.summary.matches("c (1"));
    }
}
