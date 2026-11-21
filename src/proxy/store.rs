//! Saved connections and subscriptions, kept as JSON in the app's config
//! folder (`~/Library/Application Support/Astryx` on macOS).

use super::settings::CoreSettings;
use std::{
    fs,
    path::PathBuf,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::link::Connection;
use super::rules::RuleSet;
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

#[derive(Debug, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub manual: Vec<Connection>,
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
    pub favorites: Vec<String>,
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
            manual: Vec::new(),
            subscriptions: Vec::new(),
            selected: None,
            dev_mode: false,
            rule_sets: Vec::new(),
            active_rules: None,
            tun_mode: true,
            favorites: Vec::new(),
            core: CoreSettings::default(),
        }
    }
}

impl Store {
    pub fn load() -> Store {
        let path = path();
        let Ok(text) = fs::read_to_string(&path) else {
            log::info("store", format!("no saved servers at {}", path.display()));
            return Store::default();
        };
        match serde_json::from_str::<Store>(&text) {
            Ok(mut store) => {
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
        let partial = path.with_extension("json.partial");
        fs::write(&partial, json)?;
        fs::rename(partial, path)
    }

    pub fn active_rule_set(&self) -> Option<&RuleSet> {
        let id = self.active_rules.as_deref()?;
        self.rule_sets.iter().find(|r| r.id == id)
    }

    pub fn subscription(&self, id: &str) -> Option<&Subscription> {
        self.subscriptions.iter().find(|s| s.id == id)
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

    /// Replaces a subscription's connections with freshly fetched ones,
    /// keeping the ids of links that didn't change (so the selection stays).
    pub fn apply(&mut self, id: &str, fetched: Fetched) {
        let Some(subscription) = self.subscriptions.iter_mut().find(|s| s.id == id) else {
            return;
        };
        let mut connections = fetched.connections;
        for connection in &mut connections {
            if let Some(old) = subscription.connections.iter().find(|c| c.uri == connection.uri) {
                connection.id = old.id.clone();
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
    }

    pub fn remove_subscription(&mut self, id: &str) {
        self.subscriptions.retain(|s| s.id != id);
        self.forget_missing_selection();
    }

    pub fn remove_manual(&mut self, id: &str) {
        self.manual.retain(|c| c.id != id);
        self.forget_missing_selection();
    }

    fn forget_missing_selection(&mut self) {
        let Some(selected) = &self.selected else {
            return;
        };
        let exists = self.manual.iter().any(|c| &c.id == selected)
            || self
                .subscriptions
                .iter()
                .any(|s| s.connections.iter().any(|c| &c.id == selected));
        if !exists {
            self.selected = None;
        }
    }
}
