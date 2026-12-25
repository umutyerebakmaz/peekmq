//! Broker access layer for PeekMQ.
//!
//! This crate knows nothing about the UI: it talks to RabbitMQ through the
//! Management HTTP API and returns plain data types the app renders.

mod access;
mod actions;
mod amqp_address;
mod api;
mod bindings;
pub mod body;
mod cluster;
mod connections;
mod dead_letters;
mod detail;
mod exchanges;
pub mod export;
mod features;
mod live;
mod messages;
mod moving;
mod overview;
mod peek;
mod policies;
mod queue_history;
mod queues;
mod replicas;
mod routing;
mod tap;

pub use access::{
    AccessData, AccessInputError, KNOWN_USER_TAGS, LimitKind, LimitTarget, Limits, Permission,
    TopicPermission, UserInfo, UserInput, VhostInfo, VhostInput, clean_tags, clear_permission,
    clear_topic_permission, delete_user, delete_vhost, load_access, restart_vhost, save_user,
    save_vhost, set_limit, set_permission, set_topic_permission, set_vhost_tracing,
};
pub use actions::{
    NewQueue, QueueInputError, QueueType, create_queue, delete_queue, list_vhosts, purge_queue,
};
pub use amqp_address::{AmqpAddress, amqp_uri};
pub use bindings::{
    BindingInputError, ExchangeRef, NewBinding, add_binding, list_exchanges, remove_binding,
};
pub use cluster::ClusterSummary;
pub use connections::{
    ChannelConsumer, ChannelDetail, ChannelSummary, CloseReasonError, ConnectionDetail,
    ConnectionSummary, MAX_REASON, TlsInfo, close_connection, load_channel_detail,
    load_connection_detail, validate_close_reason,
};
pub use dead_letters::{
    DeadLetterQueue, Death, DeathReason, HeldMessage, Hold, MAX_HOLD, Resend, hold_messages,
    load_dead_letter_queues,
};
pub use detail::{BindingInfo, ConsumerInfo, QueueDetail, QueueKey, load_queue_detail};
pub use exchanges::{
    DestinationKind, ExchangeBinding, ExchangeDetail, ExchangeInputError, ExchangeKey,
    ExchangeSummary, NewExchange, create_exchange, delete_exchange, list_exchange_types,
    load_exchange_detail,
};
pub use features::{
    ALTERNATE_EXCHANGE, ArgumentUnit, ExchangeFeatureSource, FeatureDetail, FeatureSource,
    QueueFeature, exchange_features, queue_features,
};
pub use live::{ClusterPulse, QueuePulse, watch_cluster, watch_queue};
pub use messages::{
    MAX_GET, MessageInputError, OutgoingMessage, PayloadEncoding, ReadMessage, TRUNCATE_BYTES,
    get_messages, publish_message,
};
pub use moving::{MoveInputError, move_messages, shovel_available, shovel_name, validate_move};
pub use overview::{
    BrokerOverview, Churn, ChurnStat, DefinitionKind, DefinitionsError, ImportCount, ImportPlan,
    Listener, MessageRateKind, NodeInfo, WebContext, export_definitions, import_definitions,
    parse_definitions, plan_import,
};
pub use peek::{MAX_PEEK, PeekedMessage, StreamStart, peek_stream};
pub use policies::{
    ApplyTo, ClusterSettings, DeprecatedFeature, FeatureFlag, PolicyInfo, PolicyInput,
    PolicyInputError, PolicyKind, delete_policy, enable_feature_flag, load_cluster_settings,
    load_policies, save_policy, set_cluster_name,
};
pub use queue_history::{LengthSample, MAX_QUEUE_HISTORY_SECS, QueueHistory, RateSample};
pub use queues::{QueueHealth, QueueSummary, Totals, VhostGroup, group_by_vhost, heat};
pub use replicas::{
    QueueReplicas, Replica, StreamConsumer, StreamInfo, StreamPublisher, load_replicas,
};
pub use routing::{NodeKind, Route, RouteKind, RouteNode, RoutingMap, load_routing};
pub use tap::{TAP_BACKLOG, Tap, TapBinding, start_tap, tap_bindings};

use rabbitmq_http_client::responses::Overview;

/// Where and how to reach one RabbitMQ node's Management API.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConnectionProfile {
    /// Management UI address as the user typed it, e.g. `http://localhost:15672`.
    pub url: String,
    pub username: String,
    pub password: String,
    /// Where AMQP is, as the user typed it; empty when it is where the
    /// Management API is. See [`ConnectionProfile::amqp_address`].
    pub amqp: String,
}

impl ConnectionProfile {
    /// The local default RabbitMQ ships with (`guest` only works from localhost).
    pub fn local_default() -> Self {
        Self {
            url: "http://localhost:15672".into(),
            username: "guest".into(),
            password: "guest".into(),
            amqp: String::new(),
        }
    }

    /// The HTTP API endpoint for this profile, always ending in `/api`.
    pub fn api_endpoint(&self) -> Result<String, CoreError> {
        api_endpoint(&self.url)
    }

    /// The Management address with its scheme, without `/api` and without any
    /// credentials typed into it: `https://mq.example.com:15671`.
    pub fn address(&self) -> Result<String, CoreError> {
        let endpoint = self.api_endpoint()?;
        let (scheme, rest) = endpoint.split_once("://").unwrap_or(("http", &endpoint));
        let rest = rest.trim_end_matches("/api");
        let (authority, path) = match rest.find('/') {
            Some(at) => rest.split_at(at),
            None => (rest, ""),
        };
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        Ok(format!("{scheme}://{host}{path}"))
    }

    /// `host:port` of the Management API, for display. Never includes credentials.
    pub fn display_address(&self) -> String {
        let address = self.address().unwrap_or_default();
        let host = address.split_once("://").map_or("", |(_, rest)| rest);
        host.to_string()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CoreError {
    #[error("address is empty")]
    EmptyUrl,
    #[error("address must start with http:// or https://")]
    UnsupportedScheme,
    /// The broker's own reason, or a transport error. Shown as is.
    #[error("{0}")]
    Http(String),
    /// The broker accepted a request, or a connection, and never answered.
    #[error("the broker did not answer in time")]
    Timeout,
    /// As [`CoreError::Timeout`], but for a change, which may have been made.
    #[error("the broker did not answer in time; the change may still have been made")]
    ActionTimeout,
    #[error("invalid input: {0}")]
    Input(#[from] QueueInputError),
    #[error("a queue named \"{}\" already exists in {}", .0.name, .0.vhost)]
    QueueExists(QueueKey),
    #[error("no queue named \"{}\" in {}", .0.name, .0.vhost)]
    QueueMissing(QueueKey),
    #[error("invalid message: {0}")]
    Message(#[from] MessageInputError),
    #[error("invalid binding: {0}")]
    Binding(#[from] BindingInputError),
    #[error("invalid move: {0}")]
    Move(#[from] MoveInputError),
    #[error("the shovel plugins (rabbitmq_shovel, rabbitmq_shovel_management) are not enabled")]
    ShovelUnavailable,
    #[error("messages are already being moved out of \"{}\"", .0.name)]
    MoveInProgress(QueueKey),
    #[error("invalid exchange: {0}")]
    Exchange(ExchangeInputError),
    #[error("an exchange named \"{}\" already exists in {}", .0.name, .0.vhost)]
    ExchangeExists(ExchangeKey),
    #[error("no exchange named \"{}\" in {}", .0.name, .0.vhost)]
    ExchangeMissing(ExchangeKey),
    #[error("cannot import: {0}")]
    Definitions(#[from] DefinitionsError),
    #[error("invalid close reason: {0}")]
    CloseReason(#[from] CloseReasonError),
    #[error("no connection named \"{0}\"")]
    ConnectionMissing(String),
    #[error("no channel named \"{0}\"")]
    ChannelMissing(String),
    #[error("invalid input: {0}")]
    Access(AccessInputError),
    #[error("invalid policy: {0}")]
    Policy(PolicyInputError),
    #[error("no user named \"{0}\"")]
    UserMissing(String),
    #[error("{0}")]
    Amqp(String),
    #[error("the AMQP address must be a port, host:port or amqps://host:port")]
    AmqpAddress,
    /// No AMQP connection to `address`; without a reason nothing answered.
    #[error("no AMQP connection to {address}: {}", reason.as_deref().unwrap_or("no answer"))]
    AmqpConnect {
        address: String,
        reason: Option<String>,
    },
    /// Only streams can be read without consuming; carries the actual type.
    #[error("only stream queues can be peeked; this queue is {0}")]
    NotAStream(String),
    /// The queue is bound only to the default exchange; nothing can be copied.
    #[error("the queue has no bindings a tap can copy")]
    NothingToTap,
    /// The broker took held messages back; they are in the queue again.
    #[error("the messages are no longer held")]
    HoldLost,
    /// No queue would have received the message, so nothing was changed.
    #[error("no queue matches this exchange and routing key")]
    NotRouted,
    /// The destination refused the message, for example because it is full.
    #[error("the broker did not accept the message")]
    NotConfirmed,
    /// The copy arrived, but the original could not be removed.
    #[error("the message was sent, but the original is still in the queue")]
    ResentNotRemoved,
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

/// One poll of the broker: cluster-wide numbers, every queue and exchange.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    pub cluster: ClusterSummary,
    /// Sorted by vhost, then name.
    pub queues: Vec<QueueSummary>,
    /// Sorted by vhost, then name; the default exchange first in its vhost.
    pub exchanges: Vec<ExchangeSummary>,
    /// Only read when asked for: busy brokers have many of these.
    pub connections: Option<Vec<ConnectionSummary>>,
    /// Only read when asked for, sorted by connection, then number.
    pub channels: Option<Vec<ChannelSummary>>,
    /// Nodes, churn and ports; only read when asked for.
    pub broker: Option<BrokerOverview>,
}

/// Lists a poll reads on top of the overview, queues and exchanges.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SnapshotExtras {
    pub connections: bool,
    pub channels: bool,
    pub overview: bool,
}

/// Reads the cluster overview, every queue and every exchange (with live rates).
pub async fn load_snapshot(profile: &ConnectionProfile) -> Result<Snapshot, CoreError> {
    load_snapshot_with(profile, SnapshotExtras::default()).await
}

/// [`load_snapshot`], plus connections and channels when `extras` asks.
pub async fn load_snapshot_with(
    profile: &ConnectionProfile,
    extras: SnapshotExtras,
) -> Result<Snapshot, CoreError> {
    let overview: Overview = api::Api::new(profile)?.get("overview").await?;

    let queues = queues::fetch(profile).await?;
    let exchanges = exchanges::fetch(profile).await?;
    let connections = match extras.connections {
        true => Some(connections::fetch_connections(profile).await?),
        false => None,
    };
    let channels = match extras.channels {
        true => Some(connections::fetch_channels(profile).await?),
        false => None,
    };
    let broker = match extras.overview {
        true => Some(overview::fetch(profile).await?),
        false => None,
    };
    Ok(Snapshot {
        cluster: ClusterSummary::from(&overview),
        queues,
        exchanges,
        connections,
        channels,
        broker,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_carry_no_credentials() {
        let address = |url: &str| {
            let profile = ConnectionProfile {
                url: url.into(),
                ..ConnectionProfile::local_default()
            };
            (profile.address().unwrap(), profile.display_address())
        };
        assert_eq!(
            address("localhost:15672/"),
            ("http://localhost:15672".into(), "localhost:15672".into())
        );
        let user_info = ["user", "p@ss"].join(":");
        assert_eq!(
            address(&format!("https://{user_info}@mq.example.com/rabbit/api")),
            (
                "https://mq.example.com/rabbit".into(),
                "mq.example.com/rabbit".into()
            )
        );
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

    #[test]
    fn display_address_hides_scheme_and_api_suffix() {
        let profile = ConnectionProfile::local_default();
        assert_eq!(profile.display_address(), "localhost:15672");
    }
}
