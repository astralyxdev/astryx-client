//! Fetching a subscription: the body is a list of share links (usually
//! base64), with the panel's metadata in headers or `#key: value` lines.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::link::{self, Connection};
use crate::log;

const USER_AGENT: &str = concat!("Astryx/", env!("CARGO_PKG_VERSION"));

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Usage {
    pub upload: u64,
    pub download: u64,
    /// 0 means unlimited.
    pub total: u64,
    /// Unix seconds; none or 0 means it doesn't expire.
    pub expire: Option<u64>,
}

impl Usage {
    pub fn used(&self) -> u64 {
        self.upload + self.download
    }
}

pub struct Fetched {
    pub title: Option<String>,
    pub usage: Option<Usage>,
    pub connections: Vec<Connection>,
}

pub fn fetch(url: &str) -> Result<Fetched, String> {
    let result = fetch_inner(url);
    match &result {
        Ok(fetched) => log::info(
            "subscription",
            format!(
                "{url}: {} servers{}",
                fetched.connections.len(),
                fetched.title.as_ref().map(|t| format!(", title “{t}”")).unwrap_or_default()
            ),
        ),
        Err(error) => log::error("subscription", format!("{url}: {error}")),
    }
    result
}

fn fetch_inner(url: &str) -> Result<Fetched, String> {
    log::debug("subscription", format!("GET {url} (User-Agent: {USER_AGENT})"));
    let started = Instant::now();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .build()
        .into();
    let mut response = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .call()
        .map_err(|e| e.to_string())?;
    log::debug(
        "subscription",
        format!("{} in {} ms", response.status(), started.elapsed().as_millis()),
    );
    for (name, value) in response.headers() {
        let name = name.as_str();
        if name.starts_with("profile-") || name == "subscription-userinfo" || name == "content-type" {
            log::debug("subscription", format!("  {name}: {}", value.to_str().unwrap_or("<binary>")));
        }
    }
    let header = |name: &str| {
        response
            .headers()
            .get(name)
            .and_then(|v| v.to_str().ok())
            .map(str::to_string)
    };
    let mut title = header("profile-title").and_then(|t| decode_title(&t));
    let usage = header("subscription-userinfo").map(|u| parse_usage(&u));
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("couldn't read the response: {e}"))?;

    let plain = if body.contains("://") {
        log::debug("subscription", format!("body: {} bytes of plain links", body.len()));
        body.clone()
    } else if let Some(decoded) = link::decode_base64(&body) {
        log::debug("subscription", format!("body: {} bytes of base64", body.len()));
        decoded
    } else {
        log::debug("subscription", format!("body: {} bytes, not links or base64", body.len()));
        body.clone()
    };
    if title.is_none() {
        title = plain.lines().find_map(|line| {
            let value = line.trim().strip_prefix("#profile-title:")?;
            decode_title(value.trim())
        });
    }

    let mut connections = Vec::new();
    let mut first_error = None;
    for token in link::split_links(&plain) {
        match link::parse_link(&token) {
            Ok(connection) => connections.push(connection),
            Err(error) => {
                log::warn("subscription", format!("skipped a link ({error}): {}", shorten(&token)));
                first_error.get_or_insert(error);
            }
        }
    }
    if connections.is_empty() {
        let trimmed = plain.trim_start();
        return Err(if trimmed.starts_with('{') || trimmed.starts_with('[') {
            "the server sent JSON configs, which aren't supported yet".into()
        } else if trimmed.contains("proxies:") {
            "the server sent a Clash config, which isn't supported yet".into()
        } else if let Some(error) = first_error {
            format!("no usable connections ({error})")
        } else {
            "the subscription is empty".into()
        });
    }
    Ok(Fetched {
        title,
        usage,
        connections,
    })
}

/// The scheme and server of a link, without the credentials in it.
fn shorten(link: &str) -> String {
    let (scheme, rest) = link.split_once("://").unwrap_or(("?", link));
    let server = rest.rsplit_once('@').map(|(_, s)| s).unwrap_or("…");
    let server = server.split(['?', '#', '/']).next().unwrap_or_default();
    format!("{scheme}://…@{server}")
}

fn decode_title(value: &str) -> Option<String> {
    let title = match value.strip_prefix("base64:") {
        Some(encoded) => link::decode_base64(encoded)?,
        None => value.to_string(),
    };
    let title = title.trim();
    (!title.is_empty()).then(|| title.to_string())
}

/// `upload=123; download=456; total=789; expire=1700000000`
fn parse_usage(header: &str) -> Usage {
    let mut usage = Usage::default();
    for part in header.split(';') {
        let Some((key, value)) = part.split_once('=') else {
            continue;
        };
        let value = value.trim().parse::<f64>().unwrap_or(0.0).max(0.0) as u64;
        match key.trim() {
            "upload" => usage.upload = value,
            "download" => usage.download = value,
            "total" => usage.total = value,
            "expire" => usage.expire = (value > 0).then_some(value),
            _ => {}
        }
    }
    usage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn usage_header() {
        let usage = parse_usage("upload=10; download=20; total=1073741824; expire=0");
        assert_eq!(usage.used(), 30);
        assert_eq!(usage.total, 1 << 30);
        assert_eq!(usage.expire, None);
    }

    #[test]
    fn base64_title() {
        assert_eq!(decode_title("base64:8J+agCBGYXN0").as_deref(), Some("🚀 Fast"));
    }
}
