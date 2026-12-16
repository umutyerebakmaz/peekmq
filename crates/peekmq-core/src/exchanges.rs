//! Exchanges: the list with features and rates, one exchange's detail with
//! its bindings in both directions, and creating and deleting them.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::{Api, segment};
use crate::features::{ALTERNATE_EXCHANGE, ExchangeFeatureSource, QueueFeature, exchange_features};
use crate::{ConnectionProfile, CoreError};

/// Identifies one exchange. An empty name is the default exchange.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ExchangeKey {
    pub vhost: String,
    pub name: String,
}

impl ExchangeKey {
    /// The default exchange (empty name).
    pub fn is_default(&self) -> bool {
        self.name.is_empty()
    }

    /// The default exchange and every `amq.*` exchange are created by the
    /// broker and cannot be deleted.
    pub fn is_builtin(&self) -> bool {
        is_builtin_name(&self.name)
    }

    /// The name the Management API uses in paths: the default exchange is
    /// `amq.default` there.
    fn path_name(&self) -> &str {
        if self.is_default() {
            "amq.default"
        } else {
            &self.name
        }
    }
}

fn is_builtin_name(name: &str) -> bool {
    name.is_empty() || name.starts_with("amq.")
}

/// One row of the exchange list.
#[derive(Clone, Debug, PartialEq)]
pub struct ExchangeSummary {
    pub vhost: String,
    /// Empty for the default exchange.
    pub name: String,
    /// `direct`, `fanout`, `topic`, `headers` or a plugin type.
    pub kind: String,
    pub internal: bool,
    /// `D`, `AD`, `I`, `AE`, `Args` and the policy, as in the Management UI.
    pub features: Vec<QueueFeature>,
    /// Messages published into the exchange per second.
    pub publish_in_rate: f64,
    /// Messages routed out of the exchange per second.
    pub publish_out_rate: f64,
}

impl ExchangeSummary {
    pub fn key(&self) -> ExchangeKey {
        ExchangeKey {
            vhost: self.vhost.clone(),
            name: self.name.clone(),
        }
    }

    /// Case-insensitive match on the name, vhost or type. Empty matches all.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.vhost.to_lowercase().contains(&query)
            || self.kind.to_lowercase().contains(&query)
    }
}

/// Where a binding leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DestinationKind {
    Queue,
    Exchange,
}

/// A binding seen from an exchange: incoming bindings have this exchange as
/// destination, outgoing ones as source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ExchangeBinding {
    /// Empty for the default exchange.
    pub source: String,
    pub destination: String,
    pub destination_kind: DestinationKind,
    pub routing_key: String,
    /// The arguments as JSON, empty when there are none.
    pub arguments: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExchangeDetail {
    pub summary: ExchangeSummary,
    pub durable: bool,
    pub auto_delete: bool,
    /// `(name, value)` of every argument, sorted by name.
    pub arguments: Vec<(String, String)>,
    pub policy: Option<String>,
    /// Bindings where this exchange is the source, by destination.
    pub outgoing: Vec<ExchangeBinding>,
    /// Exchange-to-exchange bindings that lead into this exchange.
    pub incoming: Vec<ExchangeBinding>,
}

// ------------------------------------------------------------ api shapes

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiExchange {
    name: String,
    vhost: String,
    #[serde(rename = "type")]
    kind: String,
    durable: bool,
    auto_delete: bool,
    internal: bool,
    arguments: Map<String, Value>,
    policy: Option<String>,
    message_stats: ApiStats,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiStats {
    publish_in_details: ApiRate,
    publish_out_details: ApiRate,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiRate {
    rate: f64,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiBinding {
    source: String,
    destination: String,
    destination_type: String,
    routing_key: String,
    arguments: Map<String, Value>,
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

impl From<&ApiExchange> for ExchangeSummary {
    fn from(e: &ApiExchange) -> Self {
        Self {
            vhost: e.vhost.clone(),
            name: e.name.clone(),
            kind: e.kind.clone(),
            internal: e.internal,
            features: exchange_features(ExchangeFeatureSource {
                durable: e.durable,
                auto_delete: e.auto_delete,
                internal: e.internal,
                arguments: Some(&e.arguments),
                policy: e.policy.as_deref(),
            }),
            publish_in_rate: e.message_stats.publish_in_details.rate,
            publish_out_rate: e.message_stats.publish_out_details.rate,
        }
    }
}

impl From<ApiBinding> for ExchangeBinding {
    fn from(b: ApiBinding) -> Self {
        Self {
            source: b.source,
            destination: b.destination,
            destination_kind: if b.destination_type == "exchange" {
                DestinationKind::Exchange
            } else {
                DestinationKind::Queue
            },
            routing_key: b.routing_key,
            arguments: if b.arguments.is_empty() {
                String::new()
            } else {
                Value::Object(b.arguments).to_string()
            },
        }
    }
}

const EXCHANGE_COLUMNS: &str = "name,vhost,type,durable,auto_delete,internal,arguments,policy,\
message_stats.publish_in_details.rate,message_stats.publish_out_details.rate";

/// Every exchange in every vhost, sorted by vhost, then name (the default
/// exchange first).
pub(crate) async fn fetch(profile: &ConnectionProfile) -> Result<Vec<ExchangeSummary>, CoreError> {
    let rows: Vec<ApiExchange> = Api::new(profile)?
        .get(&format!("exchanges?columns={EXCHANGE_COLUMNS}"))
        .await?;
    Ok(parse(&rows))
}

fn parse(rows: &[ApiExchange]) -> Vec<ExchangeSummary> {
    let mut exchanges: Vec<ExchangeSummary> = rows.iter().map(ExchangeSummary::from).collect();
    exchanges.sort_by(|a, b| a.vhost.cmp(&b.vhost).then_with(|| a.name.cmp(&b.name)));
    exchanges
}

fn exchange_path(key: &ExchangeKey) -> String {
    format!(
        "exchanges/{}/{}",
        segment(&key.vhost),
        segment(key.path_name())
    )
}

fn sort_bindings(bindings: &mut [ExchangeBinding]) {
    bindings.sort_by(|a, b| {
        (&a.source, &a.destination, &a.routing_key).cmp(&(
            &b.source,
            &b.destination,
            &b.routing_key,
        ))
    });
}

/// Reads one exchange with the bindings that leave it and lead into it.
///
/// The default exchange's implicit bindings (one per queue) are not listed:
/// the broker does not report them either.
pub async fn load_exchange_detail(
    profile: &ConnectionProfile,
    key: &ExchangeKey,
) -> Result<ExchangeDetail, CoreError> {
    let api = Api::new(profile)?;
    let path = exchange_path(key);
    if !api.exists(&path).await? {
        return Err(CoreError::ExchangeMissing(key.clone()));
    }
    let exchange: ApiExchange = api.get(&path).await?;
    let (outgoing, incoming): (Vec<ApiBinding>, Vec<ApiBinding>) = if key.is_default() {
        (Vec::new(), Vec::new())
    } else {
        (
            api.get(&format!("{path}/bindings/source")).await?,
            api.get(&format!("{path}/bindings/destination")).await?,
        )
    };
    Ok(build(exchange, outgoing, incoming))
}

fn build(e: ApiExchange, outgoing: Vec<ApiBinding>, incoming: Vec<ApiBinding>) -> ExchangeDetail {
    let mut outgoing: Vec<ExchangeBinding> = outgoing.into_iter().map(Into::into).collect();
    let mut incoming: Vec<ExchangeBinding> = incoming.into_iter().map(Into::into).collect();
    sort_bindings(&mut outgoing);
    sort_bindings(&mut incoming);
    let mut arguments: Vec<(String, String)> = e
        .arguments
        .iter()
        .map(|(k, v)| (k.clone(), show(v)))
        .collect();
    arguments.sort();
    ExchangeDetail {
        summary: ExchangeSummary::from(&e),
        durable: e.durable,
        auto_delete: e.auto_delete,
        arguments,
        policy: e.policy.filter(|p| !p.is_empty()),
        outgoing,
        incoming,
    }
}

// ------------------------------------------------------------ create / delete

/// What the "New exchange" form collects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewExchange {
    pub vhost: String,
    pub name: String,
    pub kind: String,
    pub durable: bool,
    pub auto_delete: bool,
    pub internal: bool,
    /// Where messages nothing routes go; empty for none.
    pub alternate_exchange: String,
    /// A JSON object, or empty for none.
    pub arguments: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum ExchangeInputError {
    #[error("enter a name")]
    EmptyName,
    #[error("names starting with \"amq.\" are reserved for the broker")]
    ReservedName,
    #[error("choose a type")]
    NoType,
    #[error("arguments must be a JSON object")]
    InvalidArguments,
    #[error("the default exchange and amq.* exchanges cannot be deleted")]
    BuiltIn,
}

impl NewExchange {
    pub fn key(&self) -> ExchangeKey {
        ExchangeKey {
            vhost: self.vhost.clone(),
            name: self.name.trim().to_string(),
        }
    }

    fn argument_map(&self) -> Result<Map<String, Value>, ExchangeInputError> {
        let text = self.arguments.trim();
        let mut map = if text.is_empty() {
            Map::new()
        } else {
            match serde_json::from_str(text) {
                Ok(Value::Object(map)) => map,
                _ => return Err(ExchangeInputError::InvalidArguments),
            }
        };
        let alternate = self.alternate_exchange.trim();
        if !alternate.is_empty() {
            map.insert(ALTERNATE_EXCHANGE.into(), Value::String(alternate.into()));
        }
        Ok(map)
    }

    pub fn validate(&self) -> Result<(), ExchangeInputError> {
        let name = self.name.trim();
        if name.is_empty() {
            return Err(ExchangeInputError::EmptyName);
        }
        if name.starts_with("amq.") {
            return Err(ExchangeInputError::ReservedName);
        }
        if self.kind.trim().is_empty() {
            return Err(ExchangeInputError::NoType);
        }
        self.argument_map().map(drop)
    }

    pub fn body(&self) -> Result<Value, ExchangeInputError> {
        self.validate()?;
        Ok(json!({
            "type": self.kind.trim(),
            "durable": self.durable,
            "auto_delete": self.auto_delete,
            "internal": self.internal,
            "arguments": self.argument_map()?,
        }))
    }
}

/// Creates an exchange. Refuses when one with that name already exists:
/// declaring it again with other settings would fail on the broker, and with
/// the same settings would silently do nothing.
pub async fn create_exchange(
    profile: &ConnectionProfile,
    exchange: &NewExchange,
) -> Result<(), CoreError> {
    let body = exchange.body().map_err(CoreError::Exchange)?;
    let key = exchange.key();
    let api = Api::new(profile)?;
    let path = exchange_path(&key);
    if api.exists(&path).await? {
        return Err(CoreError::ExchangeExists(key));
    }
    api.put_json(&path, &body).await
}

/// Deletes an exchange and every binding to and from it.
pub async fn delete_exchange(
    profile: &ConnectionProfile,
    key: &ExchangeKey,
) -> Result<(), CoreError> {
    if key.is_builtin() {
        return Err(CoreError::Exchange(ExchangeInputError::BuiltIn));
    }
    Api::new(profile)?.delete(&exchange_path(key)).await
}

#[derive(Deserialize)]
struct ApiExchangeType {
    name: String,
    #[serde(default = "enabled")]
    enabled: bool,
}

fn enabled() -> bool {
    true
}

#[derive(Deserialize)]
struct ApiOverviewTypes {
    #[serde(default)]
    exchange_types: Vec<ApiExchangeType>,
}

/// The exchange types the broker offers, built-in ones first.
pub async fn list_exchange_types(profile: &ConnectionProfile) -> Result<Vec<String>, CoreError> {
    let overview: ApiOverviewTypes = Api::new(profile)?
        .get("overview?columns=exchange_types")
        .await?;
    Ok(order_types(
        overview
            .exchange_types
            .into_iter()
            .filter(|t| t.enabled)
            .map(|t| t.name)
            .collect(),
    ))
}

fn order_types(mut types: Vec<String>) -> Vec<String> {
    const BUILT_IN: [&str; 4] = ["direct", "fanout", "topic", "headers"];
    let rank = |t: &String| {
        BUILT_IN
            .iter()
            .position(|b| b == t)
            .unwrap_or(BUILT_IN.len())
    };
    types.sort_by(|a, b| rank(a).cmp(&rank(b)).then_with(|| a.cmp(b)));
    types
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(name: &str, arguments: &str, alternate: &str) -> NewExchange {
        NewExchange {
            vhost: "/".into(),
            name: name.into(),
            kind: "topic".into(),
            durable: true,
            auto_delete: false,
            internal: false,
            alternate_exchange: alternate.into(),
            arguments: arguments.into(),
        }
    }

    #[test]
    fn validates_name_type_and_arguments() {
        assert_eq!(
            new("  ", "", "").validate(),
            Err(ExchangeInputError::EmptyName)
        );
        assert_eq!(
            new("amq.mine", "", "").validate(),
            Err(ExchangeInputError::ReservedName)
        );
        assert_eq!(
            new("orders", "[1]", "").validate(),
            Err(ExchangeInputError::InvalidArguments)
        );
        let mut no_type = new("orders", "", "");
        no_type.kind = " ".into();
        assert_eq!(no_type.validate(), Err(ExchangeInputError::NoType));
    }

    #[test]
    fn body_merges_the_alternate_exchange_into_arguments() {
        assert_eq!(
            new(" orders ", r#"{"x-custom": 1}"#, " unrouted ")
                .body()
                .unwrap(),
            json!({
                "type": "topic",
                "durable": true,
                "auto_delete": false,
                "internal": false,
                "arguments": {"x-custom": 1, "alternate-exchange": "unrouted"}
            })
        );
        assert_eq!(new(" orders ", "", "").key().name, "orders");
    }

    #[test]
    fn default_and_amq_exchanges_are_builtin() {
        let key = |name: &str| ExchangeKey {
            vhost: "/".into(),
            name: name.into(),
        };
        assert!(key("").is_builtin());
        assert!(key("amq.topic").is_builtin());
        assert!(!key("orders").is_builtin());
        assert_eq!(exchange_path(&key("")), "exchanges/%2F/amq.default");
        assert_eq!(exchange_path(&key("a b")), "exchanges/%2F/a%20b");
    }

    #[test]
    fn parses_list_and_detail() {
        let row: ApiExchange = serde_json::from_value(json!({
            "name": "probe.ex", "vhost": "/", "type": "topic", "durable": true,
            "auto_delete": false, "internal": false,
            "arguments": {"alternate-exchange": "amq.fanout"},
            "message_stats": {"publish_in_details": {"rate": 2.5},
                              "publish_out_details": {"rate": 1.0}}
        }))
        .unwrap();
        let summary = ExchangeSummary::from(&row);
        assert_eq!(summary.publish_in_rate, 2.5);
        assert_eq!(summary.publish_out_rate, 1.0);
        let labels: Vec<&str> = summary.features.iter().map(|f| f.label.as_str()).collect();
        assert_eq!(labels, ["D", "AE"]);

        let binding = |v: Value| serde_json::from_value::<ApiBinding>(v).unwrap();
        let detail = build(
            row,
            vec![
                binding(
                    json!({"source": "probe.ex", "destination": "z", "destination_type": "queue", "routing_key": "a.#", "arguments": {}}),
                ),
                binding(
                    json!({"source": "probe.ex", "destination": "b", "destination_type": "exchange", "routing_key": "", "arguments": {"x": 1}}),
                ),
            ],
            vec![binding(
                json!({"source": "amq.topic", "destination": "probe.ex", "destination_type": "exchange", "routing_key": "x", "arguments": {}}),
            )],
        );
        assert_eq!(detail.outgoing[0].destination, "b");
        assert_eq!(
            detail.outgoing[0].destination_kind,
            DestinationKind::Exchange
        );
        assert_eq!(detail.outgoing[0].arguments, r#"{"x":1}"#);
        assert_eq!(detail.outgoing[1].destination_kind, DestinationKind::Queue);
        assert_eq!(detail.incoming[0].source, "amq.topic");
        assert_eq!(
            detail.arguments,
            [("alternate-exchange".to_string(), "amq.fanout".to_string())]
        );
    }

    #[test]
    fn matches_name_vhost_and_type() {
        let e = ExchangeSummary {
            vhost: "shop".into(),
            name: "Orders".into(),
            kind: "topic".into(),
            internal: false,
            features: Vec::new(),
            publish_in_rate: 0.0,
            publish_out_rate: 0.0,
        };
        assert!(e.matches(""));
        assert!(e.matches("order"));
        assert!(e.matches("SHOP"));
        assert!(e.matches("topic"));
        assert!(!e.matches("fanout"));
    }

    #[test]
    fn built_in_types_come_first() {
        let types = [
            "x-modulus-hash",
            "topic",
            "direct",
            "headers",
            "fanout",
            "x-local-random",
        ]
        .map(String::from)
        .to_vec();
        assert_eq!(
            order_types(types),
            [
                "direct",
                "fanout",
                "topic",
                "headers",
                "x-local-random",
                "x-modulus-hash"
            ]
        );
    }
}
