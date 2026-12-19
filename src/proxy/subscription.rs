//! Fetching a subscription: the body is a list of share links (usually
//! base64), with the panel's metadata in headers or `#key: value` lines.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::link::{self, Connection};
use super::xray;
use crate::log;

/// Panels send full Xray configs (with balancers) to clients they know by
/// this prefix, and placeholder links to everyone else.
const USER_AGENT: &str = concat!("v2rayNG/1.10.0 Astryx/", env!("CARGO_PKG_VERSION"));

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

/// This install's device ID for panels that limit devices (Remnawave's
/// HWID): random, made once and kept in Astryx's folder; nothing about the
/// hardware is in it.
pub fn device_id() -> String {
    static ID: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ID.get_or_init(|| {
        let path = dirs::config_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("Astryx")
            .join("device-id");
        if let Ok(id) = std::fs::read_to_string(&path)
            && !id.trim().is_empty()
        {
            return id.trim().to_string();
        }
        let id = uuid::Uuid::new_v4().simple().to_string();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&path, &id);
        id
    })
    .clone()
}

pub struct Fetched {
    pub title: Option<String>,
    pub usage: Option<Usage>,
    pub connections: Vec<Connection>,
}

/// A subscription URL for the logs: the panel's host, not the token.
pub fn redact(url: &str) -> String {
    match url::Url::parse(url) {
        Ok(u) => format!("{}://{}/…", u.scheme(), u.host_str().unwrap_or("?")),
        Err(_) => "<subscription>".into(),
    }
}

pub fn fetch(url: &str) -> Result<Fetched, String> {
    let result = fetch_inner(url);
    let url = redact(url);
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
    log::debug("subscription", format!("GET {} (User-Agent: {USER_AGENT})", redact(url)));
    let started = Instant::now();
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(20)))
        .http_status_as_error(false)
        .build()
        .into();
    let (os, os_version, model) = crate::platform::device_info();
    let mut response = agent
        .get(url)
        .header("User-Agent", USER_AGENT)
        .header("X-HWID", device_id())
        .header("X-Device-OS", os)
        .header("X-Ver-OS", os_version)
        .header("X-Device-Model", model)
        .call()
        .map_err(|e| e.to_string())?;
    let status = response.status().as_u16();
    if status >= 400 {
        let flag = |name: &str| {
            response
                .headers()
                .get(name)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.eq_ignore_ascii_case("true"))
        };
        return Err(if flag("x-hwid-max-devices-reached") || flag("x-hwid-limit") {
            "the subscription's device limit is reached: remove an old device in your provider's app or bot".into()
        } else if flag("x-hwid-not-supported") && status == 404 {
            "the panel didn't accept this device (HWID); it may need approving in your provider's bot".into()
        } else if status == 404 {
            "the subscription wasn't found (404): it may have expired or been reissued".into()
        } else {
            format!("http status: {status}")
        });
    }
    log::debug(
        "subscription",
        format!("{} in {} ms", response.status(), started.elapsed().as_millis()),
    );
    for (name, value) in response.headers() {
        let name = name.as_str();
        if (name.starts_with("profile-") && name != "profile-web-page-url")
            || name.starts_with("x-hwid")
            || name == "subscription-userinfo"
            || name == "content-type"
        {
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
    let title = header("profile-title").and_then(|t| decode_title(&t));
    let usage = header("subscription-userinfo").map(|u| parse_usage(&u));
    let body = response
        .body_mut()
        .read_to_string()
        .map_err(|e| format!("couldn't read the response: {e}"))?;
    parse_body(&body, title, usage)
}

/// Panels can prefix either the encoded response or its contents with metadata.
fn payload<'a>(body: &'a str, title: &mut Option<String>) -> &'a str {
    let mut text = body.trim_start_matches(['\u{feff}', ' ', '\t', '\n', '\r']);
    while text.starts_with('#') || text.starts_with("//") {
        let (line, rest) = text.split_once('\n').unwrap_or((text, ""));
        if title.is_none() && let Some(value) = line.strip_prefix("#profile-title:") {
            *title = decode_title(value.trim());
        }
        text = rest.trim_start();
    }
    text
}

fn parse_body(body: &str, mut title: Option<String>, usage: Option<Usage>) -> Result<Fetched, String> {
    let body = payload(body, &mut title);
    let decoded;
    let plain = if !body.starts_with(['[', '{']) && !body.contains("://")
        && let Some(text) = link::decode_base64(body)
    {
        log::debug("subscription", format!("body: {} bytes of base64", body.len()));
        decoded = text;
        payload(&decoded, &mut title)
    } else {
        body
    };

    // Don't scan JSON for links: probe URLs are not servers.
    if plain.starts_with(['[', '{']) {
        let connections = xray::connections(plain).ok_or("invalid or unsupported Xray JSON")?;
        log::debug("subscription", format!("body: Xray JSON, {} servers", connections.len()));
        if connections.is_empty() {
            return Err("no supported Xray servers or groups; see subscription warnings in Logs".into());
        }
        return Ok(Fetched { title, usage, connections });
    }

    if title.is_none() {
        title = plain.lines().find_map(|line| decode_title(line.trim().strip_prefix("#profile-title:")?.trim()));
    }
    let mut connections = Vec::new();
    let mut first_error = None;
    for token in link::split_links(plain) {
        match link::parse_link(&token) {
            Ok(connection) => connections.push(connection),
            Err(error) => {
                log::warn("subscription", format!("skipped a link ({error}): {}", shorten(&token)));
                first_error.get_or_insert(error);
            }
        }
    }
    if connections.is_empty() {
        return Err(if plain.contains("proxies:") {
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
    fn automatic_survives_base64_and_metadata() {
        use base64::{Engine, engine::general_purpose::STANDARD};

        let json = r#"[{
            "remarks":"Automatic",
            "routing":{"balancers":[{"tag":"auto","selector":["edge-"]}]},
            "outbounds":[
                {"tag":"edge-1","protocol":"socks","settings":{"address":"one.example","port":1080}},
                {"tag":"edge-2","protocol":"socks","settings":{"address":"two.example","port":1080}}
            ]
        }]"#;
        let raw = format!("\u{feff}#profile-title: Provider\n{json}");
        let mut encoded = STANDARD.encode(&raw);
        encoded.insert_str(24, "\r\n");
        for body in [&raw, &encoded] {
            let fetched = parse_body(body, None, None).unwrap();
            assert_eq!(fetched.title.as_deref(), Some("Provider"));
            assert_eq!(fetched.connections.len(), 1);
            assert_eq!(fetched.connections[0].name, "Automatic");
            assert_eq!(fetched.connections[0].members.len(), 2);
        }
    }

    #[test]
    fn link_subscriptions_still_use_header_title() {
        use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};

        let links = "#profile-title: Other\nsocks://one.example:1080#First server";
        let encoded = URL_SAFE_NO_PAD.encode(links);
        for body in [links, &encoded] {
            let fetched = parse_body(body, Some("Header".into()), None).unwrap();
            assert_eq!(fetched.title.as_deref(), Some("Header"));
            assert_eq!(fetched.connections[0].name, "First server");
        }
        assert!(parse_body(r#"{"probe":"https://example.org"}"#, None, None).is_err());
    }

    #[test]
    fn usage_header() {
        let usage = parse_usage("upload=10; download=20; total=1073741824; expire=0");
        assert_eq!(usage.used(), 30);
        assert_eq!(usage.total, 1 << 30);
        assert_eq!(usage.expire, None);
    }

    #[test]
    fn logs_hide_the_token() {
        assert_eq!(redact("https://sub.example/api/AbCdSecret123"), "https://sub.example/…");
    }

    #[test]
    fn base64_title() {
        assert_eq!(decode_title("base64:8J+agCBGYXN0").as_deref(), Some("🚀 Fast"));
    }
}
