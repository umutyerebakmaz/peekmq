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

/// How far back the charts of a queue go.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChartRange {
    /// The last minute, moving with the clock.
    Live,
    Minutes5,
    Minutes10,
}

impl ChartRange {
    pub const ALL: [Self; 3] = [Self::Live, Self::Minutes5, Self::Minutes10];

    /// Stable element id, independent of the language.
    pub fn id(self) -> &'static str {
        match self {
            Self::Live => "chart-live",
            Self::Minutes5 => "chart-5",
            Self::Minutes10 => "chart-10",
        }
    }

    pub fn minutes(self) -> u64 {
        match self {
            Self::Live => 1,
            Self::Minutes5 => 5,
            Self::Minutes10 => 10,
        }
    }

    pub fn secs(self) -> u64 {
        self.minutes() * 60
    }

    pub fn label(self) -> String {
        match self {
            Self::Live => t!("chart.live").into(),
            _ => t!("chart.minutes", count = self.minutes()).into(),
        }
    }

    pub fn hint(self) -> String {
        match self {
            Self::Live => t!("chart.live_hint").into(),
            _ => t!("chart.minutes_hint", count = self.minutes()).into(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    /// `None` follows the system language.
    pub language: Option<Language>,
    pub appearance: Appearance,
    pub refresh: Refresh,
    pub chart_range: ChartRange,
    /// How wide the detail panel is, in pixels.
    pub panel_width: u32,
    /// Keys of the queue table's columns that are turned off.
    pub hidden_columns: Vec<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: None,
            appearance: Appearance::Dark,
            refresh: Refresh::Seconds5,
            chart_range: ChartRange::Live,
            panel_width: 440,
            hidden_columns: Vec::new(),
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
        let chart_minutes = root.get("chart_minutes").and_then(Value::as_u64);
        Self {
            language: Language::ALL
                .into_iter()
                .find(|l| Some(l.code()) == language),
            appearance,
            refresh: Refresh::ALL
                .into_iter()
                .find(|r| Some(r.seconds()) == refresh)
                .unwrap_or(default.refresh),
            chart_range: ChartRange::ALL
                .into_iter()
                .find(|r| Some(r.minutes()) == chart_minutes)
                .unwrap_or(default.chart_range),
            panel_width: root
                .get("panel_width")
                .and_then(Value::as_u64)
                .and_then(|w| u32::try_from(w).ok())
                .unwrap_or(default.panel_width),
            hidden_columns: root
                .get("hidden_columns")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .filter_map(|key| key.as_str().map(str::to_string))
                .collect(),
        }
    }

    pub fn to_json(&self) -> Map<String, Value> {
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
        root.insert("chart_minutes".into(), json!(self.chart_range.minutes()));
        root.insert("panel_width".into(), json!(self.panel_width));
        root.insert("hidden_columns".into(), json!(self.hidden_columns));
        root
    }
}
