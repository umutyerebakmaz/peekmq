//! Short feature badges for a queue (`D`, `TTL`, `DLX`, `Args`, …), derived
//! from its flags, `x-` arguments and policies. The set, the abbreviations and
//! the order follow the RabbitMQ Management UI, so both read the same.

use serde_json::{Map, Value};

/// One badge, with a longer explanation for its tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueFeature {
    pub label: String,
    /// e.g. `Message TTL (x-message-ttl): 60000 ms`.
    pub detail: String,
}

impl QueueFeature {
    fn new(label: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            detail: detail.into(),
        }
    }
}

/// An argument the Management UI gives its own badge.
struct KnownArgument {
    name: &'static str,
    label: &'static str,
    title: &'static str,
    unit: &'static str,
}

const fn known(
    name: &'static str,
    label: &'static str,
    title: &'static str,
    unit: &'static str,
) -> KnownArgument {
    KnownArgument {
        name,
        label,
        title,
        unit,
    }
}

/// In display order. Arguments not listed here go into the `Args` badge.
const KNOWN_ARGUMENTS: [KnownArgument; 17] = [
    known("x-message-ttl", "TTL", "Message TTL", " ms"),
    known("x-expires", "Exp", "Queue expires", " ms"),
    known("x-max-length", "Lim", "Max length", " messages"),
    known("x-max-length-bytes", "Lim B", "Max length", " bytes"),
    known("x-delivery-limit", "DlL", "Delivery limit", ""),
    known("x-overflow", "Ovfl", "Overflow behaviour", ""),
    known("x-dead-letter-exchange", "DLX", "Dead letter exchange", ""),
    known(
        "x-dead-letter-routing-key",
        "DLK",
        "Dead letter routing key",
        "",
    ),
    known("x-queue-master-locator", "ML", "Master locator", ""),
    known("x-queue-leader-locator", "LL", "Leader locator", ""),
    known("x-max-priority", "Pri", "Max priority", ""),
    known(
        "x-single-active-consumer",
        "SAC",
        "Single active consumer",
        "",
    ),
    known(
        "x-consumer-disconnected-timeout",
        "CDT",
        "Consumer disconnected timeout",
        " ms",
    ),
    known("x-delayed-retry-type", "DRT", "Delayed retry type", ""),
    known("x-delayed-retry-min", "DRm", "Delayed retry min", " ms"),
    known("x-delayed-retry-max", "DRM", "Delayed retry max", " ms"),
    known("x-member-placement-tag", "MPT", "Member placement tag", ""),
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
        Value::String(s) if s.is_empty() => "(default exchange)".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Builds the badges in Management UI order: flags, known arguments,
/// `Args` for the rest, then policy and operator policy.
pub fn queue_features(source: FeatureSource<'_>) -> Vec<QueueFeature> {
    let mut features = Vec::new();
    if source.durable {
        features.push(QueueFeature::new("D", "Durable"));
    }
    if source.auto_delete {
        features.push(QueueFeature::new("AD", "Auto-delete"));
    }
    if source.exclusive {
        features.push(QueueFeature::new("Excl", "Exclusive"));
    }

    let empty = Map::new();
    let arguments = source.arguments.unwrap_or(&empty);
    for arg in &KNOWN_ARGUMENTS {
        match arguments.get(arg.name) {
            // `false` is how a boolean argument such as SAC says "off".
            None | Some(Value::Bool(false)) => {}
            Some(value) => features.push(QueueFeature::new(
                arg.label,
                format!("{} ({}): {}{}", arg.title, arg.name, show(value), arg.unit),
            )),
        }
    }

    let mut others: Vec<String> = arguments
        .iter()
        .filter(|(name, _)| !KNOWN_ARGUMENTS.iter().any(|k| k.name == name.as_str()))
        .map(|(name, value)| format!("{name}: {}", show(value)))
        .collect();
    if !others.is_empty() {
        others.sort();
        features.push(QueueFeature::new("Args", others.join("\n")));
    }

    for (policy, kind) in [
        (source.policy, "Policy"),
        (source.operator_policy, "Operator policy"),
    ] {
        if let Some(name) = policy.filter(|p| !p.is_empty()) {
            features.push(QueueFeature::new(name, format!("{kind}: {name}")));
        }
    }
    features
}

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
        assert_eq!(f[2].detail, "Message TTL (x-message-ttl): 60000 ms");
        assert_eq!(
            f[3].detail,
            "Dead letter exchange (x-dead-letter-exchange): dlx"
        );
        // x-queue-type is not a known argument: like the Management UI it goes into Args.
        assert_eq!(f[5].detail, "x-queue-type: classic");
        assert_eq!(f[6].detail, "Policy: ha-all");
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
        assert_eq!(f[0].detail, "another: x\nx-custom: true");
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
    fn empty_dead_letter_exchange_reads_as_default_exchange() {
        let arguments = args(json!({ "x-dead-letter-exchange": "" }));
        let f = queue_features(FeatureSource {
            arguments: Some(&arguments),
            ..Default::default()
        });
        assert_eq!(
            f[0].detail,
            "Dead letter exchange (x-dead-letter-exchange): (default exchange)"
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
        assert_eq!(f[0].detail, "Operator policy: limits");
    }

    #[test]
    fn nothing_set_means_no_badges() {
        assert!(queue_features(FeatureSource::default()).is_empty());
    }
}
