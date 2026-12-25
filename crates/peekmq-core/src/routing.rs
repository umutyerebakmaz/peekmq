//! How messages travel through a virtual host: which exchanges lead to which
//! queues, and where dead letters and unroutable messages go from there.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use serde::Deserialize;
use serde_json::{Map, Value};

use crate::api::Api;
use crate::{ConnectionProfile, CoreError};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NodeKind {
    Exchange,
    Queue,
}

/// An exchange or a queue on the map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RouteNode {
    pub kind: NodeKind,
    pub name: String,
    /// `topic`, `fanout`, `quorum`, … Empty when the node is missing.
    pub type_name: String,
    /// Messages in a queue; 0 for an exchange.
    pub messages: u64,
    /// Something sends messages here, but it does not exist: they are lost.
    pub missing: bool,
}

/// Why messages move from one node to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RouteKind {
    Binding,
    /// A queue's dead letters.
    DeadLetter,
    /// What an exchange cannot route itself.
    Alternate,
}

/// All routes of one kind between two nodes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Route {
    /// Indexes into [`RoutingMap::nodes`].
    pub from: usize,
    pub to: usize,
    pub kind: RouteKind,
    /// Routing keys, sorted. Bindings without a key say nothing here; for
    /// dead letters it is the key the queue sets, if it sets one.
    pub keys: Vec<String>,
}

/// One virtual host. The default exchange's implicit binding to every queue
/// is left out, as are `amq.*` exchanges nothing uses.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoutingMap {
    pub nodes: Vec<RouteNode>,
    pub routes: Vec<Route>,
}

impl RoutingMap {
    /// The node and everything before and after it. Other queues that share
    /// an exchange further on are not part of it.
    pub fn path(&self, node: usize) -> BTreeSet<usize> {
        let mut path = BTreeSet::from([node]);
        for forward in [true, false] {
            let mut next: HashMap<usize, Vec<usize>> = HashMap::new();
            for r in &self.routes {
                let (a, b) = if forward {
                    (r.from, r.to)
                } else {
                    (r.to, r.from)
                };
                next.entry(a).or_default().push(b);
            }
            let mut seen = BTreeSet::from([node]);
            let mut open = vec![node];
            while let Some(at) = open.pop() {
                for to in next.get(&at).into_iter().flatten() {
                    if seen.insert(*to) {
                        open.push(*to);
                    }
                }
            }
            path.extend(seen);
        }
        path
    }

    /// Only these nodes and the routes between them.
    pub fn only(&self, keep: &BTreeSet<usize>) -> Self {
        let place: HashMap<usize, usize> = keep.iter().enumerate().map(|(n, o)| (*o, n)).collect();
        Self {
            nodes: keep
                .iter()
                .filter_map(|ix| self.nodes.get(*ix).cloned())
                .collect(),
            routes: self
                .routes
                .iter()
                .filter_map(|r| {
                    Some(Route {
                        from: *place.get(&r.from)?,
                        to: *place.get(&r.to)?,
                        ..r.clone()
                    })
                })
                .collect(),
        }
    }

    pub fn find(&self, kind: NodeKind, name: &str) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| n.kind == kind && n.name == name)
    }
}

// ------------------------------------------------------------ api shapes

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiQueue {
    name: String,
    vhost: String,
    #[serde(rename = "type")]
    kind: String,
    messages: u64,
    arguments: Map<String, Value>,
    /// `[]` or null when no policy applies.
    effective_policy_definition: Value,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiExchange {
    name: String,
    vhost: String,
    #[serde(rename = "type")]
    kind: String,
    arguments: Map<String, Value>,
    /// The policy's name; exchanges do not list what it sets.
    policy: Option<String>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiBinding {
    source: String,
    vhost: String,
    destination: String,
    destination_type: String,
    routing_key: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct ApiPolicy {
    name: String,
    vhost: String,
    definition: Map<String, Value>,
}

/// A queue argument wins over a policy.
fn setting<'a>(
    arguments: &'a Map<String, Value>,
    policy: &'a Value,
    name: &str,
) -> Option<&'a str> {
    arguments
        .get(&format!("x-{name}"))
        .or_else(|| policy.get(name))
        .and_then(Value::as_str)
}

/// The map of every virtual host, by name.
pub async fn load_routing(
    profile: &ConnectionProfile,
) -> Result<BTreeMap<String, RoutingMap>, CoreError> {
    let api = Api::new(profile)?;
    let queues: Vec<ApiQueue> = api
        .get("queues?columns=name,vhost,type,messages,arguments,effective_policy_definition")
        .await?;
    let exchanges: Vec<ApiExchange> = api
        .get("exchanges?columns=name,vhost,type,arguments,policy")
        .await?;
    let bindings: Vec<ApiBinding> = api
        .get("bindings?columns=source,vhost,destination,destination_type,routing_key")
        .await?;
    // Reading policies takes more rights than the rest. Without them only an
    // alternate exchange that a policy sets is missing from the map.
    let policies: Vec<ApiPolicy> = if exchanges
        .iter()
        .any(|e| e.policy.as_deref().is_some_and(|p| !p.is_empty()))
    {
        api.get("policies").await.unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(build(&queues, &exchanges, &bindings, &policies))
}

/// One virtual host's map while it is put together.
#[derive(Default)]
struct Builder {
    map: RoutingMap,
    places: HashMap<(NodeKind, String), usize>,
    routes: BTreeMap<(usize, usize, RouteKind), BTreeSet<String>>,
}

impl Builder {
    /// The node's place; one that nobody declared is added as missing.
    fn place(&mut self, kind: NodeKind, name: &str) -> usize {
        if let Some(place) = self.places.get(&(kind, name.to_string())) {
            return *place;
        }
        self.add(RouteNode {
            kind,
            name: name.into(),
            type_name: String::new(),
            messages: 0,
            missing: true,
        })
    }

    fn add(&mut self, node: RouteNode) -> usize {
        let place = self.map.nodes.len();
        self.places.insert((node.kind, node.name.clone()), place);
        self.map.nodes.push(node);
        place
    }

    fn connect(&mut self, from: usize, to: usize, kind: RouteKind, key: Option<&str>) {
        let keys = self.routes.entry((from, to, kind)).or_default();
        keys.extend(key.filter(|k| !k.is_empty()).map(String::from));
    }

    fn finish(mut self) -> RoutingMap {
        self.map.routes = self
            .routes
            .into_iter()
            .map(|((from, to, kind), keys)| Route {
                from,
                to,
                kind,
                keys: keys.into_iter().collect(),
            })
            .collect();
        let used: BTreeSet<usize> = (self.map.routes.iter())
            .flat_map(|r| [r.from, r.to])
            .collect();
        let builtin = |n: &RouteNode| {
            n.kind == NodeKind::Exchange && (n.name.is_empty() || n.name.starts_with("amq."))
        };
        let keep = (self.map.nodes.iter().enumerate())
            .filter(|(ix, n)| used.contains(ix) || !builtin(n))
            .map(|(ix, _)| ix)
            .collect();
        self.map.only(&keep)
    }
}

fn build(
    queues: &[ApiQueue],
    exchanges: &[ApiExchange],
    bindings: &[ApiBinding],
    policies: &[ApiPolicy],
) -> BTreeMap<String, RoutingMap> {
    let mut maps: BTreeMap<&str, Builder> = BTreeMap::new();
    let mut sorted: Vec<&ApiExchange> = exchanges.iter().collect();
    sorted.sort_by(|a, b| a.name.cmp(&b.name));
    for e in &sorted {
        maps.entry(&e.vhost).or_default().add(RouteNode {
            kind: NodeKind::Exchange,
            name: e.name.clone(),
            type_name: e.kind.clone(),
            messages: 0,
            missing: false,
        });
    }
    let mut sorted_queues: Vec<&ApiQueue> = queues.iter().collect();
    sorted_queues.sort_by(|a, b| a.name.cmp(&b.name));
    for q in &sorted_queues {
        maps.entry(&q.vhost).or_default().add(RouteNode {
            kind: NodeKind::Queue,
            name: q.name.clone(),
            type_name: q.kind.clone(),
            messages: q.messages,
            missing: false,
        });
    }

    for b in bindings.iter().filter(|b| !b.source.is_empty()) {
        let Some(map) = maps.get_mut(b.vhost.as_str()) else {
            continue;
        };
        let kind = match b.destination_type.as_str() {
            "exchange" => NodeKind::Exchange,
            _ => NodeKind::Queue,
        };
        let from = map.place(NodeKind::Exchange, &b.source);
        let to = map.place(kind, &b.destination);
        map.connect(from, to, RouteKind::Binding, Some(&b.routing_key));
    }
    for e in sorted {
        let policy = (policies.iter())
            .find(|p| p.vhost == e.vhost && Some(p.name.as_str()) == e.policy.as_deref())
            .and_then(|p| p.definition.get("alternate-exchange"));
        let target = e.arguments.get("alternate-exchange").or(policy);
        let (Some(target), Some(map)) = (
            target.and_then(Value::as_str),
            maps.get_mut(e.vhost.as_str()),
        ) else {
            continue;
        };
        let from = map.place(NodeKind::Exchange, &e.name);
        let to = map.place(NodeKind::Exchange, target);
        map.connect(from, to, RouteKind::Alternate, None);
    }
    for q in sorted_queues {
        let policy = &q.effective_policy_definition;
        let (Some(exchange), Some(map)) = (
            setting(&q.arguments, policy, "dead-letter-exchange"),
            maps.get_mut(q.vhost.as_str()),
        ) else {
            continue;
        };
        let key = setting(&q.arguments, policy, "dead-letter-routing-key");
        let from = map.place(NodeKind::Queue, &q.name);
        // The default exchange routes to the queue the key names.
        let to = match (exchange, key) {
            ("", Some(queue)) => map.place(NodeKind::Queue, queue),
            _ => map.place(NodeKind::Exchange, exchange),
        };
        map.connect(from, to, RouteKind::DeadLetter, key);
    }
    maps.into_iter()
        .map(|(vhost, map)| (vhost.to_string(), map.finish()))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parse<T: serde::de::DeserializeOwned>(value: Value) -> T {
        serde_json::from_value(value).unwrap()
    }

    fn sample() -> RoutingMap {
        let queues: Vec<ApiQueue> = parse(json!([
            {"name": "paid", "vhost": "/", "type": "quorum", "messages": 4,
             "arguments": {"x-dead-letter-exchange": "dlx"},
             "effective_policy_definition": {"dead-letter-exchange": "ignored"}},
            {"name": "retry", "vhost": "/", "type": "classic", "arguments": {},
             "effective_policy_definition":
                {"dead-letter-exchange": "", "dead-letter-routing-key": "paid"}},
            {"name": "alone", "vhost": "/", "type": "classic",
             "effective_policy_definition": []},
            {"name": "lossy", "vhost": "/", "type": "classic",
             "arguments": {"x-dead-letter-exchange": "gone"}},
            {"name": "other", "vhost": "b", "type": "classic"}
        ]));
        let exchanges: Vec<ApiExchange> = parse(json!([
            {"name": "", "vhost": "/", "type": "direct"},
            {"name": "amq.topic", "vhost": "/", "type": "topic"},
            {"name": "orders", "vhost": "/", "type": "topic", "policy": "ae"},
            {"name": "dlx", "vhost": "/", "type": "fanout",
             "arguments": {"alternate-exchange": "orders"}}
        ]));
        let bindings: Vec<ApiBinding> = parse(json!([
            {"source": "", "vhost": "/", "destination": "paid",
             "destination_type": "queue", "routing_key": "paid"},
            {"source": "orders", "vhost": "/", "destination": "paid",
             "destination_type": "queue", "routing_key": "paid.#"},
            {"source": "orders", "vhost": "/", "destination": "paid",
             "destination_type": "queue", "routing_key": "created"},
            {"source": "dlx", "vhost": "/", "destination": "retry",
             "destination_type": "queue", "routing_key": ""}
        ]));
        let policies: Vec<ApiPolicy> = parse(json!([
            {"name": "ae", "vhost": "b", "definition": {"alternate-exchange": "wrong"}},
            {"name": "ae", "vhost": "/", "definition": {"alternate-exchange": "dlx"}}
        ]));
        let mut maps = build(&queues, &exchanges, &bindings, &policies);
        assert_eq!(maps.len(), 2);
        assert_eq!(maps["b"].nodes.len(), 1);
        maps.remove("/").unwrap()
    }

    fn routes(map: &RoutingMap) -> Vec<(&str, &str, RouteKind, String)> {
        let name = |ix: usize| map.nodes[ix].name.as_str();
        let mut routes: Vec<_> = (map.routes.iter())
            .map(|r| (name(r.from), name(r.to), r.kind, r.keys.join(" ")))
            .collect();
        routes.sort();
        routes
    }

    #[test]
    fn follows_bindings_dead_letters_and_alternates() {
        use RouteKind::*;
        assert_eq!(
            routes(&sample()),
            [
                ("dlx", "orders", Alternate, String::new()),
                ("dlx", "retry", Binding, String::new()),
                ("lossy", "gone", DeadLetter, String::new()),
                ("orders", "dlx", Alternate, String::new()),
                ("orders", "paid", Binding, "created paid.#".into()),
                ("paid", "dlx", DeadLetter, String::new()),
                ("retry", "paid", DeadLetter, "paid".into()),
            ]
        );
    }

    #[test]
    fn unused_builtins_are_left_out_and_missing_targets_marked() {
        let map = sample();
        let missing: Vec<_> = (map.nodes.iter())
            .filter(|n| n.missing)
            .map(|n| n.name.as_str())
            .collect();
        assert_eq!(missing, ["gone"]);
        assert_eq!(map.find(NodeKind::Exchange, ""), None);
        assert_eq!(map.find(NodeKind::Exchange, "amq.topic"), None);
        assert!(map.find(NodeKind::Queue, "alone").is_some());
    }

    #[test]
    fn a_path_leaves_out_what_is_beside_it() {
        let map = sample();
        let lossy = map.find(NodeKind::Queue, "lossy").unwrap();
        let path = map.only(&map.path(lossy));
        assert_eq!(
            routes(&path),
            [("lossy", "gone", RouteKind::DeadLetter, String::new())]
        );
        let paid = map.path(map.find(NodeKind::Queue, "paid").unwrap());
        assert_eq!(paid.len(), 4, "a loop ends");
    }
}
