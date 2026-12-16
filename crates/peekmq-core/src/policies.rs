//! Policies and operator policies, feature flags, deprecated features and
//! the cluster name.

use serde::Deserialize;
use serde_json::{Map, Value, json};

use crate::api::{Api, segment};
use crate::{ConnectionProfile, CoreError};

/// A policy set by users, or an operator policy that caps what users' policies
/// and queue arguments may ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum PolicyKind {
    User,
    Operator,
}

impl PolicyKind {
    pub const ALL: [Self; 2] = [Self::User, Self::Operator];

    fn path(self) -> &'static str {
        match self {
            Self::User => "policies",
            Self::Operator => "operator-policies",
        }
    }

    /// What a policy of this kind can apply to. Operator policies only
    /// apply to queues.
    pub fn targets(self) -> &'static [ApplyTo] {
        match self {
            Self::User => &ApplyTo::ALL,
            Self::Operator => &ApplyTo::ALL[1..5],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ApplyTo {
    All,
    Queues,
    ClassicQueues,
    QuorumQueues,
    Streams,
    Exchanges,
}

impl ApplyTo {
    pub const ALL: [Self; 6] = [
        Self::All,
        Self::Queues,
        Self::ClassicQueues,
        Self::QuorumQueues,
        Self::Streams,
        Self::Exchanges,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Queues => "queues",
            Self::ClassicQueues => "classic_queues",
            Self::QuorumQueues => "quorum_queues",
            Self::Streams => "streams",
            Self::Exchanges => "exchanges",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.as_str() == text)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyInfo {
    pub kind: PolicyKind,
    pub vhost: String,
    pub name: String,
    /// A regular expression on queue or exchange names.
    pub pattern: String,
    /// As the broker wrote it (`queues`, `exchanges`, `all`, …).
    pub apply_to: String,
    pub priority: i64,
    /// `(key, value)` of the definition, sorted by key.
    pub definition: Vec<(String, String)>,
    /// The definition as pretty JSON, for editing.
    pub definition_json: String,
}

impl PolicyInfo {
    /// Identifies a policy across reloads: kind, vhost and name.
    pub fn id(&self) -> String {
        format!("{:?}\u{1f}{}\u{1f}{}", self.kind, self.vhost, self.name)
    }

    /// Case-insensitive match on the name, vhost, pattern or definition keys.
    pub fn matches(&self, query: &str) -> bool {
        let query = query.trim().to_lowercase();
        query.is_empty()
            || self.name.to_lowercase().contains(&query)
            || self.vhost.to_lowercase().contains(&query)
            || self.pattern.to_lowercase().contains(&query)
            || self.definition.iter().any(|(k, _)| k.contains(&query))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum PolicyInputError {
    #[error("enter a name")]
    EmptyName,
    #[error("choose a virtual host")]
    NoVhost,
    #[error("enter a pattern")]
    EmptyPattern,
    #[error("the definition must be a JSON object with at least one key")]
    InvalidDefinition,
    #[error("operator policies apply to queues only")]
    OperatorTarget,
}

/// What the policy form collects.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PolicyInput {
    pub kind: PolicyKind,
    pub vhost: String,
    pub name: String,
    pub pattern: String,
    pub apply_to: ApplyTo,
    pub priority: i64,
    /// JSON text, e.g. `{"message-ttl": 60000}`.
    pub definition: String,
}

impl PolicyInput {
    fn definition_map(&self) -> Result<Map<String, Value>, PolicyInputError> {
        match serde_json::from_str(self.definition.trim()) {
            Ok(Value::Object(map)) if !map.is_empty() => Ok(map),
            _ => Err(PolicyInputError::InvalidDefinition),
        }
    }

    pub fn validate(&self) -> Result<(), PolicyInputError> {
        if self.vhost.is_empty() {
            return Err(PolicyInputError::NoVhost);
        }
        if self.name.trim().is_empty() {
            return Err(PolicyInputError::EmptyName);
        }
        if self.pattern.is_empty() {
            return Err(PolicyInputError::EmptyPattern);
        }
        if !self.kind.targets().contains(&self.apply_to) {
            return Err(PolicyInputError::OperatorTarget);
        }
        self.definition_map().map(drop)
    }
}

/// A feature flag. Once enabled, a flag cannot be disabled again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FeatureFlag {
    pub name: String,
    pub description: String,
    /// `enabled`, `disabled` or `unavailable` (a node does not support it).
    pub state: String,
    /// `required`, `stable` or `experimental`.
    pub stability: String,
    pub doc_url: String,
    pub provided_by: String,
}

impl FeatureFlag {
    pub fn can_enable(&self) -> bool {
        self.state == "disabled"
    }

    pub fn experimental(&self) -> bool {
        self.stability == "experimental"
    }
}

/// A feature RabbitMQ is phasing out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeprecatedFeature {
    pub name: String,
    pub description: String,
    /// `permitted` or `denied`.
    pub state: String,
    /// `permitted_by_default`, `denied_by_default`, `disconnected` or `removed`.
    pub phase: String,
    pub doc_url: String,
    /// Something on the broker uses it right now.
    pub in_use: bool,
}

/// Cluster-wide settings: the name, feature flags and deprecated features.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ClusterSettings {
    pub cluster_name: String,
    /// Sorted by name.
    pub feature_flags: Vec<FeatureFlag>,
    /// Sorted by name; empty on brokers older than 3.13.
    pub deprecated_features: Vec<DeprecatedFeature>,
}

// ------------------------------------------------------------ api shapes

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiPolicy {
    vhost: String,
    name: String,
    pattern: String,
    #[serde(rename = "apply-to")]
    apply_to: String,
    priority: i64,
    definition: Map<String, Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiFeatureFlag {
    name: String,
    desc: String,
    state: String,
    stability: String,
    doc_url: String,
    provided_by: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiDeprecated {
    name: String,
    desc: String,
    state: String,
    deprecation_phase: String,
    doc_url: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiClusterName {
    name: String,
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn policy(kind: PolicyKind, p: ApiPolicy) -> PolicyInfo {
    let definition_json =
        serde_json::to_string_pretty(&Value::Object(p.definition.clone())).unwrap_or_default();
    let mut definition: Vec<(String, String)> = p
        .definition
        .iter()
        .map(|(k, v)| (k.clone(), show(v)))
        .collect();
    definition.sort();
    PolicyInfo {
        kind,
        vhost: p.vhost,
        name: p.name,
        pattern: p.pattern,
        apply_to: p.apply_to,
        priority: p.priority,
        definition,
        definition_json,
    }
}

fn build_policies(user: Vec<ApiPolicy>, operator: Vec<ApiPolicy>) -> Vec<PolicyInfo> {
    let mut all: Vec<PolicyInfo> = user
        .into_iter()
        .map(|p| policy(PolicyKind::User, p))
        .chain(
            operator
                .into_iter()
                .map(|p| policy(PolicyKind::Operator, p)),
        )
        .collect();
    all.sort_by(|a, b| (&a.vhost, &a.name, a.kind).cmp(&(&b.vhost, &b.name, b.kind)));
    all
}

fn build_cluster(
    name: ApiClusterName,
    flags: Vec<ApiFeatureFlag>,
    deprecated: Vec<ApiDeprecated>,
    used: Vec<ApiDeprecated>,
) -> ClusterSettings {
    let mut feature_flags: Vec<FeatureFlag> = flags
        .into_iter()
        .map(|f| FeatureFlag {
            name: f.name,
            description: f.desc,
            state: f.state,
            stability: f.stability,
            doc_url: f.doc_url,
            provided_by: f.provided_by,
        })
        .collect();
    feature_flags.sort_by(|a, b| a.name.cmp(&b.name));
    let mut deprecated_features: Vec<DeprecatedFeature> = deprecated
        .into_iter()
        .map(|d| DeprecatedFeature {
            in_use: used.iter().any(|u| u.name == d.name),
            name: d.name,
            description: d.desc,
            state: d.state,
            phase: d.deprecation_phase,
            doc_url: d.doc_url,
        })
        .collect();
    deprecated_features.sort_by(|a, b| a.name.cmp(&b.name));
    ClusterSettings {
        cluster_name: name.name,
        feature_flags,
        deprecated_features,
    }
}

// ------------------------------------------------------------ calls

/// Every policy and operator policy, sorted by vhost, then name.
pub async fn load_policies(profile: &ConnectionProfile) -> Result<Vec<PolicyInfo>, CoreError> {
    let api = Api::new(profile)?;
    let (user, operator) = tokio::try_join!(
        api.get::<Vec<ApiPolicy>>("policies"),
        api.get::<Vec<ApiPolicy>>("operator-policies"),
    )?;
    Ok(build_policies(user, operator))
}

pub async fn load_cluster_settings(
    profile: &ConnectionProfile,
) -> Result<ClusterSettings, CoreError> {
    let api = Api::new(profile)?;
    let (name, flags, deprecated, used) = tokio::try_join!(
        api.get::<ApiClusterName>("cluster-name"),
        api.get::<Vec<ApiFeatureFlag>>("feature-flags"),
        api.get_optional::<Vec<ApiDeprecated>>("deprecated-features"),
        api.get_optional::<Vec<ApiDeprecated>>("deprecated-features/used"),
    )?;
    Ok(build_cluster(
        name,
        flags,
        deprecated.unwrap_or_default(),
        used.unwrap_or_default(),
    ))
}

/// Creates a policy or replaces one with the same name.
pub async fn save_policy(
    profile: &ConnectionProfile,
    policy: &PolicyInput,
) -> Result<(), CoreError> {
    policy.validate().map_err(CoreError::Policy)?;
    let definition = policy.definition_map().map_err(CoreError::Policy)?;
    Api::new(profile)?
        .put_json(
            &format!(
                "{}/{}/{}",
                policy.kind.path(),
                segment(&policy.vhost),
                segment(policy.name.trim())
            ),
            &json!({
                "pattern": policy.pattern,
                "apply-to": policy.apply_to.as_str(),
                "priority": policy.priority,
                "definition": definition,
            }),
        )
        .await
}

pub async fn delete_policy(
    profile: &ConnectionProfile,
    kind: PolicyKind,
    vhost: &str,
    name: &str,
) -> Result<(), CoreError> {
    Api::new(profile)?
        .delete(&format!(
            "{}/{}/{}",
            kind.path(),
            segment(vhost),
            segment(name)
        ))
        .await
}

/// Enables a feature flag on every node. This cannot be undone.
pub async fn enable_feature_flag(profile: &ConnectionProfile, name: &str) -> Result<(), CoreError> {
    Api::new(profile)?
        .put_json(
            &format!("feature-flags/{}/enable", segment(name)),
            &json!({}),
        )
        .await
}

pub async fn set_cluster_name(profile: &ConnectionProfile, name: &str) -> Result<(), CoreError> {
    let name = name.trim();
    if name.is_empty() {
        return Err(CoreError::Policy(PolicyInputError::EmptyName));
    }
    Api::new(profile)?
        .put_json("cluster-name", &json!({ "name": name }))
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_policies_of_both_kinds() {
        let user: Vec<ApiPolicy> = serde_json::from_value(json!([
            {"vhost": "/", "name": "ttl", "pattern": "^ttl\\.", "apply-to": "queues",
             "priority": 1, "definition": {"message-ttl": 60000, "dead-letter-exchange": "dlx"}},
        ]))
        .unwrap();
        let operator: Vec<ApiPolicy> = serde_json::from_value(json!([
            {"vhost": "/", "name": "cap", "pattern": ".*", "apply-to": "queues",
             "priority": 0, "definition": {"max-length": 1000}},
        ]))
        .unwrap();
        let all = build_policies(user, operator);
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].name, "cap");
        assert_eq!(all[0].kind, PolicyKind::Operator);
        let ttl = &all[1];
        assert_eq!(
            ttl.definition,
            [
                ("dead-letter-exchange".to_string(), "dlx".to_string()),
                ("message-ttl".to_string(), "60000".to_string()),
            ]
        );
        assert!(ttl.definition_json.contains("\"message-ttl\": 60000"));
        assert!(ttl.matches("message"));
        assert!(!ttl.matches("stream"));
        assert_ne!(all[0].id(), ttl.id());
    }

    #[test]
    fn marks_deprecated_features_in_use() {
        let flags: Vec<ApiFeatureFlag> = serde_json::from_value(json!([
            {"name": "z", "state": "enabled", "stability": "stable"},
            {"name": "a", "state": "disabled", "stability": "experimental"},
        ]))
        .unwrap();
        let deprecated: Vec<ApiDeprecated> = serde_json::from_value(json!([
            {"name": "global_qos", "state": "permitted", "deprecation_phase": "permitted_by_default"},
            {"name": "ram_node_type", "state": "denied", "deprecation_phase": "removed"},
        ]))
        .unwrap();
        let used: Vec<ApiDeprecated> =
            serde_json::from_value(json!([{"name": "global_qos"}])).unwrap();
        let c = build_cluster(
            ApiClusterName { name: "c1".into() },
            flags,
            deprecated,
            used,
        );
        assert_eq!(c.cluster_name, "c1");
        assert_eq!(c.feature_flags[0].name, "a");
        assert!(c.feature_flags[0].can_enable() && c.feature_flags[0].experimental());
        assert!(!c.feature_flags[1].can_enable());
        assert!(c.deprecated_features[0].in_use);
        assert!(!c.deprecated_features[1].in_use);
    }

    #[test]
    fn validates_policies() {
        let input = PolicyInput {
            kind: PolicyKind::User,
            vhost: "/".into(),
            name: "ttl".into(),
            pattern: ".*".into(),
            apply_to: ApplyTo::Queues,
            priority: 0,
            definition: r#"{"message-ttl": 1000}"#.into(),
        };
        assert_eq!(input.validate(), Ok(()));
        let bad = |change: fn(&mut PolicyInput)| {
            let mut p = input.clone();
            change(&mut p);
            p.validate().unwrap_err()
        };
        assert_eq!(bad(|p| p.name = " ".into()), PolicyInputError::EmptyName);
        assert_eq!(bad(|p| p.pattern.clear()), PolicyInputError::EmptyPattern);
        assert_eq!(
            bad(|p| p.definition = "{}".into()),
            PolicyInputError::InvalidDefinition
        );
        assert_eq!(
            bad(|p| p.definition = "[1]".into()),
            PolicyInputError::InvalidDefinition
        );
        assert_eq!(
            bad(|p| {
                p.kind = PolicyKind::Operator;
                p.apply_to = ApplyTo::Exchanges;
            }),
            PolicyInputError::OperatorTarget
        );
        assert_eq!(ApplyTo::parse("quorum_queues"), Some(ApplyTo::QuorumQueues));
    }
}
