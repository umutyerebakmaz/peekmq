//! User preferences (in memory for now; saved to disk in a later slice).

use std::time::Duration;

use rust_i18n::t;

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
    pub language: Language,
    pub appearance: Appearance,
    pub refresh: Refresh,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            language: Language::from_system(),
            appearance: Appearance::Dark,
            refresh: Refresh::Seconds5,
        }
    }
}
