//! The broker overview: nodes and their resources, churn, listening ports
//! and web contexts, and exporting and importing definitions.

use std::collections::HashSet;

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::api::Api;
use crate::{ConnectionProfile, CoreError};

/// One cluster node and the resources it watches.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NodeInfo {
    pub name: String,
    /// `disc` or `ram`.
    pub kind: String,
    pub running: bool,
    pub mem_used: u64,
    /// The memory high watermark; publishers block above it.
    pub mem_limit: u64,
    pub mem_alarm: bool,
    pub disk_free: u64,
    /// Publishers block when free disk drops below this.
    pub disk_free_limit: u64,
    pub disk_free_alarm: bool,
    pub fd_used: u64,
    pub fd_total: u64,
    pub sockets_used: u64,
    /// 0 when the node does not report a socket limit.
    pub sockets_total: u64,
    pub proc_used: u64,
    pub proc_total: u64,
    pub uptime_ms: u64,
    pub processors: u64,
    pub run_queue: u64,
    /// In maintenance mode: clients are moved off it.
    pub being_drained: bool,
    /// Nodes this one cannot reach (a network partition).
    pub partitions: Vec<String>,
}

impl NodeInfo {
    /// Any condition worth a red badge.
    pub fn has_alarm(&self) -> bool {
        self.mem_alarm || self.disk_free_alarm || !self.partitions.is_empty() || !self.running
    }
}

/// A counter and its rate per second.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ChurnStat {
    pub total: u64,
    pub rate: f64,
}

/// How fast connections, channels and queues come and go.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Churn {
    pub connections_created: ChurnStat,
    pub connections_closed: ChurnStat,
    pub channels_created: ChurnStat,
    pub channels_closed: ChurnStat,
    pub queues_declared: ChurnStat,
    pub queues_created: ChurnStat,
    pub queues_deleted: ChurnStat,
}

/// A message counter the broker keeps cluster-wide, in the order the
/// Management UI lists them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MessageRateKind {
    Publish,
    PublisherConfirm,
    DeliverManualAck,
    DeliverAutoAck,
    ConsumerAck,
    Redelivered,
    GetManualAck,
    GetAutoAck,
    GetEmpty,
    UnroutableReturn,
    UnroutableDrop,
    DiskRead,
    DiskWrite,
}

impl MessageRateKind {
    pub const ALL: [Self; 13] = [
        Self::Publish,
        Self::PublisherConfirm,
        Self::DeliverManualAck,
        Self::DeliverAutoAck,
        Self::ConsumerAck,
        Self::Redelivered,
        Self::GetManualAck,
        Self::GetAutoAck,
        Self::GetEmpty,
        Self::UnroutableReturn,
        Self::UnroutableDrop,
        Self::DiskRead,
        Self::DiskWrite,
    ];

    /// The field in `message_stats`.
    fn field(self) -> &'static str {
        match self {
            Self::Publish => "publish",
            Self::PublisherConfirm => "confirm",
            Self::DeliverManualAck => "deliver",
            Self::DeliverAutoAck => "deliver_no_ack",
            Self::ConsumerAck => "ack",
            Self::Redelivered => "redeliver",
            Self::GetManualAck => "get",
            Self::GetAutoAck => "get_no_ack",
            Self::GetEmpty => "get_empty",
            Self::UnroutableReturn => "return_unroutable",
            Self::UnroutableDrop => "drop_unroutable",
            Self::DiskRead => "disk_reads",
            Self::DiskWrite => "disk_writes",
        }
    }
}

/// A port the broker listens on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listener {
    pub node: String,
    /// `amqp`, `amqp/ssl`, `clustering`, `http`, `mqtt`, …
    pub protocol: String,
    pub address: String,
    pub port: u64,
    pub tls: bool,
}

/// An HTTP context such as the Management UI or Prometheus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebContext {
    pub node: String,
    pub description: String,
    pub path: String,
    pub port: String,
    pub tls: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct BrokerOverview {
    pub nodes: Vec<NodeInfo>,
    pub churn: Churn,
    /// Every counter in [`MessageRateKind::ALL`] order; zero when the broker
    /// has not counted one yet.
    pub message_rates: Vec<(MessageRateKind, ChurnStat)>,
    pub listeners: Vec<Listener>,
    pub contexts: Vec<WebContext>,
}

// ------------------------------------------------------------ api shapes

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiNode {
    name: String,
    #[serde(rename = "type")]
    kind: String,
    running: bool,
    mem_used: u64,
    mem_limit: u64,
    mem_alarm: bool,
    disk_free: u64,
    disk_free_limit: u64,
    disk_free_alarm: bool,
    fd_used: u64,
    fd_total: u64,
    sockets_used: u64,
    sockets_total: u64,
    proc_used: u64,
    proc_total: u64,
    uptime: u64,
    processors: u64,
    run_queue: u64,
    being_drained: bool,
    partitions: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiOverview {
    churn_rates: Map<String, Value>,
    message_stats: Map<String, Value>,
    listeners: Vec<ApiListener>,
    contexts: Vec<ApiContext>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiListener {
    node: String,
    protocol: String,
    ip_address: String,
    port: u64,
    tls: bool,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiContext {
    node: String,
    description: String,
    path: String,
    /// The broker reports the port as a string here.
    port: Value,
    ssl_opts: Value,
    ssl: Option<bool>,
}

impl From<ApiNode> for NodeInfo {
    fn from(n: ApiNode) -> Self {
        Self {
            name: n.name,
            kind: n.kind,
            running: n.running,
            mem_used: n.mem_used,
            mem_limit: n.mem_limit,
            mem_alarm: n.mem_alarm,
            disk_free: n.disk_free,
            disk_free_limit: n.disk_free_limit,
            disk_free_alarm: n.disk_free_alarm,
            fd_used: n.fd_used,
            fd_total: n.fd_total,
            sockets_used: n.sockets_used,
            sockets_total: n.sockets_total,
            proc_used: n.proc_used,
            proc_total: n.proc_total,
            uptime_ms: n.uptime,
            processors: n.processors,
            run_queue: n.run_queue,
            being_drained: n.being_drained,
            partitions: n.partitions,
        }
    }
}

/// A counter and the rate in its `<name>_details` object.
fn stat(map: &Map<String, Value>, name: &str) -> ChurnStat {
    ChurnStat {
        total: map.get(name).and_then(Value::as_u64).unwrap_or(0),
        rate: map
            .get(&format!("{name}_details"))
            .and_then(|d| d.get("rate"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0),
    }
}

fn churn(map: &Map<String, Value>) -> Churn {
    let stat = |name: &str| stat(map, name);
    Churn {
        connections_created: stat("connection_created"),
        connections_closed: stat("connection_closed"),
        channels_created: stat("channel_created"),
        channels_closed: stat("channel_closed"),
        queues_declared: stat("queue_declared"),
        queues_created: stat("queue_created"),
        queues_deleted: stat("queue_deleted"),
    }
}

fn build(nodes: Vec<ApiNode>, overview: ApiOverview) -> BrokerOverview {
    let mut nodes: Vec<NodeInfo> = nodes.into_iter().map(NodeInfo::from).collect();
    nodes.sort_by(|a, b| a.name.cmp(&b.name));
    let mut listeners: Vec<Listener> = overview
        .listeners
        .into_iter()
        .map(|l| Listener {
            node: l.node,
            protocol: l.protocol,
            address: l.ip_address,
            port: l.port,
            tls: l.tls,
        })
        .collect();
    listeners.sort_by(|a, b| (&a.node, a.port).cmp(&(&b.node, b.port)));
    let mut contexts: Vec<WebContext> = overview
        .contexts
        .into_iter()
        .map(|c| WebContext {
            node: c.node,
            description: c.description,
            path: c.path,
            port: match c.port {
                Value::String(s) => s,
                Value::Null => String::new(),
                other => other.to_string(),
            },
            tls: c.ssl.unwrap_or(false)
                || match &c.ssl_opts {
                    Value::Array(a) => !a.is_empty(),
                    Value::Object(o) => !o.is_empty(),
                    _ => false,
                },
        })
        .collect();
    contexts.sort_by(|a, b| (&a.node, &a.port).cmp(&(&b.node, &b.port)));
    BrokerOverview {
        nodes,
        churn: churn(&overview.churn_rates),
        message_rates: MessageRateKind::ALL
            .into_iter()
            .map(|kind| (kind, stat(&overview.message_stats, kind.field())))
            .collect(),
        listeners,
        contexts,
    }
}

const NODE_COLUMNS: &str = "name,type,running,mem_used,mem_limit,mem_alarm,disk_free,\
disk_free_limit,disk_free_alarm,fd_used,fd_total,sockets_used,sockets_total,proc_used,\
proc_total,uptime,processors,run_queue,being_drained,partitions";

/// Reads nodes, churn, message rates, listeners and contexts.
pub(crate) async fn fetch(profile: &ConnectionProfile) -> Result<BrokerOverview, CoreError> {
    let api = Api::new(profile)?;
    let nodes: Vec<ApiNode> = api.get(&format!("nodes?columns={NODE_COLUMNS}")).await?;
    let overview: ApiOverview = api
        .get("overview?columns=churn_rates,message_stats,listeners,contexts")
        .await?;
    Ok(build(nodes, overview))
}

// ------------------------------------------------------------ definitions

/// Why a definitions file cannot be imported.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum DefinitionsError {
    #[error("the file is not valid JSON")]
    NotJson,
    #[error("the file is not a RabbitMQ definitions export")]
    NotDefinitions,
}

/// The kinds of objects a definitions file holds, in import order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DefinitionKind {
    Users,
    Vhosts,
    Permissions,
    TopicPermissions,
    Parameters,
    GlobalParameters,
    Policies,
    Queues,
    Exchanges,
    Bindings,
}

impl DefinitionKind {
    pub const ALL: [Self; 10] = [
        Self::Users,
        Self::Vhosts,
        Self::Permissions,
        Self::TopicPermissions,
        Self::Parameters,
        Self::GlobalParameters,
        Self::Policies,
        Self::Queues,
        Self::Exchanges,
        Self::Bindings,
    ];

    fn field(self) -> &'static str {
        match self {
            Self::Users => "users",
            Self::Vhosts => "vhosts",
            Self::Permissions => "permissions",
            Self::TopicPermissions => "topic_permissions",
            Self::Parameters => "parameters",
            Self::GlobalParameters => "global_parameters",
            Self::Policies => "policies",
            Self::Queues => "queues",
            Self::Exchanges => "exchanges",
            Self::Bindings => "bindings",
        }
    }

    /// What identifies one entry, so the file can be compared with the broker.
    fn key(self, entry: &Value) -> String {
        let field = |name: &str| entry.get(name).map(|v| v.to_string()).unwrap_or_default();
        let parts: &[&str] = match self {
            Self::Users | Self::Vhosts => &["name"],
            Self::Permissions => &["user", "vhost"],
            Self::TopicPermissions => &["user", "vhost", "exchange"],
            Self::Parameters => &["vhost", "component", "name"],
            Self::GlobalParameters => &["name"],
            Self::Policies | Self::Queues | Self::Exchanges => &["vhost", "name"],
            Self::Bindings => &[
                "vhost",
                "source",
                "destination",
                "destination_type",
                "routing_key",
                "arguments",
            ],
        };
        parts
            .iter()
            .map(|p| field(p))
            .collect::<Vec<_>>()
            .join("\u{1f}")
    }
}

/// For one kind: how many entries the file has, and how many of them the
/// broker already has (those are overwritten with the file's settings).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportCount {
    pub in_file: usize,
    pub existing: usize,
}

impl ImportCount {
    pub fn new_entries(&self) -> usize {
        self.in_file - self.existing
    }
}

/// What importing a file would do, kind by kind (kinds the file lacks are left out).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportPlan {
    pub counts: Vec<(DefinitionKind, ImportCount)>,
}

impl ImportPlan {
    pub fn is_empty(&self) -> bool {
        self.counts.iter().all(|(_, c)| c.in_file == 0)
    }

    /// The file changes users or permissions, which can lock people out.
    pub fn touches_access(&self) -> bool {
        self.counts.iter().any(|(kind, c)| {
            c.in_file > 0
                && matches!(
                    kind,
                    DefinitionKind::Users
                        | DefinitionKind::Permissions
                        | DefinitionKind::TopicPermissions
                )
        })
    }
}

/// Parses a definitions file without sending anything.
pub fn parse_definitions(text: &str) -> Result<Map<String, Value>, DefinitionsError> {
    let value: Value = serde_json::from_str(text).map_err(|_| DefinitionsError::NotJson)?;
    let Value::Object(map) = value else {
        return Err(DefinitionsError::NotDefinitions);
    };
    let known = DefinitionKind::ALL
        .iter()
        .any(|k| matches!(map.get(k.field()), Some(Value::Array(_))));
    if !known {
        return Err(DefinitionsError::NotDefinitions);
    }
    Ok(map)
}

fn plan(file: &Map<String, Value>, current: &Map<String, Value>) -> ImportPlan {
    let entries = |map: &Map<String, Value>, kind: DefinitionKind| -> Vec<Value> {
        match map.get(kind.field()) {
            Some(Value::Array(a)) => a.clone(),
            _ => Vec::new(),
        }
    };
    let counts = DefinitionKind::ALL
        .into_iter()
        .filter_map(|kind| {
            let in_file = entries(file, kind);
            if in_file.is_empty() {
                return None;
            }
            let have: HashSet<String> =
                entries(current, kind).iter().map(|e| kind.key(e)).collect();
            let existing = in_file
                .iter()
                .filter(|e| have.contains(&kind.key(e)))
                .count();
            Some((
                kind,
                ImportCount {
                    in_file: in_file.len(),
                    existing,
                },
            ))
        })
        .collect();
    ImportPlan { counts }
}

/// Every definition on the broker, as pretty JSON ready to save. It holds
/// user password hashes: keep the file private.
pub async fn export_definitions(profile: &ConnectionProfile) -> Result<String, CoreError> {
    let value: Value = Api::new(profile)?.get("definitions").await?;
    serde_json::to_string_pretty(&value).map_err(|e| CoreError::Http(e.to_string()))
}

/// Compares a file with the broker's current definitions.
pub async fn plan_import(profile: &ConnectionProfile, text: &str) -> Result<ImportPlan, CoreError> {
    let file = parse_definitions(text)?;
    let current: Map<String, Value> = Api::new(profile)?.get("definitions").await?;
    Ok(plan(&file, &current))
}

/// Imports a definitions file. The broker adds what is new and overwrites
/// what exists; it deletes nothing.
pub async fn import_definitions(profile: &ConnectionProfile, text: &str) -> Result<(), CoreError> {
    let file = parse_definitions(text)?;
    Api::new(profile)?
        .post("definitions", &Value::Object(file))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn builds_nodes_churn_listeners_and_contexts() {
        let nodes: Vec<ApiNode> = serde_json::from_value(json!([
            {"name": "rabbit@b", "type": "disc", "running": true, "mem_used": 10,
             "mem_limit": 100, "disk_free_alarm": true, "uptime": 5000,
             "partitions": []},
            {"name": "rabbit@a", "running": true, "partitions": ["rabbit@b"]}
        ]))
        .unwrap();
        let overview: ApiOverview = serde_json::from_value(json!({
            "churn_rates": {
                "connection_created": 74, "connection_created_details": {"rate": 1.5},
                "queue_deleted": 3
            },
            "message_stats": {
                "publish": 40, "publish_details": {"rate": 2.5},
                "drop_unroutable": 1
            },
            "listeners": [
                {"node": "rabbit@a", "protocol": "http", "ip_address": "0.0.0.0", "port": 15672, "tls": false},
                {"node": "rabbit@a", "protocol": "amqp", "ip_address": "::", "port": 5672, "tls": false}
            ],
            "contexts": [
                {"node": "rabbit@a", "description": "RabbitMQ Management", "path": "/",
                 "port": "15672", "ssl_opts": []},
                {"node": "rabbit@a", "description": "TLS", "path": "/", "port": 15671,
                 "ssl_opts": {"certfile": "x"}}
            ]
        }))
        .unwrap();
        let o = build(nodes, overview);
        assert_eq!(o.nodes[0].name, "rabbit@a");
        assert!(o.nodes[0].has_alarm(), "partitioned");
        assert!(o.nodes[1].has_alarm(), "disk alarm");
        assert_eq!(o.nodes[1].uptime_ms, 5000);
        assert_eq!(
            o.churn.connections_created,
            ChurnStat {
                total: 74,
                rate: 1.5
            }
        );
        assert_eq!(o.churn.queues_deleted.total, 3);
        assert_eq!(o.message_rates.len(), MessageRateKind::ALL.len());
        assert_eq!(
            o.message_rates[0],
            (
                MessageRateKind::Publish,
                ChurnStat {
                    total: 40,
                    rate: 2.5
                }
            )
        );
        let drop = o
            .message_rates
            .iter()
            .find(|(k, _)| *k == MessageRateKind::UnroutableDrop)
            .unwrap();
        assert_eq!(drop.1.total, 1);
        assert_eq!(o.message_rates[1].1, ChurnStat::default());
        assert_eq!(o.listeners[0].port, 5672);
        assert_eq!(o.contexts[0].port, "15671");
        assert!(o.contexts[0].tls);
        assert!(!o.contexts[1].tls);
    }

    #[test]
    fn parses_only_definitions_files() {
        assert_eq!(parse_definitions("nope"), Err(DefinitionsError::NotJson));
        assert_eq!(
            parse_definitions("[1]"),
            Err(DefinitionsError::NotDefinitions)
        );
        assert_eq!(
            parse_definitions(r#"{"name": "x"}"#),
            Err(DefinitionsError::NotDefinitions)
        );
        assert!(parse_definitions(r#"{"queues": []}"#).is_ok());
    }

    #[test]
    fn plan_counts_new_and_existing_entries() {
        let file = parse_definitions(
            &json!({
                "users": [{"name": "app"}, {"name": "guest"}],
                "queues": [
                    {"vhost": "/", "name": "orders"},
                    {"vhost": "shop", "name": "orders"}
                ],
                "bindings": [{"vhost": "/", "source": "x", "destination": "orders",
                              "destination_type": "queue", "routing_key": "a", "arguments": {}}],
                "policies": []
            })
            .to_string(),
        )
        .unwrap();
        let current = json!({
            "users": [{"name": "guest"}],
            "queues": [{"vhost": "/", "name": "orders"}],
            "bindings": [{"vhost": "/", "source": "x", "destination": "orders",
                          "destination_type": "queue", "routing_key": "b", "arguments": {}}]
        });
        let plan = plan(&file, current.as_object().unwrap());
        assert_eq!(
            plan.counts,
            [
                (
                    DefinitionKind::Users,
                    ImportCount {
                        in_file: 2,
                        existing: 1
                    }
                ),
                (
                    DefinitionKind::Queues,
                    ImportCount {
                        in_file: 2,
                        existing: 1
                    }
                ),
                (
                    DefinitionKind::Bindings,
                    ImportCount {
                        in_file: 1,
                        existing: 0
                    }
                ),
            ]
        );
        assert_eq!(plan.counts[0].1.new_entries(), 1);
        assert!(plan.touches_access());
        assert!(!plan.is_empty());
        assert!(ImportPlan::default().is_empty());
    }
}
