//! User preferences (in memory for now; saved to disk in a later slice).

use std::time::Duration;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Appearance {
    Light,
    Dark,
}

impl Appearance {
    pub const ALL: [Self; 2] = [Self::Light, Self::Dark];

    pub fn label(self) -> &'static str {
        match self {
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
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

    pub fn label(self) -> &'static str {
        match self {
            Self::Seconds2 => "2 s",
            Self::Seconds5 => "5 s",
            Self::Seconds10 => "10 s",
            Self::Seconds30 => "30 s",
            Self::Paused => "Paused",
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
    pub appearance: Appearance,
    pub refresh: Refresh,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            appearance: Appearance::Dark,
            refresh: Refresh::Seconds5,
        }
    }
}
