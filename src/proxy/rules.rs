//! Traffic rules: saved sets, each a graph drawn on a canvas. Traffic
//! enters at the Traffic node; every path from it through condition nodes
//! to a result node is one rule (all its conditions must match; a
//! condition's values are alternatives). Branches are tried top to bottom,
//! by where their nodes sit; the first path that matches decides, and
//! anything unmatched takes the set's fallback.

use std::collections::{HashMap, HashSet};
use uuid::Uuid;
use std::net::IpAddr;

use serde::{Deserialize, Serialize};

use super::outbound::PROXY;

pub const TRAFFIC: &str = "traffic";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Action {
    Proxy,
    /// A stable library ID, never a provider name or share link.
    Server(Uuid),
    Direct,
    Block,
}

impl Action {
    pub const BUILT_IN: [Action; 3] = [Action::Proxy, Action::Direct, Action::Block];

    pub fn label(self) -> &'static str {
        match self {
            Action::Proxy => "Proxy",
            Action::Server(_) => "Specific server",
            Action::Direct => "Direct",
            Action::Block => "Block",
        }
    }

    fn target(self, names: &HashMap<Uuid, String>) -> &str {
        match self {
            Action::Proxy => PROXY,
            // A deleted server must never fall through to Direct or the active proxy.
            Action::Server(id) => names.get(&id).map(String::as_str).unwrap_or("REJECT"),
            Action::Direct => "DIRECT",
            Action::Block => "REJECT",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Match {
    /// An application bundle (or executable): every process inside it.
    App,
    /// Exactly this domain.
    Domain,
    /// The domain and all its subdomains.
    Subdomains,
    /// A wildcard mask, like `*.google.com`.
    Mask,
    /// An IP address or CIDR range.
    Ip,
}

impl Match {
    pub const ALL: [Match; 5] = [Match::Subdomains, Match::Domain, Match::Mask, Match::App, Match::Ip];

    pub fn label(self) -> &'static str {
        match self {
            Match::App => "App",
            Match::Domain => "Exact domain",
            Match::Subdomains => "Domain + subdomains",
            Match::Mask => "Mask",
            Match::Ip => "IP / range",
        }
    }

    pub fn placeholder(self) -> &'static str {
        match self {
            Match::App => "Application name",
            Match::Domain => "example.com (not www.example.com)",
            Match::Subdomains => "google.com (also mail.google.com…)",
            Match::Mask => "*.google.com",
            Match::Ip => "1.1.1.1 or 10.0.0.0/8",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "node", rename_all = "kebab-case")]
pub enum NodeKind {
    /// Where every connection starts; there's exactly one.
    Traffic,
    Condition {
        #[serde(rename = "match")]
        kind: Match,
        /// Any of these matches.
        values: Vec<String>,
        /// Matches when none of the values do.
        #[serde(default)]
        negate: bool,
    },
    Result { action: Action },
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Node {
    pub id: String,
    /// What the user calls it ("Streaming", "Block ads"); shown on the canvas.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Position on the canvas.
    pub x: f32,
    pub y: f32,
    #[serde(flatten)]
    pub kind: NodeKind,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Edge {
    pub from: String,
    pub to: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Graph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
}

/// A rule from before rule sets were graphs, converted when loaded.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlatRule {
    #[serde(rename = "match")]
    pub kind: Match,
    pub value: String,
    pub action: Action,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuleSet {
    pub id: String,
    pub name: String,
    /// What happens to traffic no path matches.
    pub fallback: Action,
    #[serde(default)]
    pub graph: Graph,
    #[serde(default, skip_serializing)]
    rules: Vec<FlatRule>,
}

/// Session snapshot for the core and TUN helper. Only the rule set is saved.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Routes {
    #[serde(flatten)]
    pub set: RuleSet,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<super::Connection>,
}

impl RuleSet {
    pub fn has_server_actions(&self) -> bool {
        matches!(self.fallback, Action::Server(_)) || self.graph.nodes.iter().any(|node| {
            matches!(node.kind, NodeKind::Result { action: Action::Server(_) })
        })
    }

    /// Disconnected nodes and unfinished paths must not start extra proxies.
    pub fn server_ids(&self) -> HashSet<Uuid> {
        let mut ids = HashSet::new();
        let mut collect = |action| {
            if let Action::Server(id) = action {
                ids.insert(id);
            }
        };
        self.graph.visit_paths(|_, action| collect(action));
        collect(self.fallback);
        ids
    }

    pub fn new(name: String) -> RuleSet {
        let mut set = RuleSet {
            id: new_id(),
            name,
            fallback: Action::Proxy,
            graph: Graph::default(),
            rules: Vec::new(),
        };
        set.graph.ensure_traffic();
        set
    }

    /// Turns old flat rules into a graph, and makes sure there's a Traffic node.
    pub fn upgrade(&mut self) {
        self.graph.ensure_traffic();
        let rules = std::mem::take(&mut self.rules);
        let mut results: Vec<(Action, String)> = Vec::new();
        for (i, rule) in rules.into_iter().enumerate() {
            let y = 40. + i as f32 * 110.;
            let condition = self.graph.add_node(
                NodeKind::Condition {
                    kind: rule.kind,
                    values: vec![rule.value],
                    negate: false,
                },
                340.,
                y,
            );
            let result = match results.iter().find(|(a, _)| *a == rule.action) {
                Some((_, id)) => id.clone(),
                None => {
                    let id = self.graph.add_node(
                        NodeKind::Result { action: rule.action },
                        680.,
                        40. + results.len() as f32 * 110.,
                    );
                    results.push((rule.action, id.clone()));
                    id
                }
            };
            self.graph.connect(TRAFFIC, &condition).ok();
            self.graph.connect(&condition, &result).ok();
        }
    }
}

pub fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

impl Graph {
    pub fn ensure_traffic(&mut self) {
        if !self.nodes.iter().any(|n| n.kind == NodeKind::Traffic) {
            self.nodes.insert(
                0,
                Node {
                    id: TRAFFIC.into(),
                    name: None,
                    x: 40.,
                    y: 160.,
                    kind: NodeKind::Traffic,
                },
            );
        }
    }

    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn node_mut(&mut self, id: &str) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }

    pub fn add_node(&mut self, kind: NodeKind, x: f32, y: f32) -> String {
        let id = new_id();
        self.nodes.push(Node {
            id: id.clone(),
            name: None,
            x,
            y,
            kind,
        });
        id
    }

    /// Removes a node and its wires (the Traffic node stays).
    pub fn remove_node(&mut self, id: &str) {
        if id == TRAFFIC {
            return;
        }
        self.nodes.retain(|n| n.id != id);
        self.edges.retain(|e| e.from != id && e.to != id);
    }

    pub fn disconnect(&mut self, from: &str, to: &str) {
        self.edges.retain(|e| !(e.from == from && e.to == to));
    }

    /// Whether `from`'s output may be wired to `to`'s input; the error says why not.
    pub fn can_connect(&self, from: &str, to: &str) -> Result<(), String> {
        let (Some(source), Some(target)) = (self.node(from), self.node(to)) else {
            return Err("That node is gone".into());
        };
        if from == to {
            return Err("A node can't lead to itself".into());
        }
        if matches!(source.kind, NodeKind::Result { .. }) {
            return Err("A result ends the path".into());
        }
        if target.kind == NodeKind::Traffic {
            return Err("Nothing leads into Traffic".into());
        }
        if self.edges.iter().any(|e| e.from == from && e.to == to) {
            return Err("Already connected".into());
        }
        if self.reaches(to, from) {
            return Err("That would make a loop".into());
        }
        Ok(())
    }

    /// Wires `from`'s output to `to`'s input, if that makes sense.
    pub fn connect(&mut self, from: &str, to: &str) -> Result<(), String> {
        self.can_connect(from, to)?;
        self.edges.push(Edge {
            from: from.into(),
            to: to.into(),
        });
        Ok(())
    }

    fn reaches(&self, from: &str, to: &str) -> bool {
        let mut seen = HashSet::new();
        let mut stack = vec![from.to_string()];
        while let Some(id) = stack.pop() {
            if id == to {
                return true;
            }
            if seen.insert(id.clone()) {
                stack.extend(self.edges.iter().filter(|e| e.from == id).map(|e| e.to.clone()));
            }
        }
        false
    }

    /// A node's outgoing wires, in the order they're tried: top to bottom.
    pub fn outputs(&self, id: &str) -> Vec<&Edge> {
        let mut edges: Vec<&Edge> = self.edges.iter().filter(|e| e.from == id).collect();
        edges.sort_by(|a, b| {
            let position = |e: &Edge| self.node(&e.to).map(|n| (n.y, n.x)).unwrap_or_default();
            position(a).partial_cmp(&position(b)).unwrap_or(std::cmp::Ordering::Equal)
        });
        edges
    }

    /// Nodes from which a result can be reached (so they take part in a rule).
    pub fn leads_to_result(&self) -> HashSet<String> {
        let mut found: HashSet<String> = self
            .nodes
            .iter()
            .filter(|n| matches!(n.kind, NodeKind::Result { .. }))
            .map(|n| n.id.clone())
            .collect();
        loop {
            let before = found.len();
            for edge in &self.edges {
                if found.contains(&edge.to) {
                    found.insert(edge.from.clone());
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    /// A drag only needs to reload the core if it changes path priority.
    pub fn path_order(&self) -> Vec<(Vec<String>, Action)> {
        let mut order = Vec::new();
        self.visit_paths(|path, action| order.push((path.iter().map(|n| n.id.clone()).collect(), action)));
        order
    }

    pub fn path_count(&self) -> usize {
        let mut count = 0;
        self.visit_paths(|_, _| count += 1);
        count
    }

    fn visit_paths(&self, mut visit: impl FnMut(&[&Node], Action)) {
        self.walk(TRAFFIC, &mut Vec::new(), &mut visit);
    }

    fn walk<'a>(&'a self, id: &str, path: &mut Vec<&'a Node>, visit: &mut impl FnMut(&[&Node], Action)) {
        for edge in self.outputs(id) {
            let Some(next) = self.node(&edge.to) else {
                continue;
            };
            match &next.kind {
                NodeKind::Result { action } => visit(path, *action),
                NodeKind::Condition { values, .. } if !values.is_empty() => {
                    if path.iter().any(|n| n.id == next.id) {
                        continue;
                    }
                    path.push(next);
                    self.walk(&next.id, path, visit);
                    path.pop();
                }
                _ => {}
            }
        }
    }
}

/// One path as a rule line: a plain rule for a single value, AND / OR /
/// NOT otherwise; no conditions at all means "everything".
fn rule_line(conditions: &[&Node], target: &str) -> Option<String> {
    let expressions: Vec<String> = conditions.iter().filter_map(|n| expression(n)).collect();
    match expressions.as_slice() {
        [] => Some(format!("MATCH,{target}")),
        [single] => {
            let inner = single.strip_prefix('(').and_then(|s| s.strip_suffix(')'))?;
            // A plain rule takes its options after the target.
            let (body, options) = match inner.strip_suffix(",no-resolve") {
                Some(body) if !inner.starts_with("NOT,") && !inner.starts_with("OR,") => (body, ",no-resolve"),
                _ => (inner, ""),
            };
            Some(format!("{body},{target}{options}"))
        }
        many => Some(format!("AND,({}),{target}", many.join(","))),
    }
}

/// A condition node as a parenthesised expression.
fn expression(node: &Node) -> Option<String> {
    let NodeKind::Condition { kind, values, negate } = &node.kind else {
        return None;
    };
    let terms: Vec<String> = values.iter().map(|v| format!("({})", term(*kind, v))).collect();
    let any = match terms.as_slice() {
        [] => return None,
        [one] => one.clone(),
        many => format!("(OR,({}))", many.join(",")),
    };
    Some(if *negate { format!("(NOT,({any}))") } else { any })
}

/// `TYPE,payload` for one value.
fn term(kind: Match, value: &str) -> String {
    match kind {
        // The core sees each process's full executable path; everything
        // inside the bundle matches.
        Match::App if value.ends_with(".app") => format!("PROCESS-PATH,{value}/"),
        Match::App => format!("PROCESS-PATH,{value}"),
        Match::Domain => format!("DOMAIN,{value}"),
        Match::Subdomains => format!("DOMAIN-SUFFIX,{value}"),
        Match::Mask => format!("DOMAIN-REGEX,{}", mask_regex(value)),
        Match::Ip if value.contains(':') => format!("IP-CIDR6,{value},no-resolve"),
        Match::Ip => format!("IP-CIDR,{value},no-resolve"),
    }
}

/// Checks and tidies what was typed for a value; the error says what's wrong.
pub fn normalize(kind: Match, value: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Err("Enter a value".into());
    }
    if value.contains([',', '(', ')']) {
        return Err("Commas and parentheses aren't allowed".into());
    }
    match kind {
        Match::App => {
            if value.starts_with('/') {
                Ok(value.trim_end_matches('/').to_string())
            } else {
                Err("Pick an application from the list".into())
            }
        }
        Match::Domain | Match::Subdomains => {
            let domain = bare_domain(value);
            if domain.contains('*') {
                return Err("Use “Mask” for wildcards".into());
            }
            if !domain.contains('.') || domain.contains(char::is_whitespace) {
                return Err("That doesn't look like a domain".into());
            }
            Ok(domain)
        }
        Match::Mask => {
            let mask = bare_domain(value);
            if mask.contains(char::is_whitespace) {
                return Err("Masks can't contain spaces".into());
            }
            if !mask.contains('*') && !mask.contains('?') {
                return Err("A mask needs * or ?, like *.google.com".into());
            }
            Ok(mask)
        }
        Match::Ip => {
            let (address, prefix) = match value.split_once('/') {
                Some((address, prefix)) => (address, Some(prefix)),
                None => (value, None),
            };
            let ip: IpAddr = address.parse().map_err(|_| "That isn't an IP address".to_string())?;
            let max = if ip.is_ipv4() { 32 } else { 128 };
            let prefix = match prefix {
                Some(p) => p
                    .parse::<u8>()
                    .ok()
                    .filter(|p| *p <= max)
                    .ok_or_else(|| format!("The range must be /0 to /{max}"))?,
                None => max,
            };
            Ok(format!("{ip}/{prefix}"))
        }
    }
}

/// `https://Mail.Google.com/path` → `mail.google.com`.
fn bare_domain(value: &str) -> String {
    let value = value.split_once("://").map(|(_, rest)| rest).unwrap_or(value);
    let value = value.split(['/', '?', '#']).next().unwrap_or_default();
    let value = value.rsplit_once('@').map(|(_, host)| host).unwrap_or(value);
    value.trim_start_matches('.').trim_end_matches('.').to_ascii_lowercase()
}

/// `*.google.com` → `^.*\.google\.com$` (`*`: anything, `?`: one character).
fn mask_regex(mask: &str) -> String {
    let mut regex = String::from("^");
    for c in mask.chars() {
        match c {
            '*' => regex.push_str(".*"),
            '?' => regex.push('.'),
            c if c.is_ascii_alphanumeric() || c == '-' => regex.push(c),
            c => {
                regex.push('\\');
                regex.push(c);
            }
        }
    }
    regex.push('$');
    regex
}

/// Local and private networks always stay direct.
const LOCAL: &[&str] = &[
    "DOMAIN,localhost,DIRECT",
    "DOMAIN-SUFFIX,local,DIRECT",
    "IP-CIDR,127.0.0.0/8,DIRECT,no-resolve",
    "IP-CIDR,10.0.0.0/8,DIRECT,no-resolve",
    "IP-CIDR,172.16.0.0/12,DIRECT,no-resolve",
    "IP-CIDR,192.168.0.0/16,DIRECT,no-resolve",
    "IP-CIDR,169.254.0.0/16,DIRECT,no-resolve",
    "IP-CIDR,100.64.0.0/10,DIRECT,no-resolve",
    "IP-CIDR6,::1/128,DIRECT,no-resolve",
    "IP-CIDR6,fc00::/7,DIRECT,no-resolve",
    "IP-CIDR6,fe80::/10,DIRECT,no-resolve",
];

/// The core's rule lines for a set; without one, everything is proxied.
pub fn core_rules(set: Option<&RuleSet>, names: &HashMap<Uuid, String>, mut lines: Vec<String>) -> Vec<String> {
    // The LAN override already supplies most of these. Keep the first match
    // and leave all user paths in their original order.
    for &local in LOCAL {
        if !lines.iter().any(|line| line == local) {
            lines.push(local.into());
        }
    }
    if let Some(set) = set {
        set.graph.visit_paths(|path, action| {
            if let Some(line) = rule_line(path, action.target(names)) {
                lines.push(line);
            }
        });
    }
    let fallback = set.map(|s| s.fallback).unwrap_or(Action::Proxy);
    lines.push(format!("MATCH,{}", fallback.target(names)));
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn condition(graph: &mut Graph, kind: Match, values: &[&str], negate: bool, y: f32) -> String {
        let values = values.iter().map(|v| normalize(kind, v).unwrap()).collect();
        graph.add_node(NodeKind::Condition { kind, values, negate }, 300., y)
    }

    #[test]
    fn normalizes_values() {
        assert_eq!(normalize(Match::Subdomains, "https://Mail.Google.com/inbox").unwrap(), "mail.google.com");
        assert_eq!(normalize(Match::Ip, "1.1.1.1").unwrap(), "1.1.1.1/32");
        assert_eq!(normalize(Match::Ip, "2001:db8::/32").unwrap(), "2001:db8::/32");
        assert!(normalize(Match::Ip, "10.0.0.0/33").is_err());
        assert!(normalize(Match::Domain, "*.google.com").is_err());
        assert!(normalize(Match::Mask, "google.com").is_err());
        assert!(normalize(Match::App, "Telegram").is_err());
    }

    #[test]
    fn paths_compile_in_order_top_to_bottom() {
        let mut set = RuleSet::new("Work".into());
        let g = &mut set.graph;
        let proxy = g.add_node(NodeKind::Result { action: Action::Proxy }, 700., 0.);
        let block = g.add_node(NodeKind::Result { action: Action::Block }, 700., 300.);
        // Lower on the canvas: tried second.
        let telegram = condition(g, Match::App, &["/Applications/Telegram.app"], false, 200.);
        let google = condition(g, Match::Mask, &["*.google.com"], false, 0.);
        let video = condition(g, Match::Subdomains, &["youtube.com", "twitch.tv"], false, 0.);
        let not_lan = condition(g, Match::Ip, &["10.0.0.0/8"], true, 100.);
        let ads = condition(g, Match::Domain, &["ads.example.com"], false, 400.);
        for (a, b) in [
            (TRAFFIC, telegram.as_str()),
            (telegram.as_str(), proxy.as_str()),
            (TRAFFIC, google.as_str()),
            (google.as_str(), video.as_str()),
            (google.as_str(), not_lan.as_str()),
            (video.as_str(), proxy.as_str()),
            (not_lan.as_str(), proxy.as_str()),
            (TRAFFIC, ads.as_str()),
            (ads.as_str(), block.as_str()),
        ] {
            g.connect(a, b).unwrap();
        }
        assert!(g.connect(&proxy, &google).is_err(), "results end paths");
        assert!(g.connect(&video, &google).is_err(), "no loops");

        let lines = core_rules(Some(&set), &HashMap::new(), Vec::new());
        let user: Vec<&str> = lines[LOCAL.len()..].iter().map(String::as_str).collect();
        assert_eq!(
            user,
            [
                r"AND,((DOMAIN-REGEX,^.*\.google\.com$),(OR,((DOMAIN-SUFFIX,youtube.com),(DOMAIN-SUFFIX,twitch.tv)))),PROXY",
                r"AND,((DOMAIN-REGEX,^.*\.google\.com$),(NOT,((IP-CIDR,10.0.0.0/8,no-resolve)))),PROXY",
                "PROCESS-PATH,/Applications/Telegram.app/,PROXY",
                "DOMAIN,ads.example.com,REJECT",
                "MATCH,PROXY",
            ]
        );
    }

    #[test]
    fn old_flat_rules_become_a_graph() {
        let mut set: RuleSet = serde_json::from_str(
            r#"{"id":"x","name":"Old","fallback":"direct","rules":[
                {"id":"1","match":"domain","value":"a.com","action":"proxy"},
                {"id":"2","match":"ip","value":"8.8.8.8/32","action":"direct"}]}"#,
        )
        .unwrap();
        set.upgrade();
        let lines = core_rules(Some(&set), &HashMap::new(), Vec::new());
        assert_eq!(
            &lines[LOCAL.len()..],
            ["DOMAIN,a.com,PROXY", "IP-CIDR,8.8.8.8/32,DIRECT,no-resolve", "MATCH,DIRECT"]
        );
    }

    #[test]
    fn the_core_accepts_the_lines() {
        let mut set = RuleSet::new("Check".into());
        let g = &mut set.graph;
        let a = condition(g, Match::Subdomains, &["a.com", "b.com"], true, 0.);
        let b = condition(g, Match::Ip, &["1.1.1.1"], false, 0.);
        let direct = g.add_node(NodeKind::Result { action: Action::Direct }, 600., 0.);
        let lone_ip = condition(g, Match::Ip, &["9.9.9.9"], false, 200.);
        let lone_not = condition(g, Match::Ip, &["8.8.8.8"], true, 300.);
        g.connect(TRAFFIC, &a).unwrap();
        g.connect(&a, &b).unwrap();
        g.connect(&b, &direct).unwrap();
        g.connect(TRAFFIC, &lone_ip).unwrap();
        g.connect(&lone_ip, &direct).unwrap();
        g.connect(TRAFFIC, &lone_not).unwrap();
        g.connect(&lone_not, &direct).unwrap();
        let config = serde_json::json!({
            "mixed-port": 0,
            "proxies": [{"name": PROXY, "type": "socks5", "server": "127.0.0.1", "port": 1}],
            "rules": core_rules(Some(&set), &HashMap::new(), Vec::new()),
        });
        clash_lib::Config::Str(config.to_string()).try_parse().expect("the core parses every line");
    }
}
