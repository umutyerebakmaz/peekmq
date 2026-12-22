//! User preferences. [`crate::store`] keeps them on disk.

use std::time::Duration;

use rust_i18n::t;
use serde_json::{Map, Value, json};

use crate::i18n::Language;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Self; 2] = [Self::Light, Self::Dark];

    /// Stable element id, independent of the language.
    pub fn id(self) -> &'static str {
        match self {
            Self::Light => "appearance-light",
            Self::Dark => "appearance-dark",
        }
    }

    pub fn label(self) -> String {
        match self {
            Self::Light => t!("settings.light"),
            Self::Dark => t!("settings.dark"),
        }
        .into()
    }
}

/// How often the broker is polled while connected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refresh {
    Seconds2,
    Seconds5,
    Seconds10,
    Seconds30,
    Paused,
}

impl Refresh {
    pub const ALL: [Self; 5] = [
        Self::Seconds2,
        Self::Seconds5,
        Self::Seconds10,
        Self::Seconds30,
        Self::Paused,
    ];

    /// Stable element id, independent of the language.
    pub fn id(self) -> &'static str {
        match self {
            Self::Seconds2 => "refresh-2",
            Self::Seconds5 => "refresh-5",
            Self::Seconds10 => "refresh-10",
            Self::Seconds30 => "refresh-30",
            Self::Paused => "refresh-paused",
        }
    }

    pub fn label(self) -> String {
        match self.interval() {
            Some(interval) => t!("settings.seconds", count = interval.as_secs()).into(),
            None => t!("settings.paused").into(),
        }
    }

    /// Seconds between polls as saved on disk; 0 is paused.
    fn seconds(self) -> u64 {
        self.interval().map_or(0, |i| i.as_secs())
    }

    /// `None` means no automatic refresh.
    pub fn interval(self) -> Option<Duration> {
        match self {
            Self::Seconds2 => Some(Duration::from_secs(2)),
            Self::Seconds5 => Some(Duration::from_secs(5)),
            Self::Seconds10 => Some(Duration::from_secs(10)),
            Self::Seconds30 => Some(Duration::from_secs(30)),
            Self::Paused => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `None` follows the system language.
    pub language: Option<Language>,
    pub appearance: Appearance,
    pub refresh: Refresh,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            appearance: Appearance::Dark,
            refresh: Refresh::Seconds5,
        }
    }
}

impl Settings {
    pub fn language(&self) -> Language {
        self.language.unwrap_or_else(Language::from_system)
    }

    /// Reads what it knows; anything else keeps its default.
    pub fn from_json(root: &Map<String, Value>) -> Self {
        let default = Self::default();
        let language = root.get("language").and_then(Value::as_str);
        let appearance = match root.get("appearance").and_then(Value::as_str) {
            Some("light") => Appearance::Light,
            Some("dark") => Appearance::Dark,
            _ => default.appearance,
        };
        let refresh = root.get("refresh").and_then(Value::as_u64);
        Self {
            language: Language::ALL
                .into_iter()
                .find(|l| Some(l.code()) == language),
            appearance,
            refresh: Refresh::ALL
                .into_iter()
                .find(|r| Some(r.seconds()) == refresh)
                .unwrap_or(default.refresh),
        }
    }

    pub fn to_json(self) -> Map<String, Value> {
        let mut root = Map::new();
        if let Some(language) = self.language {
            root.insert("language".into(), json!(language.code()));
        }
        let appearance = match self.appearance {
            Appearance::Light => "light",
            Appearance::Dark => "dark",
        };
        root.insert("appearance".into(), json!(appearance));
        root.insert("refresh".into(), json!(self.refresh.seconds()));
        root
    }
}
