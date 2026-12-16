//! Short feature tags for a queue (`D`, `TTL`, `DLX`, …), derived from its
//! flags and `x-` arguments, in the order the Management UI uses.

use serde_json::{Map, Value};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FeatureKind {
    Durable,
    AutoDelete,
    Exclusive,
    MessageTtl,
    Expires,
    MaxLength,
    MaxLengthBytes,
    DeadLetterExchange,
    DeadLetterRoutingKey,
    MaxPriority,
    SingleActiveConsumer,
    /// Any other argument, grouped into one tag.
    OtherArgs,
}

impl FeatureKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Durable => "D",
            Self::AutoDelete => "AD",
            Self::Exclusive => "Excl",
            Self::MessageTtl => "TTL",
            Self::Expires => "Exp",
            Self::MaxLength => "Lim",
            Self::MaxLengthBytes => "Lim B",
            Self::DeadLetterExchange => "DLX",
            Self::DeadLetterRoutingKey => "DLK",
            Self::MaxPriority => "Pri",
            Self::SingleActiveConsumer => "SAC",
            Self::OtherArgs => "Args",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Durable => "Durable",
            Self::AutoDelete => "Auto-delete",
            Self::Exclusive => "Exclusive",
            Self::MessageTtl => "Message TTL",
            Self::Expires => "Queue expires",
            Self::MaxLength => "Max length",
            Self::MaxLengthBytes => "Max length bytes",
            Self::DeadLetterExchange => "Dead letter exchange",
            Self::DeadLetterRoutingKey => "Dead letter routing key",
            Self::MaxPriority => "Max priority",
            Self::SingleActiveConsumer => "Single active consumer",
            Self::OtherArgs => "Other arguments",
        }
    }

    /// The argument that turns this feature on, for the ones that have one.
    fn argument(self) -> Option<&'static str> {
        Some(match self {
            Self::MessageTtl => "x-message-ttl",
            Self::Expires => "x-expires",
            Self::MaxLength => "x-max-length",
            Self::MaxLengthBytes => "x-max-length-bytes",
            Self::DeadLetterExchange => "x-dead-letter-exchange",
            Self::DeadLetterRoutingKey => "x-dead-letter-routing-key",
            Self::MaxPriority => "x-max-priority",
            Self::SingleActiveConsumer => "x-single-active-consumer",
            _ => return None,
        })
    }
}

/// Argument-backed kinds, in display order.
const ARGUMENT_KINDS: [FeatureKind; 8] = [
    FeatureKind::MessageTtl,
    FeatureKind::Expires,
    FeatureKind::MaxLength,
    FeatureKind::MaxLengthBytes,
    FeatureKind::DeadLetterExchange,
    FeatureKind::DeadLetterRoutingKey,
    FeatureKind::MaxPriority,
    FeatureKind::SingleActiveConsumer,
];

/// Arguments that never get a tag: the type already has its own column.
const SILENT_ARGUMENTS: [&str; 1] = ["x-queue-type"];

/// One tag, with a longer explanation for its tooltip.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QueueFeature {
    pub kind: FeatureKind,
    /// e.g. `Message TTL: 60000 ms`, `Dead letter exchange: dlx`.
    pub detail: String,
}

impl QueueFeature {
    pub fn label(&self) -> &'static str {
        self.kind.label()
    }

    fn flag(kind: FeatureKind) -> Self {
        Self {
            kind,
            detail: kind.title().to_string(),
        }
    }
}

fn show(value: &Value) -> String {
    match value {
        Value::String(s) if s.is_empty() => "(default exchange)".into(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

fn unit(kind: FeatureKind) -> &'static str {
    match kind {
        FeatureKind::MessageTtl | FeatureKind::Expires => " ms",
        FeatureKind::MaxLengthBytes => " bytes",
        _ => "",
    }
}

/// Builds the tags for a queue from its flags and arguments.
pub fn queue_features(
    durable: bool,
    auto_delete: bool,
    exclusive: bool,
    arguments: &Map<String, Value>,
) -> Vec<QueueFeature> {
    let mut features = Vec::new();
    for (on, kind) in [
        (durable, FeatureKind::Durable),
        (auto_delete, FeatureKind::AutoDelete),
        (exclusive, FeatureKind::Exclusive),
    ] {
        if on {
            features.push(QueueFeature::flag(kind));
        }
    }

    for kind in ARGUMENT_KINDS {
        let name = kind.argument().expect("argument kinds have an argument");
        if let Some(value) = arguments.get(name) {
            features.push(QueueFeature {
                kind,
                detail: format!("{}: {}{}", kind.title(), show(value), unit(kind)),
            });
        }
    }

    let mut others: Vec<String> = arguments
        .iter()
        .filter(|(name, _)| {
            !SILENT_ARGUMENTS.contains(&name.as_str())
                && !ARGUMENT_KINDS
                    .iter()
                    .any(|k| k.argument() == Some(name.as_str()))
        })
        .map(|(name, value)| format!("{name} = {}", show(value)))
        .collect();
    if !others.is_empty() {
        others.sort();
        features.push(QueueFeature {
            kind: FeatureKind::OtherArgs,
            detail: others.join("\n"),
        });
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
        features.iter().map(QueueFeature::label).collect()
    }

    #[test]
    fn flags_and_known_arguments_in_order() {
        let f = queue_features(
            true,
            false,
            true,
            &args(json!({
                "x-max-priority": 10,
                "x-dead-letter-exchange": "dlx",
                "x-message-ttl": 60000,
                "x-queue-type": "classic"
            })),
        );
        assert_eq!(labels(&f), ["D", "Excl", "TTL", "DLX", "Pri"]);
        assert_eq!(f[2].detail, "Message TTL: 60000 ms");
        assert_eq!(f[3].detail, "Dead letter exchange: dlx");
    }

    #[test]
    fn unknown_arguments_collapse_into_one_args_tag() {
        let f = queue_features(
            false,
            false,
            false,
            &args(json!({ "x-overflow": "reject-publish", "x-custom": true })),
        );
        assert_eq!(labels(&f), ["Args"]);
        assert_eq!(f[0].detail, "x-custom = true\nx-overflow = reject-publish");
    }

    #[test]
    fn empty_dead_letter_exchange_reads_as_default_exchange() {
        let f = queue_features(
            false,
            false,
            false,
            &args(json!({"x-dead-letter-exchange": ""})),
        );
        assert_eq!(f[0].detail, "Dead letter exchange: (default exchange)");
    }

    #[test]
    fn nothing_set_means_no_tags() {
        assert!(queue_features(false, false, false, &Map::new()).is_empty());
    }
}
