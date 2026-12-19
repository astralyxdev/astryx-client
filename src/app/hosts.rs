//! One DNS pass per refresh batch. Keep successful lookups briefly, but
//! always give a failed host another chance on the next refresh.

use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, ToSocketAddrs},
    time::{Duration, Instant},
};

use futures::{StreamExt, stream};
use gpui::Context;

use super::AstryxApp;
use crate::proxy::store::Store;

const CACHE_FOR: Duration = Duration::from_secs(300);
const MAX_LOOKUPS: usize = 4;

#[derive(Default)]
pub(super) struct HostChecks {
    available: HashMap<String, Instant>,
    running: bool,
    pending: bool,
}

impl HostChecks {
    fn candidates(&mut self, store: &Store, now: Instant) -> Vec<String> {
        let hosts: HashSet<_> = store.servers()
            .filter(|s| !s.is_group() && s.host.parse::<IpAddr>().is_err())
            .map(|s| s.host.as_str())
            .collect();
        self.available.retain(|host, at| hosts.contains(host.as_str()) && now.duration_since(*at) < CACHE_FOR);
        hosts.into_iter().filter(|h| !self.available.contains_key(*h)).map(str::to_owned).collect()
    }
}

fn resolves(host: &str) -> bool {
    (host, 443).to_socket_addrs().is_ok_and(|mut addresses| addresses.next().is_some())
}

impl AstryxApp {
    pub(super) fn check_hosts(&mut self, cx: &mut Context<Self>) {
        if self.host_checks.running {
            self.host_checks.pending = true;
            return;
        }
        let hosts = self.host_checks.candidates(&self.store, Instant::now());
        if hosts.is_empty() {
            self.unavailable_hosts.clear();
            return;
        }
        self.host_checks.running = true;
        let executor = cx.background_executor().clone();
        let task = cx.background_executor().spawn(async move {
            // Don't hide the entire catalogue when the device is offline.
            if !resolves("one.one.one.one") {
                return Vec::new();
            }
            stream::iter(hosts)
                .map(|host| executor.spawn(async move {
                    let ok = resolves(&host);
                    (host, ok)
                }))
                .buffer_unordered(MAX_LOOKUPS)
                .collect::<Vec<_>>()
                .await
        });
        cx.spawn(async move |this, cx| {
            let results = task.await;
            this.update(cx, |this, cx| {
                let mut unavailable = HashSet::new();
                let now = Instant::now();
                for (host, ok) in results {
                    if ok {
                        this.host_checks.available.insert(host, now);
                    } else {
                        unavailable.insert(host);
                    }
                }
                this.host_checks.running = false;
                if std::mem::take(&mut this.host_checks.pending) {
                    this.check_hosts(cx);
                } else {
                    this.unavailable_hosts = unavailable;
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proxy::link::parse_link;

    #[test]
    fn only_unique_uncached_hostnames_need_dns() {
        let mut store = Store::default();
        for host in ["a.example", "a.example", "b.example", "127.0.0.1", "group.example"] {
            store.manual.push(parse_link(&format!("socks://{host}:1080")).unwrap());
        }
        store.manual.last_mut().unwrap().members.push("member".into());
        let mut checks = HostChecks::default();
        let now = Instant::now();
        assert_eq!(checks.candidates(&store, now).len(), 2);
        checks.available.insert("a.example".into(), now);
        assert_eq!(checks.candidates(&store, now), ["b.example"]);
        assert_eq!(checks.candidates(&store, now + CACHE_FOR).len(), 2);
        store.manual.clear();
        assert!(checks.candidates(&store, now).is_empty());
    }
}
