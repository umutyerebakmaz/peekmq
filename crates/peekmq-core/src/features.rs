//! Short feature badges for a queue (`D`, `TTL`, `DLX`, `Args`, …), derived
//! from its flags, `x-` arguments and policies. The set, the abbreviations and
//! the order follow the RabbitMQ Management UI, so both read the same.

use serde_json::{Map, Value};

/// One badge, with what its tooltip explains. The app turns `detail` into
/// text in the user's language.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueFeature {
    pub label: String,
    pub detail: FeatureDetail,
}

impl QueueFeature {
    fn new(label: impl Into<String>, detail: FeatureDetail) -> Self {
        Self {
            label: label.into(),
            detail,
        }
    }
}

/// What a badge stands for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FeatureDetail {
    Durable,
    AutoDelete,
    Exclusive,
    /// An internal exchange: only other exchanges publish to it.
    Internal,
    /// A known `x-` argument, e.g. `x-message-ttl` = `60000` in milliseconds.
    /// An empty `value` on `x-dead-letter-exchange` is the default exchange.
    Argument {
        name: &'static str,
        value: String,
        unit: ArgumentUnit,
    },
    /// Every other argument as `(name, value)`, sorted by name.
    OtherArguments(Vec<(String, String)>),
    Policy(String),
    OperatorPolicy(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArgumentUnit {
    None,
    Milliseconds,
    Messages,
    Bytes,
}

/// An argument the Management UI gives its own badge.
struct KnownArgument {
    name: &'static str,
    label: &'static str,
    unit: ArgumentUnit,
}

const fn known(name: &'static str, label: &'static str, unit: ArgumentUnit) -> KnownArgument {
    KnownArgument { name, label, unit }
}

use ArgumentUnit::{Bytes, Messages, Milliseconds, None as Plain};

/// In display order. Arguments not listed here go into the `Args` badge.
const KNOWN_ARGUMENTS: [KnownArgument; 17] = [
    known("x-message-ttl", "TTL", Milliseconds),
    known("x-expires", "Exp", Milliseconds),
    known("x-max-length", "Lim", Messages),
    known("x-max-length-bytes", "Lim B", Bytes),
    known("x-delivery-limit", "DlL", Plain),
    known("x-overflow", "Ovfl", Plain),
    known("x-dead-letter-exchange", "DLX", Plain),
    known("x-dead-letter-routing-key", "DLK", Plain),
    known("x-queue-master-locator", "ML", Plain),
    known("x-queue-leader-locator", "LL", Plain),
    known("x-max-priority", "Pri", Plain),
    known("x-single-active-consumer", "SAC", Plain),
    known("x-consumer-disconnected-timeout", "CDT", Milliseconds),
    known("x-delayed-retry-type", "DRT", Plain),
    known("x-delayed-retry-min", "DRm", Milliseconds),
    known("x-delayed-retry-max", "DRM", Milliseconds),
    known("x-member-placement-tag", "MPT", Plain),
];

/// Queue fields the badges are built from.
#[derive(Clone, Copy, Debug, Default)]
pub struct FeatureSource<'a> {
    pub durable: bool,
    pub auto_delete: bool,
    pub exclusive: bool,
    pub arguments: Option<&'a Map<String, Value>>,
    pub policy: Option<&'a str>,
    pub operator_policy: Option<&'a str>,
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Builds the badges in Management UI order: flags, known arguments,
/// `Args` for the rest, then policy and operator policy.
pub fn queue_features(source: FeatureSource<'_>) -> Vec<QueueFeature> {
    let mut features = Vec::new();
    if source.durable {
        features.push(QueueFeature::new("D", FeatureDetail::Durable));
    }
    if source.auto_delete {
        features.push(QueueFeature::new("AD", FeatureDetail::AutoDelete));
    }
    if source.exclusive {
        features.push(QueueFeature::new("Excl", FeatureDetail::Exclusive));
    }

    let empty = Map::new();
    let arguments = source.arguments.unwrap_or(&empty);
    for arg in &KNOWN_ARGUMENTS {
        match arguments.get(arg.name) {
            // `false` is how a boolean argument such as SAC says "off".
            None | Some(Value::Bool(false)) => {}
            Some(value) => features.push(QueueFeature::new(
                arg.label,
                FeatureDetail::Argument {
                    name: arg.name,
                    value: show(value),
                    unit: arg.unit,
                },
            )),
        }
    }

    let mut others: Vec<(String, String)> = arguments
        .iter()
        .filter(|(name, _)| !KNOWN_ARGUMENTS.iter().any(|k| k.name == name.as_str()))
        .map(|(name, value)| (name.clone(), show(value)))
        .collect();
    if !others.is_empty() {
        others.sort();
        features.push(QueueFeature::new(
            "Args",
            FeatureDetail::OtherArguments(others),
        ));
    }

    if let Some(name) = source.policy.filter(|p| !p.is_empty()) {
        features.push(QueueFeature::new(name, FeatureDetail::Policy(name.into())));
    }
    if let Some(name) = source.operator_policy.filter(|p| !p.is_empty()) {
        features.push(QueueFeature::new(
            name,
            FeatureDetail::OperatorPolicy(name.into()),
        ));
    }
    features
}

/// Exchange fields the badges are built from.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExchangeFeatureSource<'a> {
    pub durable: bool,
    pub auto_delete: bool,
    pub internal: bool,
    pub arguments: Option<&'a Map<String, Value>>,
    pub policy: Option<&'a str>,
}

/// Badges for an exchange, in Management UI order: `D`, `AD`, `I`, `AE`
/// (alternate exchange), `Args` for the rest, then the policy.
pub fn exchange_features(source: ExchangeFeatureSource<'_>) -> Vec<QueueFeature> {
    let mut features = Vec::new();
    if source.durable {
        features.push(QueueFeature::new("D", FeatureDetail::Durable));
    }
    if source.auto_delete {
        features.push(QueueFeature::new("AD", FeatureDetail::AutoDelete));
    }
    if source.internal {
        features.push(QueueFeature::new("I", FeatureDetail::Internal));
    }
    let empty = Map::new();
    let arguments = source.arguments.unwrap_or(&empty);
    if let Some(value) = arguments.get(ALTERNATE_EXCHANGE) {
        features.push(QueueFeature::new(
            "AE",
            FeatureDetail::Argument {
                name: ALTERNATE_EXCHANGE,
                value: show(value),
                unit: ArgumentUnit::None,
            },
        ));
    }
    let mut others: Vec<(String, String)> = arguments
        .iter()
        .filter(|(name, _)| name.as_str() != ALTERNATE_EXCHANGE)
        .map(|(name, value)| (name.clone(), show(value)))
        .collect();
    if !others.is_empty() {
        others.sort();
        features.push(QueueFeature::new(
            "Args",
            FeatureDetail::OtherArguments(others),
        ));
    }
    if let Some(name) = source.policy.filter(|p| !p.is_empty()) {
        features.push(QueueFeature::new(name, FeatureDetail::Policy(name.into())));
    }
    features
}

/// The exchange argument that names where unroutable messages go.
pub const ALTERNATE_EXCHANGE: &str = "alternate-exchange";

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn args(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap()
    }

    fn labels(features: &[QueueFeature]) -> Vec<&str> {
        features.iter().map(|f| f.label.as_str()).collect()
    }

    #[test]
    fn flags_known_arguments_args_and_policy_in_order() {
        let arguments = args(json!({
            "x-max-priority": 10,
            "x-dead-letter-exchange": "dlx",
            "x-message-ttl": 60000,
            "x-queue-type": "classic"
        }));
        let f = queue_features(FeatureSource {
            durable: true,
            exclusive: true,
            arguments: Some(&arguments),
            policy: Some("ha-all"),
            ..Default::default()
        });
        assert_eq!(
            labels(&f),
            ["D", "Excl", "TTL", "DLX", "Pri", "Args", "ha-all"]
        );
        assert_eq!(
            f[2].detail,
            FeatureDetail::Argument {
                name: "x-message-ttl",
                value: "60000".into(),
                unit: ArgumentUnit::Milliseconds
            }
        );
        // x-queue-type is not a known argument: like the Management UI it goes into Args.
        assert_eq!(
            f[5].detail,
            FeatureDetail::OtherArguments(vec![("x-queue-type".into(), "classic".into())])
        );
        assert_eq!(f[6].detail, FeatureDetail::Policy("ha-all".into()));
    }

    #[test]
    fn quorum_arguments_have_their_own_badges() {
        let arguments = args(json!({
            "x-delivery-limit": 20,
            "x-overflow": "reject-publish",
            "x-queue-leader-locator": "balanced"
        }));
        let f = queue_features(FeatureSource {
            arguments: Some(&arguments),
            ..Default::default()
        });
        assert_eq!(labels(&f), ["DlL", "Ovfl", "LL"]);
    }

    #[test]
    fn unknown_arguments_collapse_into_one_sorted_args_badge() {
        let arguments = args(json!({ "x-custom": true, "another": "x" }));
        let f = queue_features(FeatureSource {
            arguments: Some(&arguments),
            ..Default::default()
        });
        assert_eq!(labels(&f), ["Args"]);
        assert_eq!(
            f[0].detail,
            FeatureDetail::OtherArguments(vec![
                ("another".into(), "x".into()),
                ("x-custom".into(), "true".into())
            ])
        );
    }

    #[test]
    fn single_active_consumer_false_is_hidden() {
        let off = args(json!({ "x-single-active-consumer": false }));
        let on = args(json!({ "x-single-active-consumer": true }));
        let source = |a| FeatureSource {
            arguments: Some(a),
            ..Default::default()
        };
        assert!(queue_features(source(&off)).is_empty());
        assert_eq!(labels(&queue_features(source(&on))), ["SAC"]);
    }

    #[test]
    fn empty_dead_letter_exchange_keeps_its_empty_value() {
        let arguments = args(json!({ "x-dead-letter-exchange": "" }));
        let f = queue_features(FeatureSource {
            arguments: Some(&arguments),
            ..Default::default()
        });
        assert_eq!(
            f[0].detail,
            FeatureDetail::Argument {
                name: "x-dead-letter-exchange",
                value: String::new(),
                unit: ArgumentUnit::None
            }
        );
    }

    #[test]
    fn operator_policy_and_empty_policy() {
        let f = queue_features(FeatureSource {
            policy: Some(""),
            operator_policy: Some("limits"),
            ..Default::default()
        });
        assert_eq!(labels(&f), ["limits"]);
        assert_eq!(f[0].detail, FeatureDetail::OperatorPolicy("limits".into()));
    }

    #[test]
    fn exchange_badges_follow_the_management_ui() {
        let arguments = args(json!({ "alternate-exchange": "unrouted", "x-custom": 1 }));
        let f = exchange_features(ExchangeFeatureSource {
            durable: true,
            internal: true,
            arguments: Some(&arguments),
            policy: Some("ae"),
            ..Default::default()
        });
        assert_eq!(labels(&f), ["D", "I", "AE", "Args", "ae"]);
        assert_eq!(
            f[2].detail,
            FeatureDetail::Argument {
                name: "alternate-exchange",
                value: "unrouted".into(),
                unit: ArgumentUnit::None
            }
        );
        assert!(exchange_features(ExchangeFeatureSource::default()).is_empty());
    }

    #[test]
    fn nothing_set_means_no_badges() {
        assert!(queue_features(FeatureSource::default()).is_empty());
    }
}
