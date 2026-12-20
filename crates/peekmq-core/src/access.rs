//! Users, permissions, topic permissions, virtual hosts and their limits.
//!
//! The app asks before anything destructive (deleting a user or a virtual
//! host, removing access); this module validates input and talks to the
//! Management API. Passwords are only ever sent to the broker: they are never
//! part of an error, and [`UserInput`]'s `Debug` hides them.

use std::collections::BTreeMap;
use std::fmt;

use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{Api, segment};
use crate::{ConnectionProfile, CoreError, QueueType};

/// Tags the broker itself knows. Others are allowed and kept as they are.
pub const KNOWN_USER_TAGS: [&str; 5] = [
    "administrator",
    "monitoring",
    "policymaker",
    "management",
    "impersonator",
];

/// A limit on a user or a virtual host.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum LimitKind {
    MaxConnections,
    MaxChannels,
    MaxQueues,
}

impl LimitKind {
    /// The limits a user can have.
    pub const USER: [Self; 2] = [Self::MaxConnections, Self::MaxChannels];
    /// The limits a virtual host can have.
    pub const VHOST: [Self; 2] = [Self::MaxConnections, Self::MaxQueues];

    pub fn key(self) -> &'static str {
        match self {
            Self::MaxConnections => "max-connections",
            Self::MaxChannels => "max-channels",
            Self::MaxQueues => "max-queues",
        }
    }

    fn from_key(key: &str) -> Option<Self> {
        match key {
            "max-connections" => Some(Self::MaxConnections),
            "max-channels" => Some(Self::MaxChannels),
            "max-queues" => Some(Self::MaxQueues),
            _ => None,
        }
    }
}

/// Limits that are set. A negative value means "no limit" to the broker,
/// so those are left out; `0` means "none allowed" and is kept.
pub type Limits = BTreeMap<LimitKind, u64>;

/// What a limit is set on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LimitTarget {
    User(String),
    Vhost(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UserInfo {
    pub name: String,
    pub tags: Vec<String>,
    /// `false` for users that log in another way (certificates, LDAP, …).
    pub has_password: bool,
    pub limits: Limits,
}

/// `configure`, `write` and `read` are regular expressions on resource names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Permission {
    pub user: String,
    pub vhost: String,
    pub configure: String,
    pub write: String,
    pub read: String,
}

/// Which routing keys a user may publish with (`write`) and bind or consume
/// with (`read`) on one topic exchange.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TopicPermission {
    pub user: String,
    pub vhost: String,
    pub exchange: String,
    pub write: String,
    pub read: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VhostInfo {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    /// `classic`, `quorum` or `stream`; empty when the broker does not say.
    pub default_queue_type: String,
    pub tracing: bool,
    /// The broker refuses to delete a protected virtual host.
    pub protected: bool,
    pub messages: u64,
    /// `(node, state)`, e.g. `("rabbit@host", "running")`, sorted by node.
    pub nodes: Vec<(String, String)>,
    pub limits: Limits,
}

impl VhostInfo {
    /// Nodes where this virtual host is not running.
    pub fn stopped_nodes(&self) -> Vec<String> {
        self.nodes
            .iter()
            .filter(|(_, state)| state != "running")
            .map(|(node, _)| node.clone())
            .collect()
    }
}

/// Everything the access pages show, read in one go.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccessData {
    /// Sorted by name.
    pub users: Vec<UserInfo>,
    /// Sorted by name.
    pub vhosts: Vec<VhostInfo>,
    /// Sorted by user, then vhost.
    pub permissions: Vec<Permission>,
    /// Sorted by user, then vhost, then exchange.
    pub topic_permissions: Vec<TopicPermission>,
}

impl AccessData {
    pub fn permissions_of_user<'a>(
        &'a self,
        user: &'a str,
    ) -> impl Iterator<Item = &'a Permission> {
        self.permissions.iter().filter(move |p| p.user == user)
    }

    pub fn permissions_in_vhost<'a>(
        &'a self,
        vhost: &'a str,
    ) -> impl Iterator<Item = &'a Permission> {
        self.permissions.iter().filter(move |p| p.vhost == vhost)
    }

    pub fn topic_permissions_of_user<'a>(
        &'a self,
        user: &'a str,
    ) -> impl Iterator<Item = &'a TopicPermission> {
        self.topic_permissions
            .iter()
            .filter(move |p| p.user == user)
    }
}

// ------------------------------------------------------------ input

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum AccessInputError {
    #[error("enter a name")]
    EmptyName,
    #[error("enter a password")]
    EmptyPassword,
    #[error("tags cannot contain commas")]
    TagWithComma,
    #[error("choose a virtual host")]
    NoVhost,
    #[error("enter an exchange")]
    NoExchange,
}

/// A new user, or changes to one. `password: None` keeps the current
/// password of an existing user.
#[derive(Clone, PartialEq, Eq)]
pub struct UserInput {
    pub name: String,
    pub password: Option<String>,
    pub tags: Vec<String>,
}

impl fmt::Debug for UserInput {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("UserInput")
            .field("name", &self.name)
            .field("password", &self.password.as_ref().map(|_| "***"))
            .field("tags", &self.tags)
            .finish()
    }
}

fn check_tags(tags: &[String]) -> Result<(), AccessInputError> {
    match tags.iter().any(|t| t.contains(',')) {
        true => Err(AccessInputError::TagWithComma),
        false => Ok(()),
    }
}

/// Trimmed, without empty entries or duplicates, in the order given.
pub fn clean_tags(tags: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tag in tags {
        let tag = tag.trim().to_string();
        if !tag.is_empty() && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

impl UserInput {
    /// `new` users need a password; existing ones may keep theirs.
    pub fn validate(&self, new: bool) -> Result<(), AccessInputError> {
        if self.name.trim().is_empty() {
            return Err(AccessInputError::EmptyName);
        }
        match (self.password.as_deref(), new) {
            (None, true) | (Some(""), _) => return Err(AccessInputError::EmptyPassword),
            _ => {}
        }
        check_tags(&self.tags)
    }
}

impl Permission {
    pub fn validate(&self) -> Result<(), AccessInputError> {
        if self.user.is_empty() {
            return Err(AccessInputError::EmptyName);
        }
        if self.vhost.is_empty() {
            return Err(AccessInputError::NoVhost);
        }
        Ok(())
    }
}

impl TopicPermission {
    pub fn validate(&self) -> Result<(), AccessInputError> {
        if self.user.is_empty() {
            return Err(AccessInputError::EmptyName);
        }
        if self.vhost.is_empty() {
            return Err(AccessInputError::NoVhost);
        }
        if self.exchange.trim().is_empty() {
            return Err(AccessInputError::NoExchange);
        }
        Ok(())
    }
}

/// A new virtual host, or new settings for one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VhostInput {
    pub name: String,
    pub description: String,
    pub tags: Vec<String>,
    pub default_queue_type: QueueType,
    pub tracing: bool,
}

impl VhostInput {
    pub fn validate(&self) -> Result<(), AccessInputError> {
        if self.name.trim().is_empty() {
            return Err(AccessInputError::EmptyName);
        }
        check_tags(&self.tags)
    }
}

// ------------------------------------------------------------ api shapes

/// `tags` is a list on RabbitMQ 3.9+ and a comma-separated string before.
#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum ApiTags {
    List(Vec<String>),
    Text(String),
}

impl Default for ApiTags {
    fn default() -> Self {
        Self::List(Vec::new())
    }
}

impl ApiTags {
    fn into_vec(self) -> Vec<String> {
        match self {
            Self::List(list) => clean_tags(list),
            Self::Text(text) => clean_tags(text.split(',').map(String::from)),
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiUser {
    name: String,
    tags: ApiTags,
    has_password: Option<bool>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiPermission {
    user: String,
    vhost: String,
    configure: String,
    write: String,
    read: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiTopicPermission {
    user: String,
    vhost: String,
    exchange: String,
    write: String,
    read: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiLimits {
    user: Option<String>,
    vhost: Option<String>,
    value: BTreeMap<String, Value>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiVhostMetadata {
    description: Option<String>,
    tags: Option<ApiTags>,
    default_queue_type: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiVhost {
    name: String,
    description: Option<String>,
    tags: Option<ApiTags>,
    default_queue_type: Option<String>,
    metadata: ApiVhostMetadata,
    tracing: bool,
    protected_from_deletion: bool,
    messages: u64,
    cluster_state: BTreeMap<String, String>,
}

fn limits(value: &BTreeMap<String, Value>) -> Limits {
    value
        .iter()
        .filter_map(|(key, value)| {
            let kind = LimitKind::from_key(key)?;
            let n = value.as_i64()?;
            u64::try_from(n).ok().map(|n| (kind, n))
        })
        .collect()
}

fn build(
    users: Vec<ApiUser>,
    vhosts: Vec<ApiVhost>,
    permissions: Vec<ApiPermission>,
    topic_permissions: Vec<ApiTopicPermission>,
    user_limits: Vec<ApiLimits>,
    vhost_limits: Vec<ApiLimits>,
) -> AccessData {
    let user_limits: BTreeMap<String, Limits> = user_limits
        .into_iter()
        .filter_map(|l| Some((l.user?, limits(&l.value))))
        .collect();
    let vhost_limits: BTreeMap<String, Limits> = vhost_limits
        .into_iter()
        .filter_map(|l| Some((l.vhost?, limits(&l.value))))
        .collect();

    let mut users: Vec<UserInfo> = users
        .into_iter()
        .map(|u| UserInfo {
            limits: user_limits.get(&u.name).cloned().unwrap_or_default(),
            has_password: u.has_password.unwrap_or(true),
            tags: u.tags.into_vec(),
            name: u.name,
        })
        .collect();
    users.sort_by(|a, b| a.name.cmp(&b.name));

    let mut vhosts: Vec<VhostInfo> = vhosts
        .into_iter()
        .map(|v| {
            let meta = v.metadata;
            VhostInfo {
                limits: vhost_limits.get(&v.name).cloned().unwrap_or_default(),
                description: v.description.or(meta.description).unwrap_or_default(),
                tags: v.tags.or(meta.tags).unwrap_or_default().into_vec(),
                default_queue_type: v
                    .default_queue_type
                    .or(meta.default_queue_type)
                    .unwrap_or_default(),
                tracing: v.tracing,
                protected: v.protected_from_deletion,
                messages: v.messages,
                nodes: v.cluster_state.into_iter().collect(),
                name: v.name,
            }
        })
        .collect();
    vhosts.sort_by(|a, b| a.name.cmp(&b.name));

    let mut permissions: Vec<Permission> = permissions
        .into_iter()
        .map(|p| Permission {
            user: p.user,
            vhost: p.vhost,
            configure: p.configure,
            write: p.write,
            read: p.read,
        })
        .collect();
    permissions.sort_by(|a, b| (&a.user, &a.vhost).cmp(&(&b.user, &b.vhost)));

    let mut topic_permissions: Vec<TopicPermission> = topic_permissions
        .into_iter()
        .map(|p| TopicPermission {
            user: p.user,
            vhost: p.vhost,
            exchange: p.exchange,
            write: p.write,
            read: p.read,
        })
        .collect();
    topic_permissions
        .sort_by(|a, b| (&a.user, &a.vhost, &a.exchange).cmp(&(&b.user, &b.vhost, &b.exchange)));

    AccessData {
        users,
        vhosts,
        permissions,
        topic_permissions,
    }
}

// ------------------------------------------------------------ reads

/// Reads users, virtual hosts, permissions and limits.
pub async fn load_access(profile: &ConnectionProfile) -> Result<AccessData, CoreError> {
    let api = Api::new(profile)?;
    let (users, vhosts, permissions, topic, user_limits, vhost_limits) = tokio::try_join!(
        api.get::<Vec<ApiUser>>("users"),
        api.get::<Vec<ApiVhost>>(
            "vhosts?columns=name,description,tags,default_queue_type,metadata,tracing,\
             protected_from_deletion,messages,cluster_state"
        ),
        api.get::<Vec<ApiPermission>>("permissions"),
        api.get::<Vec<ApiTopicPermission>>("topic-permissions"),
        api.get::<Vec<ApiLimits>>("user-limits"),
        api.get::<Vec<ApiLimits>>("vhost-limits"),
    )?;
    Ok(build(
        users,
        vhosts,
        permissions,
        topic,
        user_limits,
        vhost_limits,
    ))
}

// ------------------------------------------------------------ users

/// Creates a user, or replaces an existing user's tags and password.
/// With `password: None` the current password is kept: the broker drops a
/// password that a `PUT` leaves out, so its hash is read from the
/// definitions and sent back.
pub async fn save_user(
    profile: &ConnectionProfile,
    user: &UserInput,
    new: bool,
) -> Result<(), CoreError> {
    user.validate(new).map_err(CoreError::Access)?;
    let api = Api::new(profile)?;
    let name = user.name.trim();
    let tags = user.tags.join(",");
    let body = match &user.password {
        Some(password) => json!({ "password": password, "tags": tags }),
        None => match current_hash(&api, name).await? {
            Some((hash, algorithm)) => json!({
                "password_hash": hash,
                "hashing_algorithm": algorithm,
                "tags": tags,
            }),
            // A user without a password stays without one.
            None => json!({ "tags": tags }),
        },
    };
    api.put_json(&format!("users/{}", segment(name)), &body)
        .await
}

/// `(password_hash, hashing_algorithm)` of a user, `None` when it has no
/// password.
async fn current_hash(api: &Api<'_>, name: &str) -> Result<Option<(String, String)>, CoreError> {
    #[derive(Deserialize)]
    struct Definitions {
        #[serde(default)]
        users: Vec<DefinitionUser>,
    }
    #[derive(Deserialize)]
    struct DefinitionUser {
        name: String,
        #[serde(default)]
        password_hash: String,
        #[serde(default)]
        hashing_algorithm: String,
    }
    let definitions: Definitions = api.get("definitions").await?;
    let user = definitions
        .users
        .into_iter()
        .find(|u| u.name == name)
        .ok_or_else(|| CoreError::UserMissing(name.to_string()))?;
    Ok(match user.password_hash.is_empty() {
        true => None,
        false => Some((user.password_hash, user.hashing_algorithm)),
    })
}

/// Deletes a user with its permissions and limits. The broker closes the
/// user's open connections.
pub async fn delete_user(profile: &ConnectionProfile, name: &str) -> Result<(), CoreError> {
    Api::new(profile)?
        .delete(&format!("users/{}", segment(name)))
        .await
}

// ------------------------------------------------------------ permissions

pub async fn set_permission(
    profile: &ConnectionProfile,
    permission: &Permission,
) -> Result<(), CoreError> {
    permission.validate().map_err(CoreError::Access)?;
    Api::new(profile)?
        .put_json(
            &format!(
                "permissions/{}/{}",
                segment(&permission.vhost),
                segment(&permission.user)
            ),
            &json!({
                "configure": permission.configure,
                "write": permission.write,
                "read": permission.read,
            }),
        )
        .await
}

pub async fn clear_permission(
    profile: &ConnectionProfile,
    vhost: &str,
    user: &str,
) -> Result<(), CoreError> {
    Api::new(profile)?
        .delete(&format!("permissions/{}/{}", segment(vhost), segment(user)))
        .await
}

pub async fn set_topic_permission(
    profile: &ConnectionProfile,
    permission: &TopicPermission,
) -> Result<(), CoreError> {
    permission.validate().map_err(CoreError::Access)?;
    Api::new(profile)?
        .put_json(
            &topic_path(&permission.vhost, &permission.user),
            &json!({
                "exchange": permission.exchange.trim(),
                "write": permission.write,
                "read": permission.read,
            }),
        )
        .await
}

fn topic_path(vhost: &str, user: &str) -> String {
    format!("topic-permissions/{}/{}", segment(vhost), segment(user))
}

/// Removes a user's topic permission on one exchange. The API can only
/// delete all of a user's topic permissions in a virtual host, so the others
/// are written back afterwards.
pub async fn clear_topic_permission(
    profile: &ConnectionProfile,
    vhost: &str,
    user: &str,
    exchange: &str,
) -> Result<(), CoreError> {
    let api = Api::new(profile)?;
    let path = topic_path(vhost, user);
    let current: Vec<ApiTopicPermission> = api.get(&path).await?;
    api.delete(&path).await?;
    for keep in current.into_iter().filter(|p| p.exchange != exchange) {
        api.put_json(
            &path,
            &json!({ "exchange": keep.exchange, "write": keep.write, "read": keep.read }),
        )
        .await?;
    }
    Ok(())
}

// ------------------------------------------------------------ limits

/// Sets a limit, or removes it with `None`.
pub async fn set_limit(
    profile: &ConnectionProfile,
    target: &LimitTarget,
    kind: LimitKind,
    value: Option<u64>,
) -> Result<(), CoreError> {
    let path = match target {
        LimitTarget::User(name) => format!("user-limits/{}/{}", segment(name), kind.key()),
        LimitTarget::Vhost(name) => format!("vhost-limits/{}/{}", segment(name), kind.key()),
    };
    let api = Api::new(profile)?;
    match value {
        Some(value) => api.put_json(&path, &json!({ "value": value })).await,
        // Removing a limit that is not set is fine.
        None => match api.delete(&path).await {
            Err(CoreError::Http(reason)) if reason.contains("404") => Ok(()),
            other => other,
        },
    }
}

// ------------------------------------------------------------ virtual hosts

/// Creates a virtual host, or changes its description, tags, default queue
/// type and tracing.
pub async fn save_vhost(profile: &ConnectionProfile, vhost: &VhostInput) -> Result<(), CoreError> {
    vhost.validate().map_err(CoreError::Access)?;
    Api::new(profile)?
        .put_json(
            &format!("vhosts/{}", segment(vhost.name.trim())),
            &json!({
                "description": vhost.description.trim(),
                "tags": vhost.tags.join(","),
                "default_queue_type": vhost.default_queue_type.as_str(),
                "tracing": vhost.tracing,
            }),
        )
        .await
}

/// Turns the firehose tracer of a virtual host on or off and returns whether
/// it was on before. The API replaces description, tags and default queue
/// type on every write, so the current ones are read and written back.
pub async fn set_vhost_tracing(
    profile: &ConnectionProfile,
    name: &str,
    on: bool,
) -> Result<bool, CoreError> {
    let api = Api::new(profile)?;
    let path = format!("vhosts/{}", segment(name));
    let current: ApiVhost = api.get(&path).await?;
    let was_on = current.tracing;
    if was_on != on {
        api.put_json(&path, &tracing_body(current, on)).await?;
    }
    Ok(was_on)
}

fn tracing_body(vhost: ApiVhost, on: bool) -> Value {
    let meta = vhost.metadata;
    let mut body = json!({
        "description": vhost.description.or(meta.description).unwrap_or_default(),
        "tags": vhost.tags.or(meta.tags).unwrap_or_default().into_vec().join(","),
        "tracing": on,
    });
    // Older brokers have no default queue type; do not invent one.
    if let Some(kind) = vhost
        .default_queue_type
        .or(meta.default_queue_type)
        .filter(|k| !k.is_empty() && k != "undefined")
    {
        body["default_queue_type"] = Value::String(kind);
    }
    body
}

/// Deletes a virtual host with every queue, exchange, binding, message and
/// permission in it.
pub async fn delete_vhost(profile: &ConnectionProfile, name: &str) -> Result<(), CoreError> {
    Api::new(profile)?
        .delete(&format!("vhosts/{}", segment(name)))
        .await
}

/// Starts a virtual host that stopped on `node` (after too many errors).
pub async fn restart_vhost(
    profile: &ConnectionProfile,
    name: &str,
    node: &str,
) -> Result<(), CoreError> {
    Api::new(profile)?
        .post(
            &format!("vhosts/{}/start/{}", segment(name), segment(node)),
            &json!({}),
        )
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> AccessData {
        let users: Vec<ApiUser> = serde_json::from_value(json!([
            {"name": "zed", "tags": "management, monitoring,", "has_password": false},
            {"name": "admin", "tags": ["administrator"], "has_password": true, "limits": {}},
        ]))
        .unwrap();
        let vhosts: Vec<ApiVhost> = serde_json::from_value(json!([
            {"name": "orders", "messages": 3,
             "metadata": {"description": "Orders", "tags": ["prod"], "default_queue_type": "quorum"},
             "cluster_state": {"rabbit@b": "stopped", "rabbit@a": "running"}},
            {"name": "/", "description": "Default", "tags": [], "default_queue_type": "classic",
             "protected_from_deletion": true, "tracing": true,
             "cluster_state": {"rabbit@a": "running"}},
        ]))
        .unwrap();
        let permissions: Vec<ApiPermission> = serde_json::from_value(json!([
            {"user": "zed", "vhost": "orders", "configure": "", "write": ".*", "read": ".*"},
            {"user": "admin", "vhost": "/", "configure": ".*", "write": ".*", "read": ".*"},
        ]))
        .unwrap();
        let topic: Vec<ApiTopicPermission> = serde_json::from_value(json!([
            {"user": "zed", "vhost": "orders", "exchange": "amq.topic", "write": "^a", "read": ""},
        ]))
        .unwrap();
        let user_limits: Vec<ApiLimits> = serde_json::from_value(json!([
            {"user": "zed", "value": {"max-connections": 5, "max-channels": -1, "other": 1}},
        ]))
        .unwrap();
        let vhost_limits: Vec<ApiLimits> = serde_json::from_value(json!([
            {"vhost": "orders", "value": {"max-queues": 0}},
        ]))
        .unwrap();
        build(users, vhosts, permissions, topic, user_limits, vhost_limits)
    }

    #[test]
    fn builds_users_with_tags_and_limits() {
        let d = data();
        let names: Vec<_> = d.users.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(names, ["admin", "zed"]);
        let zed = &d.users[1];
        assert_eq!(zed.tags, ["management", "monitoring"]);
        assert!(!zed.has_password);
        // -1 is "no limit" and unknown keys are ignored.
        assert_eq!(zed.limits, Limits::from([(LimitKind::MaxConnections, 5)]));
        assert!(d.users[0].limits.is_empty());
    }

    #[test]
    fn tracing_writes_keep_the_vhost_settings() {
        let vhost: ApiVhost = serde_json::from_value(json!({
            "name": "orders", "description": "Orders", "tags": ["prod", "eu"],
            "default_queue_type": "quorum", "tracing": false
        }))
        .unwrap();
        assert_eq!(
            tracing_body(vhost, true),
            json!({"description": "Orders", "tags": "prod,eu", "default_queue_type": "quorum", "tracing": true})
        );
        let old: ApiVhost = serde_json::from_value(json!({"name": "/", "tracing": true})).unwrap();
        assert_eq!(
            tracing_body(old, false),
            json!({"description": "", "tags": "", "tracing": false})
        );
    }

    #[test]
    fn builds_vhosts_from_fields_or_metadata() {
        let d = data();
        let root = &d.vhosts[0];
        assert_eq!(root.name, "/");
        assert!(root.protected && root.tracing);
        assert!(root.stopped_nodes().is_empty());
        let orders = &d.vhosts[1];
        assert_eq!(orders.description, "Orders");
        assert_eq!(orders.tags, ["prod"]);
        assert_eq!(orders.default_queue_type, "quorum");
        assert_eq!(orders.messages, 3);
        assert_eq!(orders.stopped_nodes(), ["rabbit@b"]);
        assert_eq!(orders.limits, Limits::from([(LimitKind::MaxQueues, 0)]));
    }

    #[test]
    fn groups_permissions() {
        let d = data();
        assert_eq!(d.permissions[0].user, "admin");
        assert_eq!(d.permissions_of_user("zed").count(), 1);
        assert_eq!(d.permissions_in_vhost("/").count(), 1);
        assert_eq!(d.topic_permissions_of_user("zed").count(), 1);
        assert_eq!(d.topic_permissions_of_user("admin").count(), 0);
    }

    #[test]
    fn validates_input() {
        let user = |name: &str, password: Option<&str>, tags: &[&str]| UserInput {
            name: name.into(),
            password: password.map(String::from),
            tags: tags.iter().map(|t| t.to_string()).collect(),
        };
        let secret = ["s", "3"].join("");
        assert_eq!(
            user(" ", Some(&secret), &[]).validate(true),
            Err(AccessInputError::EmptyName)
        );
        assert_eq!(
            user("a", None, &[]).validate(true),
            Err(AccessInputError::EmptyPassword)
        );
        assert_eq!(user("a", None, &[]).validate(false), Ok(()));
        assert_eq!(
            user("a", Some(""), &[]).validate(false),
            Err(AccessInputError::EmptyPassword)
        );
        assert_eq!(
            user("a", Some(&secret), &["x,y"]).validate(true),
            Err(AccessInputError::TagWithComma)
        );
        assert!(!format!("{:?}", user("a", Some(&secret), &[])).contains(&secret));

        let topic = TopicPermission {
            user: "a".into(),
            vhost: "/".into(),
            exchange: " ".into(),
            write: ".*".into(),
            read: ".*".into(),
        };
        assert_eq!(topic.validate(), Err(AccessInputError::NoExchange));
    }

    #[test]
    fn cleans_tags() {
        assert_eq!(
            clean_tags(["a ", "", "b", "a"].map(String::from)),
            ["a", "b"]
        );
    }
}
