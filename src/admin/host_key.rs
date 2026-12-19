//! First contact for one explicitly entered SSH destination. OpenSSH still
//! performs strict host authentication on every connection, including retries.
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Stdio;

use base64::{
    Engine,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use sha2::{Digest, Sha256};

use super::Target;

const KEY_DIR: &str = ".ssh/astryx";
const INVALID: &str = "Could not read the ED25519 host key. Verify this host in OpenSSH and try again.";

pub struct HostKey {
    pub target: Target,
    pub fingerprint: String,
    line: String,
}

fn host_id(target: &Target) -> String {
    if target.port == 22 {
        target.host.clone()
    } else {
        format!("[{}]:{}", target.host, target.port)
    }
}

fn filename(target: &Target) -> String {
    format!("{:x}", Sha256::digest(host_id(target)))
}

pub(super) fn known_hosts(target: &Target) -> String {
    format!(
        "-oUserKnownHostsFile=~/.ssh/known_hosts ~/.ssh/known_hosts2 ~/{KEY_DIR}/{}",
        filename(target)
    )
}

// Fail closed on changed/revoked keys, banner text or ambiguous errors.
pub(super) fn unknown(target: &Target, stderr: &[u8]) -> bool {
    let expected = format!(
        "No ED25519 host key is known for {} and you have requested strict checking.",
        host_id(target)
    );
    let error = String::from_utf8_lossy(stderr);
    let mut lines = error.lines();
    lines.next() == Some(expected.as_str())
        && lines.next() == Some("Host key verification failed.")
        && lines.next().is_none()
}

impl HostKey {
    /// Only after an explicit Check SSH failed because the host is unknown.
    /// No user credentials are passed. Trust requires a separate confirmation.
    pub(super) fn read(target: &Target) -> Result<Self, String> {
        target.validate()?;
        let output = super::openssh("ssh-keyscan")?
            .args(["-T", "5", "-t", "ed25519", "-p", &target.port.to_string(), &target.host])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .map_err(|_| INVALID)?;
        if !output.status.success() {
            return Err(INVALID.into());
        }
        Self::parse(target, &output.stdout)
    }

    fn parse(target: &Target, bytes: &[u8]) -> Result<Self, String> {
        let output = std::str::from_utf8(bytes).map_err(|_| INVALID)?;
        let mut fields = output.split_whitespace();
        let host = host_id(target);
        if fields.next() != Some(&host) || fields.next() != Some("ssh-ed25519") {
            return Err(INVALID.into());
        }
        let blob = STANDARD.decode(fields.next().ok_or(INVALID)?).map_err(|_| INVALID)?;
        if fields.next().is_some() || blob.len() != 51 || !blob.starts_with(b"\0\0\0\x0bssh-ed25519\0\0\0\x20") {
            return Err(INVALID.into());
        }
        Ok(Self {
            target: target.clone(),
            fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(&blob))),
            line: format!("{host} ssh-ed25519 {}\n", STANDARD.encode(blob)),
        })
    }

    pub fn remember(&self) -> Result<(), String> {
        let home = dirs::home_dir().ok_or("Could not locate your home folder.")?;
        self.save_in(&home.join(KEY_DIR))
    }

    fn save_in(&self, dir: &Path) -> Result<(), String> {
        let error = "Could not save this host key. Check your .ssh folder permissions.";
        fs::create_dir_all(dir).map_err(|_| error)?;
        let path = dir.join(filename(&self.target));
        let mut options = fs::OpenOptions::new();
        options.create_new(true).write(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&path).map_err(|err| {
            if err.kind() == std::io::ErrorKind::AlreadyExists {
                "A key is already saved for this host. Verify it in OpenSSH before retrying."
            } else {
                error
            }
        })?;
        file.write_all(self.line.as_bytes()).map_err(|_| error.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_first_contact_can_present_a_key() {
        let target = Target {
            host: "vps.example".into(),
            user: "root".into(),
            port: 2222,
            identity: String::new(),
        };
        let msg = "No ED25519 host key is known for [vps.example]:2222 and you have requested strict checking.\r\nHost key verification failed.\r\n";
        assert!(unknown(&target, msg.as_bytes()));
        assert!(!unknown(
            &target,
            format!("REMOTE HOST IDENTIFICATION HAS CHANGED!\n{msg}").as_bytes()
        ));
        assert!(!unknown(&target, msg.replace("2222", "22").as_bytes()));
        assert!(!unknown(&target, b"Host key verification failed."));
    }

    #[test]
    fn key_is_bound_to_host_and_port_and_cannot_replace_a_pin() {
        let target = Target {
            host: "2001:db8::1".into(),
            user: "root".into(),
            port: 2222,
            identity: String::new(),
        };
        let mut key = b"\0\0\0\x0bssh-ed25519\0\0\0\x20".to_vec();
        key.extend([1; 32]);
        let line = format!("[2001:db8::1]:2222 ssh-ed25519 {}\n", STANDARD.encode(&key));
        let result = HostKey::parse(&target, line.as_bytes()).unwrap();
        assert_eq!(result.line, line);
        assert!(result.fingerprint.starts_with("SHA256:"));
        for bad in [
            line.replace("2222", "2223"),
            line.repeat(2),
            line.replace("ssh-ed25519", "ssh-rsa"),
            line[..30].to_owned(),
        ] {
            assert!(HostKey::parse(&target, bad.as_bytes()).is_err());
        }
        let tmp = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        result.save_in(&tmp).unwrap();
        assert!(result.save_in(&tmp).is_err());
        assert_eq!(fs::read_to_string(tmp.join(filename(&target))).unwrap(), line);
        fs::remove_dir_all(tmp).unwrap();
    }
}
