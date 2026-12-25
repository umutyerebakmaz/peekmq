//! What PeekMQ remembers between runs: preferences and saved connections,
//! in one JSON file in the user's configuration directory.
//!
//! Passwords are never written here; they go to the system keychain under
//! [`SavedConnection::keychain_key`].

use std::path::{Path, PathBuf};
use std::{fs, io};

use gpui_kit::Global;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::settings::Settings;

/// A connection the user asked to keep. An address and user name pair is
/// saved once.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedConnection {
    /// Optional label; empty shows the address.
    #[serde(default)]
    pub name: String,
    /// Management address, without credentials.
    pub address: String,
    pub username: String,
    /// Where AMQP is, when not where the Management API is.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub amqp: String,
    /// The password is in the system keychain.
    #[serde(default)]
    pub password_stored: bool,
}

impl SavedConnection {
    pub fn label(&self) -> &str {
        match self.name.is_empty() {
            true => &self.address,
            false => &self.name,
        }
    }

    pub fn is_same(&self, other: &Self) -> bool {
        self.address == other.address && self.username == other.username
    }

    /// Identifies the password in the system keychain.
    pub fn keychain_key(&self) -> String {
        format!("peekmq:{}#{}", self.address, self.username)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Store {
    /// `None` when the system has no configuration directory: nothing is kept.
    path: Option<PathBuf>,
    pub settings: Settings,
    /// Most recently used first.
    pub connections: Vec<SavedConnection>,
}

impl Global for Store {}

impl Store {
    pub fn load() -> Self {
        match dirs::config_dir() {
            Some(dir) => Self::load_from(dir.join("peekmq").join("settings.json")),
            None => Self::default(),
        }
    }

    /// Anything missing or unknown falls back to its default, so a file from
    /// another version still opens. A file that is not JSON is kept aside.
    fn load_from(path: PathBuf) -> Self {
        let root = match fs::read(&path) {
            Ok(bytes) => match serde_json::from_slice::<Map<String, Value>>(&bytes) {
                Ok(root) => root,
                Err(_) => {
                    let _ = fs::rename(&path, path.with_extension("json.bad"));
                    Map::new()
                }
            },
            Err(_) => Map::new(),
        };
        let connections = root
            .get("connections")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|c| SavedConnection::deserialize(c).ok())
            .collect();
        Self {
            path: Some(path),
            settings: Settings::from_json(&root),
            connections,
        }
    }

    pub fn save(&self) -> io::Result<()> {
        let Some(path) = &self.path else {
            return Ok(());
        };
        let mut root = self.settings.to_json();
        root.insert("connections".into(), json!(self.connections));
        let text = serde_json::to_string_pretty(&root)?;
        write_whole(path, &text)
    }

    /// Adds `connection`, or updates the one it matches, and puts it first.
    pub fn remember(&mut self, connection: SavedConnection) {
        self.forget(&connection);
        self.connections.insert(0, connection);
    }

    pub fn forget(&mut self, connection: &SavedConnection) {
        self.connections.retain(|c| !c.is_same(connection));
    }
}

/// Writes next to `path` first, so a crash never leaves half a file.
fn write_whole(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let draft = path.with_extension("json.new");
    fs::write(&draft, text)?;
    fs::rename(&draft, path)
}

#[cfg(test)]
mod tests {
    use super::{SavedConnection, Store};
    use crate::i18n::Language;
    use crate::settings::{Appearance, ChartRange, Refresh, Settings};
    use std::path::PathBuf;

    /// A settings file in a directory of its own, removed afterwards.
    struct TempFile(PathBuf);

    impl TempFile {
        fn new(test: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("peekmq-{test}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            Self(dir.join("settings.json"))
        }
    }

    impl Drop for TempFile {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
        }
    }

    fn connection(address: &str, name: &str) -> SavedConnection {
        SavedConnection {
            name: name.into(),
            address: address.into(),
            username: "guest".into(),
            amqp: "localhost:5673".into(),
            password_stored: true,
        }
    }

    #[test]
    fn settings_and_connections_survive_a_restart() {
        let file = TempFile::new("restart");
        let mut store = Store::load_from(file.0.clone());
        assert_eq!(store.settings, Settings::default());
        store.settings = Settings {
            language: Some(Language::Chinese),
            appearance: Appearance::Light,
            refresh: Refresh::Paused,
            chart_range: ChartRange::Minutes10,
            panel_width: 612,
            hidden_columns: vec!["type".into(), "consumers".into()],
        };
        store.remember(connection("https://mq.example.com", "prod"));
        store.save().unwrap();
        assert_eq!(Store::load_from(file.0.clone()), store);
    }

    #[test]
    fn unknown_values_fall_back_one_by_one() {
        let file = TempFile::new("unknown");
        std::fs::create_dir_all(file.0.parent().unwrap()).unwrap();
        std::fs::write(
            &file.0,
            r#"{"language": "xx", "appearance": "light", "refresh": 7,
                "connections": [{"address": 1}, {"address": "http://a", "username": "u"}]}"#,
        )
        .unwrap();
        let store = Store::load_from(file.0.clone());
        assert_eq!(store.settings.language, None);
        assert_eq!(store.settings.appearance, Appearance::Light);
        assert_eq!(store.settings.refresh, Refresh::Seconds5);
        assert_eq!(store.connections.len(), 1);
        assert_eq!(store.connections[0].label(), "http://a");
    }

    #[test]
    fn a_broken_file_is_kept_aside() {
        let file = TempFile::new("broken");
        std::fs::create_dir_all(file.0.parent().unwrap()).unwrap();
        std::fs::write(&file.0, "{ not json").unwrap();
        assert_eq!(
            Store::load_from(file.0.clone()).settings,
            Settings::default()
        );
        assert!(file.0.with_extension("json.bad").exists());
    }

    #[test]
    fn saving_the_same_connection_again_updates_and_moves_it_first() {
        let mut store = Store::default();
        store.remember(connection("http://a", "a"));
        store.remember(connection("http://b", "b"));
        store.remember(connection("http://a", "renamed"));
        let labels: Vec<_> = store.connections.iter().map(|c| c.label()).collect();
        assert_eq!(labels, ["renamed", "b"]);
    }
}
