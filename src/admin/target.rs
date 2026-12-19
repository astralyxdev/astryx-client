//! Only manually entered SSH destinations may be admin targets. A subscription
//! URL, server URI or the currently selected proxy must never be used here.

use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::Path;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Target {
    pub host: String,
    pub user: String,
    pub port: u16,
    /// Local path only. OpenSSH, not Astryx, reads the private key.
    #[serde(default)]
    pub identity: String,
}

impl Target {
    pub fn destination(&self) -> String {
        if self.host.contains(':') {
            format!("{}@[{}]:{}", self.user, self.host, self.port)
        } else {
            format!("{}@{}:{}", self.user, self.host, self.port)
        }
    }

    /// Recheck persisted fields before every SSH invocation, not just on save.
    pub fn validate(&self) -> Result<(), String> {
        if self.host.parse::<IpAddr>().is_err() && !dns_name(&self.host) {
            return Err("Enter a hostname or IP address, without a scheme, brackets or port.".into());
        }
        if self.user.is_empty() || self.user.len() > 64 || self.user.starts_with('-')
            || !self.user.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'))
        {
            return Err("Enter a Linux SSH username.".into());
        }
        if self.port == 0 {
            return Err("SSH port must be from 1 to 65535.".into());
        }
        if !self.identity.is_empty() && (!Path::new(&self.identity).is_absolute()
            || self.identity.contains(['%', '$']) || self.identity.chars().any(char::is_control))
        {
            return Err("Use an absolute key file path without variables, or leave it blank for the SSH agent.".into());
        }
        Ok(())
    }
}

pub(super) fn dns_name(name: &str) -> bool {
    name.len() <= 253 && name.split('.').all(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-') && !label.ends_with('-')
            && label.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_destinations() {
        let mut t = Target {
            host: "2001:db8::1".into(), user: "admin".into(), port: 22, identity: String::new(),
        };
        assert!(t.validate().is_ok());
        assert_eq!(t.destination(), "admin@[2001:db8::1]:22");
        for host in ["-oProxyCommand=x", "user@host", "host:22", "host\nother", "a..b", "a;id", ""] {
            t.host = host.into();
            assert!(t.validate().is_err());
        }
        t.host = "vpn-1.example.org".into();
        assert!(t.validate().is_ok());
        t.user = "-v".into();
        assert!(t.validate().is_err());
        t.user = "root".into();
        t.identity = "relative/key".into();
        assert!(t.validate().is_err());
    }
}
