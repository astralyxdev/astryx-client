//! Saved connections and subscriptions, kept as JSON in the app's config
//! folder (`~/Library/Application Support/Astryx` on macOS).

mod writer;
pub use writer::Writer;

use super::settings::CoreSettings;
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::link::Connection;
use super::rules::{Routes, RuleSet};
use crate::log;
use super::subscription::{Fetched, Usage};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub connections: Vec<Connection>,
    pub updated_at: Option<u64>,
    pub usage: Option<Usage>,
    /// Named by the user: updates keep the name instead of the provider's.
    #[serde(default)]
    pub renamed: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Store {
    /// Most recently used first. Never duplicate server credentials here.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub recent: Vec<String>,
    #[serde(default)]
    pub appearance: crate::theme::Appearance,
    /// None until the installed app applies the login default once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub open_at_login: Option<bool>,
    #[serde(default)]
    pub manual: Vec<Connection>,
    /// Manually saved SSH destinations, never populated by providers.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ssh_targets: Vec<crate::admin::Target>,
    #[serde(default)]
    pub subscriptions: Vec<Subscription>,
    #[serde(default)]
    pub selected: Option<String>,
    #[serde(default)]
    pub dev_mode: bool,
    #[serde(default)]
    pub rule_sets: Vec<RuleSet>,
    /// The rule set connections use; none means everything is proxied.
    #[serde(default)]
    pub active_rules: Option<String>,
    /// Route all traffic through TUN (the network helper) rather than the
    /// system proxy.
    #[serde(default = "yes")]
    pub tun_mode: bool,
    /// Favourite servers, by id (subscription updates keep ids).
    #[serde(default)]
    pub favorites: HashSet<String>,
    /// How the core is set up (Settings page).
    #[serde(default)]
    pub core: CoreSettings,
}

fn yes() -> bool {
    true
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Astryx")
        .join("profiles.json")
}

impl Default for Store {
    fn default() -> Self {
        Store {
            recent: Vec::new(),
            appearance: Default::default(),
            open_at_login: None,
            manual: Vec::new(),
            ssh_targets: Vec::new(),
            subscriptions: Vec::new(),
            selected: None,
            dev_mode: false,
            rule_sets: Vec::new(),
            active_rules: None,
            tun_mode: true,
            favorites: HashSet::new(),
            core: CoreSettings::default(),
        }
    }
}

impl Store {
    pub fn record_connection(&mut self, id: &str) -> bool {
        if self.recent.first().is_some_and(|first| first == id) || !self.servers().any(|server| server.id == id) {
            return false;
        }
        self.recent.retain(|entry| entry != id);
        self.recent.insert(0, id.to_owned());
        self.recent.truncate(3);
        true
    }


    pub fn load() -> Store {
        let path = path();
        let Ok(text) = fs::read_to_string(&path) else {
            log::info("store", format!("no saved servers at {}", path.display()));
            return Store::default();
        };
        match serde_json::from_str::<Store>(&text) {
            Ok(mut store) => {
                store.repair_references();
                for set in &mut store.rule_sets {
                    set.upgrade();
                }
                log::info(
                    "store",
                    format!(
                        "loaded {} manual servers and {} subscriptions from {}",
                        store.manual.len(),
                        store.subscriptions.len(),
                        path.display()
                    ),
                );
                store
            }
            Err(error) => {
                // Keep the unreadable file instead of overwriting it on the next save.
                let backup = path.with_extension("json.bak");
                log::error("store", format!("can't read {}: {error}; moved it to {}", path.display(), backup.display()));
                fs::rename(&path, &backup).ok();
                Store::default()
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = path();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let json = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        // Client credentials are part of the profile. Create each snapshot
        // privately from the start, even if a previous write was interrupted.
        let partial = path.with_extension(format!("{}.partial", uuid::Uuid::new_v4()));
        let mut options = fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&partial)?;
        let result = std::io::Write::write_all(&mut file, json.as_bytes());
        drop(file);
        let result = result.and_then(|_| fs::rename(&partial, path));
        if result.is_err() {
            let _ = fs::remove_file(partial);
        }
        result
    }

    pub fn active_rule_set(&self) -> Option<&RuleSet> {
        let id = self.active_rules.as_deref()?;
        self.rule_sets.iter().find(|r| r.id == id)
    }

    /// Snapshot just the referenced servers before leaving the UI thread.
    pub fn active_routes(&self) -> Option<Routes> {
        let set = self.active_rule_set()?;
        Some(Routes { set: set.clone(), servers: self.rule_servers(set) })
    }

    pub fn rule_servers(&self, set: &RuleSet) -> Vec<Connection> {
        let ids = set.server_ids();
        if ids.is_empty() {
            return Vec::new();
        }
        let mut servers: Vec<_> = self.servers()
            .filter(|s| s.id.parse().is_ok_and(|id: uuid::Uuid| ids.contains(&id)))
            .cloned()
            .collect();
        servers.sort_unstable_by(|a, b| a.id.cmp(&b.id));
        servers
    }

    pub fn rule_server(&self, id: uuid::Uuid) -> Option<&Connection> {
        let id = id.to_string();
        self.servers().find(|s| s.id == id)
    }

    pub fn subscription(&self, id: &str) -> Option<&Subscription> {
        self.subscriptions.iter().find(|s| s.id == id)
    }

    /// Identical imports keep their previous IDs and favourites. Native
    /// profiles can share a link yet use different transport settings.
    pub fn add_manual(&mut self, connections: Vec<Connection>) -> usize {
        let mut duplicates = 0;
        let mut by_link: HashMap<String, Vec<usize>> = HashMap::new();
        for (i, c) in self.manual.iter().enumerate() {
            by_link.entry(c.uri.clone()).or_default().push(i);
        }
        for server in connections {
            let entries = by_link.entry(server.uri.clone()).or_default();
            if entries.iter().any(|&i| self.manual[i].xray == server.xray) {
                duplicates += 1;
                continue;
            }
            self.selected.get_or_insert_with(|| server.id.clone());
            entries.push(self.manual.len());
            self.manual.push(server);
        }
        duplicates
    }

    pub fn add_subscription(&mut self, url: &str) -> String {
        if let Some(existing) = self.subscriptions.iter().find(|s| s.url == url) {
            return existing.id.clone();
        }
        let name = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_else(|| "Subscription".into());
        let id = uuid::Uuid::new_v4().to_string();
        self.subscriptions.push(Subscription {
            id: id.clone(),
            name,
            url: url.to_string(),
            connections: Vec::new(),
            updated_at: None,
            usage: None,
            renamed: false,
        });
        id
    }

    /// Connections in display order, without copying links or group members.
    pub fn servers(&self) -> impl Iterator<Item = &Connection> {
        self.manual.iter().chain(self.subscriptions.iter().flat_map(|s| &s.connections))
    }

    /// Keep a link's ID across refreshes. Consume each old ID once, in
    /// provider order, even when the response repeats the same link.
    pub fn apply(&mut self, id: &str, fetched: Fetched) {
        let Some(subscription) = self.subscriptions.iter_mut().find(|s| s.id == id) else {
            return;
        };
        // Automatic groups keep their identity when a provider rotates members.
        // Fall back to the URI for groups saved before native policy was stored.
        let group_key = |server: &Connection| {
            let b = server.xray.as_ref()?.balancer.as_ref()?;
            Some((server.name.clone(), b.tag.clone()))
        };
        let mut ids: HashMap<String, Vec<String>> = HashMap::with_capacity(subscription.connections.len());
        let mut groups: HashMap<_, Vec<String>> = HashMap::new();
        for old in subscription.connections.drain(..).rev() {
            if let Some(key) = group_key(&old) {
                groups.entry(key).or_default().push(old.id);
            } else {
                ids.entry(old.uri).or_default().push(old.id);
            }
        }
        let mut connections = fetched.connections;
        for connection in &mut connections {
            let previous = group_key(connection)
                .and_then(|key| groups.get_mut(&key)?.pop())
                .or_else(|| ids.get_mut(&connection.uri)?.pop());
            if let Some(id) = previous {
                connection.id = id;
            }
        }
        subscription.connections = connections;
        if let Some(title) = fetched.title
            && !subscription.renamed
        {
            subscription.name = title;
        }
        subscription.usage = fetched.usage;
        subscription.updated_at = Some(now());
        for id in ids.into_values().chain(groups.into_values()).flatten() {
            self.forget(&id);
        }
        if self.selected.is_none() {
            self.selected = self.subscription(id).and_then(|s| s.connections.first()).map(|c| c.id.clone());
        }
    }

    pub fn remove_subscription(&mut self, id: &str) {
        if let Some(index) = self.subscriptions.iter().position(|s| s.id == id) {
            for server in self.subscriptions.remove(index).connections {
                self.forget(&server.id);
            }
        }
    }

    pub fn remove_manual(&mut self, id: &str) {
        self.manual.retain(|c| c.id != id);
        self.forget(id);
    }

    fn forget(&mut self, id: &str) {
        self.favorites.remove(id);
        self.recent.retain(|entry| entry != id);
        if self.selected.as_deref() == Some(id) {
            self.selected = None;
        }
    }

    /// Older builds could assign one ID to multiple identical links.
    fn repair_references(&mut self) {
        let mut ids = HashSet::new();
        for server in self.manual.iter_mut().chain(self.subscriptions.iter_mut().flat_map(|s| &mut s.connections)) {
            if !ids.insert(server.id.clone()) {
                server.id = uuid::Uuid::new_v4().to_string();
                ids.insert(server.id.clone());
            }
        }
        self.favorites.retain(|id| ids.contains(id));
        let mut seen = HashSet::new();
        self.recent.retain(|id| ids.contains(id) && seen.insert(id.clone()));
        self.recent.truncate(3);
        if self.selected.as_ref().is_some_and(|id| !ids.contains(id)) {
            self.selected = None;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::link::parse_link;

    fn fetched(hosts: &[&str]) -> Fetched {
        Fetched {
            title: Some("Provider".into()),
            usage: None,
            connections: hosts.iter().map(|h| parse_link(&format!("socks://{h}:1080")).unwrap()).collect(),
        }
    }

    #[test]
    fn history_only_keeps_three_distinct_saved_servers() {
        let mut store = Store::default();
        let sub = store.add_subscription("https://example.org/list");
        store.apply(&sub, fetched(&["one.example", "two.example", "three.example", "four.example"]));
        let ids: Vec<_> = store.servers().map(|c| c.id.clone()).collect();
        for id in &ids {
            assert!(store.record_connection(id));
        }
        assert!(!store.record_connection(&ids[3]));
        assert!(store.record_connection(&ids[1]));
        assert_eq!(store.recent, [&ids[1], &ids[3], &ids[2]].map(Clone::clone));
        store.apply(&sub, fetched(&["one.example", "three.example"]));
        assert_eq!(store.recent, [ids[2].clone()]);
        store.remove_subscription(&sub);
        assert!(store.recent.is_empty());
        assert!(!store.record_connection(&ids[0]));
    }

    #[test]
    fn older_profiles_get_independent_appearance_defaults() {
        use crate::theme::Tint;
        let mut store: Store = serde_json::from_str("{}").unwrap();
        assert_eq!(store.appearance, Default::default());
        assert!(store.recent.is_empty());
        store.appearance.icon = Tint::White;
        store.appearance.accent = Tint::Lime;
        store.appearance.grid = true;
        let saved: Store = serde_json::from_str(&serde_json::to_string(&store).unwrap()).unwrap();
        assert_eq!(saved.appearance, store.appearance);
    }

    #[test]
    fn importing_a_saved_server_keeps_its_identity() {
        let mut store = Store::default();
        let server = || parse_link("socks://192.0.2.1:1080#Office").unwrap();
        assert_eq!(store.add_manual(vec![server(), server()]), 1);
        let id = store.manual[0].id.clone();
        store.favorites.insert(id.clone());
        store.record_connection(&id);
        assert_eq!(store.add_manual(vec![server()]), 1);
        assert_eq!(store.manual.len(), 1);
        assert!(store.favorites.contains(&store.manual[0].id));
        assert_eq!(store.selected.as_ref(), Some(&id));
        store.remove_manual(&id);
        assert!(store.recent.is_empty());
    }

    #[test]
    fn refresh_preserves_ids_and_removes_only_missing_references() {
        let mut store = Store::default();
        let sub = store.add_subscription("https://example.org/list");
        store.apply(&sub, fetched(&["one.example", "two.example", "one.example"]));
        let ids: Vec<_> = store.servers().map(|c| c.id.clone()).collect();
        store.favorites.extend(ids.iter().cloned());
        store.selected = Some(ids[1].clone());
        store.apply(&sub, fetched(&["two.example", "one.example", "one.example"]));
        assert_eq!(store.servers().map(|c| &c.id).collect::<Vec<_>>(), [&ids[1], &ids[0], &ids[2]]);
        assert_eq!(store.selected.as_ref(), Some(&ids[1]));

        store.apply(&sub, fetched(&["one.example"]));
        assert_eq!(store.selected.as_ref(), Some(&ids[0]));
        assert_eq!(store.favorites, HashSet::from([ids[0].clone()]));
        store.remove_subscription(&sub);
        assert!(store.selected.is_none() && store.favorites.is_empty());
    }

    #[test]
    fn automatic_selection_survives_member_rotation_and_legacy_upgrade() {
        let subscription = |host: &str| {
            let config = serde_json::json!({
                "remarks":"Automatic",
                "routing":{"balancers":[{"tag":"auto","selector":["edge"]}]},
                "outbounds":[{"tag":"edge","protocol":"socks","settings":{"address":host,"port":1080}}]
            });
            let mut list = fetched(&["fixed.example"]);
            list.connections.extend(crate::proxy::xray::connections(&config.to_string()).unwrap());
            list
        };
        let mut store = Store::default();
        let sub = store.add_subscription("https://example.org/list");
        let mut old = subscription("first.example");
        old.connections[1].xray = None;
        let id = old.connections[1].id.clone();
        store.apply(&sub, old);
        store.selected = Some(id.clone());
        store.favorites.insert(id.clone());
        for host in ["first.example", "rotated.example"] {
            store.apply(&sub, subscription(host));
            let group = &store.subscription(&sub).unwrap().connections[1];
            assert_eq!(group.id, id);
            assert_eq!(group.host, host);
            assert_eq!(store.selected.as_ref(), Some(&id));
            assert!(store.favorites.contains(&id));
        }
        store.apply(&sub, fetched(&["fixed.example"]));
        assert!(!store.favorites.contains(&id));
        assert_ne!(store.selected.as_ref(), Some(&id));
    }

    #[test]
    fn legacy_ids_are_unique_and_manual_favourites_survive_refresh() {
        let mut store = Store::default();
        let server = parse_link("socks://manual.example:1080").unwrap();
        store.manual = vec![server.clone(), server.clone()];
        store.favorites.extend([server.id.clone(), "gone".into()]);
        store.selected = Some(server.id.clone());
        store.repair_references();
        assert_ne!(store.manual[0].id, store.manual[1].id);
        let sub = store.add_subscription("https://example.org/list");
        store.apply(&sub, fetched(&["one.example"]));
        assert_eq!(store.selected.as_ref(), Some(&server.id));
        assert_eq!(store.favorites.len(), 1);
        store.remove_manual(&server.id);
        assert!(store.selected.is_none() && store.favorites.is_empty());
    }
}
