use super::*;
use crate::proxy::{store::Store, xcore_config};
use serde_json::{Value, json};

fn server() -> Target {
    Target {
        host: "2001:db8::2".into(),
        user: "deployer".into(),
        port: 2222,
        identity: String::new(),
    }
}

fn client() -> Value {
    json!({
        "uuid":"d32ee5df-04ac-48fd-8060-5ee7229bdc44",
        "public_key":URL_SAFE_NO_PAD.encode([1; 32]),
        "short_id":"0123456789abcdef",
        "port":443,
        "sni":"tls.example.org"
    })
}

fn response(client: Value, status: &str) -> Vec<u8> {
    format!("Welcome\nASTRYX:{}\n", json!({"status":status, "client":client})).into_bytes()
}

#[test]
fn saved_hosts_are_not_proxy_connections() {
    let mut store: Store = serde_json::from_str("{}").unwrap();
    assert!(store.ssh_targets.is_empty());
    store.ssh_targets.push(server());
    let saved = serde_json::to_string(&store).unwrap();
    let loaded: Store = serde_json::from_str(&saved).unwrap();
    assert_eq!(loaded.ssh_targets, vec![server()]);
    assert_eq!(loaded.servers().count(), 0);
}

#[test]
fn check_is_unprivileged_and_cannot_forward_or_prompt() {
    let command = ssh(&server(), &Action::Check).unwrap();
    let args: Vec<_> = command.get_args().map(|v| v.to_str().unwrap()).collect();
    for required in [
        "-oStrictHostKeyChecking=yes", "-oBatchMode=yes",
        "-oForwardAgent=no", "-oClearAllForwardings=yes",
    ] {
        assert!(args.contains(&required));
    }
    assert!(args.ends_with(&["-p", "2222", "-l", "deployer", "--", "2001:db8::2", "exec /usr/bin/python3 -I -"]));
    let mut target = server();
    target.host = "-oProxyCommand=bad".into();
    assert!(ssh(&target, &Action::Start).is_err());
}

#[test]
fn setup_validates_and_keeps_input_out_of_command() {
    let mut t = server();
    t.host = "my.example.org".into();
    for (port, sni) in [
        (0, "tls.example.org"), (2222, "tls.example.org"), (443, "my.example.org"),
        (443, "127.0.0.1"), (443, "bad.example;id"), (443, "a.example:443"),
    ] {
        assert!(ssh(&t, &Action::Install { port, sni:sni.into() }).is_err());
    }
    let cmd = ssh(&t, &Action::Install { port:8443, sni:"tls.example.org".into() }).unwrap();
    assert!(!cmd.get_args().any(|s| s.to_string_lossy().contains("tls.example.org")));
}

#[test]
fn client_import_uses_verified_target_and_xray_settings() {
    let action = Action::Install { port:443, sni:"tls.example.org".into() };
    let mut data = client();
    data["host"] = json!("ignored.example.net");
    let bytes = response(data, "running");
    let report = reply(&server(), &action, &bytes).unwrap();
    let c = report.connection.unwrap();
    assert_eq!(c.endpoint(), "[2001:db8::2]:443");
    let config = xcore_config::config(&c, 1080, None).unwrap();
    let stream = &config["outbounds"][0]["streamSettings"];
    assert_eq!(stream["security"], "reality");
    assert_eq!(stream["realitySettings"]["serverName"], "tls.example.org");
    assert_eq!(stream["realitySettings"]["publicKey"], client()["public_key"]);
    assert_eq!(stream["realitySettings"]["shortId"], "0123456789abcdef");
    let recovered = reply(&server(), &Action::Import, &bytes).unwrap().connection.unwrap();
    assert_eq!(c.uri, recovered.uri);
    assert!(reply(&server(), &Action::Check, &bytes).unwrap().connection.is_none());
}

#[test]
fn fail_closed_on_malformed_or_unconfirmed_results() {
    let action = Action::Install { port:443, sni:"tls.example.org".into() };
    for (field, value) in [
        ("port", json!(8443)), ("sni", json!("changed.example.org")),
        ("uuid", json!("bad")), ("short_id", json!("12&sid=00")),
        ("public_key", json!("bad&pbk=x")),
    ] {
        let mut data = client();
        data[field] = value;
        assert!(reply(&server(), &action, &response(data, "running")).is_err());
    }
    for status in ["conflict", "stopped", "absent", "failed"] {
        assert!(reply(&server(), &action, &response(client(), status)).is_err());
    }
    assert!(reply(&server(), &Action::Import, &response(client(), "conflict")).is_err());
    assert!(reply(&server(), &Action::Stop, &response(client(), "running")).is_err());
    assert!(reply(&server(), &Action::Check, b"not JSON").is_err());
    let error = reply(&server(), &Action::Check, br#"ASTRYX:{"error":"secret!"}"#).err().unwrap();
    assert!(!error.contains("secret!"));
    assert!(!ssh_failure(b"Permission denied secret!").contains("secret!"));
    assert!(ssh_failure(b"Host key verification failed").contains("fingerprint"));
}
