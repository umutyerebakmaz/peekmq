//! Interface languages. Strings live in `locales/app.yml`; read them with `t!`.
//!
//! GPUI Kit keeps its own strings (dialog buttons and the like) in the same
//! `rust_i18n` locale, so switching here switches those too where it has them.

use peekmq_core::{
    AccessInputError, ArgumentUnit, BindingInputError, CloseReasonError, CoreError,
    DefinitionsError, ExchangeInputError, FeatureDetail, LimitKind, MAX_GET, MAX_REASON,
    MessageInputError, MoveInputError, PolicyInputError, QueueInputError, QueueType,
};
use rust_i18n::t;

/// Languages the interface is translated into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    English,
    German,
    Russian,
    Chinese,
}

impl Language {
    pub const ALL: [Self; 4] = [Self::English, Self::German, Self::Russian, Self::Chinese];

    /// The `rust_i18n` locale code. `zh-CN` matches GPUI Kit's own locale.
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::German => "de",
            Self::Russian => "ru",
            Self::Chinese => "zh-CN",
        }
    }

    /// The language's name in that language, so anyone can find their own.
    pub fn native_name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::German => "Deutsch",
            Self::Russian => "Русский",
            Self::Chinese => "中文",
        }
    }

    /// Picks a language from a BCP 47 tag such as `de-AT` or `zh-Hans-CN`.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let primary = tag
            .split(['-', '_', '.'])
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        match primary.as_str() {
            "en" => Some(Self::English),
            "de" => Some(Self::German),
            "ru" => Some(Self::Russian),
            "zh" => Some(Self::Chinese),
            _ => None,
        }
    }

    /// The system language when we have it, English otherwise.
    pub fn from_system() -> Self {
        sys_locale::get_locale()
            .and_then(|tag| Self::from_tag(&tag))
            .unwrap_or(Self::English)
    }

    pub fn apply(self) {
        rust_i18n::set_locale(self.code());
    }
}

/// An error as the user should read it. Broker reasons come through as the
/// broker wrote them; everything PeekMQ itself decides is translated.
pub fn error_text(err: &CoreError) -> String {
    match err {
        CoreError::EmptyUrl => t!("error.empty_url").into(),
        CoreError::UnsupportedScheme => t!("error.scheme").into(),
        CoreError::Http(reason) => reason.clone(),
        CoreError::Timeout => t!("error.timeout").into(),
        CoreError::ActionTimeout => t!("error.action_timeout").into(),
        CoreError::Input(input) => input_error_text(*input),
        CoreError::QueueExists(key) => {
            t!("error.queue_exists", name = key.name, vhost = key.vhost).into()
        }
        CoreError::QueueMissing(key) => {
            t!("error.queue_missing", name = key.name, vhost = key.vhost).into()
        }
        CoreError::Message(err) => message_error_text(err),
        CoreError::Binding(err) => binding_error_text(*err),
        CoreError::Move(err) => move_error_text(*err),
        CoreError::ShovelUnavailable => t!("move.no_shovel").into(),
        CoreError::MoveInProgress(key) => t!("error.move_in_progress", name = key.name).into(),
        CoreError::Amqp(reason) => t!("error.amqp", reason = reason).into(),
        CoreError::AmqpAddress => t!("error.amqp_address").into(),
        CoreError::AmqpConnect { address, reason } => {
            let reason = match reason {
                Some(reason) => reason.clone(),
                None => t!("error.timeout").into(),
            };
            t!("error.amqp_connect", address = address, reason = reason).into()
        }
        CoreError::NotAStream(kind) => t!("peek.error.not_stream", kind = kind).into(),
        CoreError::Exchange(err) => exchange_error_text(*err),
        CoreError::CloseReason(err) => close_reason_text(*err),
        CoreError::Definitions(err) => definitions_error_text(*err),
        CoreError::ConnectionMissing(_) => t!("connection.missing").into(),
        CoreError::ChannelMissing(_) => t!("channel.missing").into(),
        CoreError::ExchangeExists(key) => {
            t!("error.exchange_exists", name = key.name, vhost = key.vhost).into()
        }
        CoreError::ExchangeMissing(key) => {
            t!("error.exchange_missing", name = key.name, vhost = key.vhost).into()
        }
        CoreError::NothingToTap => t!("error.nothing_to_tap").into(),
        CoreError::HoldLost => t!("error.hold_lost").into(),
        CoreError::NotRouted => t!("error.not_routed").into(),
        CoreError::NotConfirmed => t!("error.not_confirmed").into(),
        CoreError::ResentNotRemoved => t!("error.resent_not_removed").into(),
        CoreError::Access(err) => access_error_text(*err),
        CoreError::Policy(err) => policy_error_text(*err),
        CoreError::UserMissing(name) => t!("user.missing", name = name).into(),
    }
}

pub fn access_error_text(err: AccessInputError) -> String {
    match err {
        AccessInputError::EmptyName => t!("access.error.empty_name"),
        AccessInputError::EmptyPassword => t!("access.error.empty_password"),
        AccessInputError::TagWithComma => t!("access.error.tag_comma"),
        AccessInputError::NoVhost => t!("access.error.no_vhost"),
        AccessInputError::NoExchange => t!("access.error.no_exchange"),
    }
    .into()
}

pub fn policy_error_text(err: PolicyInputError) -> String {
    match err {
        PolicyInputError::EmptyName => t!("access.error.empty_name"),
        PolicyInputError::NoVhost => t!("access.error.no_vhost"),
        PolicyInputError::EmptyPattern => t!("policy.error.pattern"),
        PolicyInputError::InvalidDefinition => t!("policy.error.definition"),
        PolicyInputError::OperatorTarget => t!("policy.error.operator_target"),
    }
    .into()
}

pub fn limit_label(kind: LimitKind) -> String {
    match kind {
        LimitKind::MaxConnections => t!("limit.max_connections"),
        LimitKind::MaxChannels => t!("limit.max_channels"),
        LimitKind::MaxQueues => t!("limit.max_queues"),
    }
    .into()
}

pub fn definitions_error_text(err: DefinitionsError) -> String {
    match err {
        DefinitionsError::NotJson => t!("definitions.error.not_json"),
        DefinitionsError::NotDefinitions => t!("definitions.error.not_definitions"),
    }
    .into()
}

pub fn close_reason_text(err: CloseReasonError) -> String {
    match err {
        CloseReasonError::NotAscii => t!("close.error.ascii"),
        CloseReasonError::TooLong => t!("close.error.too_long", max = MAX_REASON),
    }
    .into()
}

pub fn exchange_error_text(err: ExchangeInputError) -> String {
    match err {
        ExchangeInputError::EmptyName => t!("new_exchange.error.empty_name"),
        ExchangeInputError::ReservedName => t!("new_exchange.error.reserved"),
        ExchangeInputError::NoType => t!("new_exchange.error.no_type"),
        ExchangeInputError::InvalidArguments => t!("binding_form.error.arguments"),
        ExchangeInputError::BuiltIn => t!("exchange.error.builtin"),
    }
    .into()
}

pub fn message_error_text(err: &MessageInputError) -> String {
    match err {
        MessageInputError::InvalidBase64 => t!("publish.error.base64"),
        MessageInputError::InvalidHeader(line) => t!("publish.error.header", line = line),
        MessageInputError::InvalidCount => t!("get.error.count", max = MAX_GET),
    }
    .into()
}

pub fn binding_error_text(err: BindingInputError) -> String {
    match err {
        BindingInputError::NoExchange => t!("binding_form.error.no_exchange"),
        BindingInputError::DefaultExchange => t!("binding_form.error.default_exchange"),
        BindingInputError::InvalidArguments => t!("binding_form.error.arguments"),
    }
    .into()
}

pub fn move_error_text(err: MoveInputError) -> String {
    match err {
        MoveInputError::NoDestination => t!("move.error.no_destination"),
        MoveInputError::SameQueue => t!("move.error.same_queue"),
    }
    .into()
}

pub fn queue_type_name(kind: QueueType) -> String {
    match kind {
        QueueType::Classic => t!("queue_type.classic"),
        QueueType::Quorum => t!("queue_type.quorum"),
        QueueType::Stream => t!("queue_type.stream"),
    }
    .into()
}

pub fn input_error_text(err: QueueInputError) -> String {
    use QueueInputError as E;
    match err {
        E::NoVhost => t!("new_queue.error.no_vhost"),
        E::EmptyName => t!("new_queue.error.empty_name"),
        E::NameTooLong => t!("new_queue.error.name_too_long"),
        E::ReservedName => t!("new_queue.error.reserved"),
        E::MustBeDurable(kind) => t!("new_queue.error.durable", kind = queue_type_name(kind)),
        E::CannotAutoDelete(kind) => {
            t!("new_queue.error.auto_delete", kind = queue_type_name(kind))
        }
        E::StreamLimits => t!("new_queue.error.stream_limits"),
        E::StreamDeadLetter => t!("new_queue.error.stream_dlx"),
        E::RoutingKeyWithoutExchange => t!("new_queue.error.dlk_without_dlx"),
    }
    .into()
}

/// The tooltip of a feature badge.
pub fn feature_text(detail: &FeatureDetail) -> String {
    match detail {
        FeatureDetail::Durable => t!("feature.durable").into(),
        FeatureDetail::AutoDelete => t!("feature.auto_delete").into(),
        FeatureDetail::Exclusive => t!("feature.exclusive").into(),
        FeatureDetail::Internal => t!("feature.internal").into(),
        FeatureDetail::Argument { name, value, unit } => {
            let value = if value.is_empty() && *name == "x-dead-letter-exchange" {
                t!("common.default_exchange").into()
            } else {
                match unit {
                    ArgumentUnit::None => value.clone(),
                    ArgumentUnit::Milliseconds => t!("unit.ms", value = value).into(),
                    ArgumentUnit::Messages => t!("unit.messages", value = value).into(),
                    ArgumentUnit::Bytes => t!("unit.bytes", value = value).into(),
                }
            };
            format!("{} ({name}): {value}", argument_title(name))
        }
        FeatureDetail::OtherArguments(pairs) => pairs
            .iter()
            .map(|(name, value)| format!("{name}: {value}"))
            .collect::<Vec<_>>()
            .join("\n"),
        FeatureDetail::Policy(name) => t!("feature.policy", name = name).into(),
        FeatureDetail::OperatorPolicy(name) => t!("feature.operator_policy", name = name).into(),
    }
}

fn argument_title(name: &str) -> String {
    match name {
        "x-message-ttl" => t!("argument.message_ttl"),
        "x-expires" => t!("argument.expires"),
        "x-max-length" | "x-max-length-bytes" => t!("argument.max_length"),
        "x-delivery-limit" => t!("argument.delivery_limit"),
        "x-overflow" => t!("argument.overflow"),
        "x-dead-letter-exchange" => t!("argument.dlx"),
        "x-dead-letter-routing-key" => t!("argument.dlk"),
        "x-queue-master-locator" => t!("argument.master_locator"),
        "x-queue-leader-locator" => t!("argument.leader_locator"),
        "x-max-priority" => t!("argument.max_priority"),
        "x-single-active-consumer" => t!("argument.sac"),
        "x-consumer-disconnected-timeout" => t!("argument.cdt"),
        "x-delayed-retry-type" => t!("argument.delayed_retry_type"),
        "x-delayed-retry-min" => t!("argument.delayed_retry_min"),
        "x-delayed-retry-max" => t!("argument.delayed_retry_max"),
        "x-member-placement-tag" => t!("argument.member_placement_tag"),
        "alternate-exchange" => t!("argument.alternate_exchange"),
        other => other.into(),
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every `t!("key")` in the sources, including calls split over lines.
    fn keys_used_in_sources() -> Vec<String> {
        fn walk(dir: &std::path::Path, out: &mut Vec<String>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    walk(&path, out);
                } else if path.extension().is_some_and(|e| e == "rs") {
                    let text = std::fs::read_to_string(&path).unwrap();
                    for (ix, _) in text.match_indices("t!(") {
                        let rest = text[ix + 3..].trim_start();
                        if let Some(rest) = rest.strip_prefix('"') {
                            let key = &rest[..rest.find('"').unwrap()];
                            let is_key = key.contains('.')
                                && key
                                    .chars()
                                    .all(|c| c.is_ascii_lowercase() || c == '_' || c == '.');
                            if is_key {
                                out.push(key.to_string());
                            }
                        }
                    }
                }
            }
        }
        let mut keys = Vec::new();
        walk(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut keys,
        );
        keys.sort();
        keys.dedup();
        keys
    }

    #[test]
    fn every_key_is_translated_into_every_language() {
        let keys = keys_used_in_sources();
        assert!(keys.len() > 100, "found only {} keys", keys.len());
        let backend = crate::_rust_i18n_backend();
        let mut missing = Vec::new();
        for language in Language::ALL {
            for key in &keys {
                if backend.translate(language.code(), key).is_none() {
                    missing.push(format!("{}: {key}", language.code()));
                }
            }
        }
        assert!(
            missing.is_empty(),
            "missing translations:\n{}",
            missing.join("\n")
        );
    }

    #[test]
    fn placeholders_match_across_languages() {
        let backend = crate::_rust_i18n_backend();
        let placeholders = |text: &str| {
            let mut found: Vec<String> = text
                .match_indices("%{")
                .map(|(ix, _)| {
                    let rest = &text[ix + 2..];
                    rest[..rest.find('}').unwrap()].to_string()
                })
                .collect();
            found.sort();
            found
        };
        for key in keys_used_in_sources() {
            let Some(english) = backend.translate("en", &key) else {
                continue;
            };
            for language in Language::ALL {
                if let Some(text) = backend.translate(language.code(), &key) {
                    assert_eq!(
                        placeholders(&text),
                        placeholders(&english),
                        "{} {key}",
                        language.code()
                    );
                }
            }
        }
    }

    #[test]
    fn system_tags_map_to_languages() {
        assert_eq!(Language::from_tag("de-AT"), Some(Language::German));
        assert_eq!(Language::from_tag("ru_RU.UTF-8"), Some(Language::Russian));
        assert_eq!(Language::from_tag("zh-Hans-CN"), Some(Language::Chinese));
        assert_eq!(Language::from_tag("EN-us"), Some(Language::English));
        assert_eq!(Language::from_tag("tr-TR"), None);
        assert_eq!(Language::from_tag(""), None);
    }
}
