//! Exercise the real mixed listener and two loopback proxy endpoints.
//! No DNS, remote servers, system proxy changes or elevated helper required.

use super::*;
use crate::proxy::{
    helper::Request,
    link::parse_link,
    rules::{Action, Match, NodeKind, RuleSet, TRAFFIC},
    store::Store,
    subscription::Fetched,
};
use std::io::{BufRead, BufReader, Read, Write};
use uuid::Uuid;

fn route(set: &mut RuleSet, host: &str, action: Action) {
    let y = set.graph.nodes.len() as f32 * 100.;
    let matcher = set.graph.add_node(
        NodeKind::Condition {
            kind: Match::Domain,
            values: vec![host.into()],
            negate: false,
        },
        240.,
        y,
    );
    let result = set.graph.add_node(NodeKind::Result { action }, 530., y);
    set.graph.connect(TRAFFIC, &matcher).unwrap();
    set.graph.connect(&matcher, &result).unwrap();
}

fn pin(server: &Connection) -> Action {
    Action::Server(server.id.parse().unwrap())
}

fn fetched(connections: Vec<Connection>) -> Fetched {
    Fetched {
        connections,
        title: None,
        usage: None,
    }
}

#[test]
fn subscription_pins_survive_refresh_and_missing_servers_block() {
    let mut store = Store::default();
    let sub = store.add_subscription("https://provider.test/list");
    let a = parse_link("socks://user:private@a.test:1080#same").unwrap();
    let b = parse_link("socks://b.test:1080#same").unwrap();
    let default = parse_link("socks://127.0.0.1:9#active").unwrap();
    store.apply(&sub, fetched(vec![a.clone(), b.clone()]));

    let mut set = RuleSet::new("Example".into());
    route(&mut set, "a.com", pin(&a));
    route(&mut set, "also-a.com", pin(&a));
    route(&mut set, "b.com", pin(&b));
    route(&mut set, "c.com", Action::Direct);
    set.fallback = pin(&b);
    set.graph.add_node(
        NodeKind::Result {
            action: Action::Server(Uuid::new_v4()),
        },
        0.,
        0.,
    );
    assert_eq!(set.server_ids().len(), 2);
    let saved = serde_json::to_string(&set).unwrap();
    assert!(!saved.contains("private"));
    store.active_rules = Some(set.id.clone());
    store.rule_sets.push(serde_json::from_str(&saved).unwrap());

    store.apply(
        &sub,
        fetched(vec![parse_link(&b.uri).unwrap(), parse_link(&a.uri).unwrap()]),
    );
    let routes = store.active_routes().unwrap();
    assert_eq!(routes.servers.len(), 2);
    let (cfg, _) = build_config(
        &default,
        Some(&routes),
        1080,
        9090,
        "test",
        false,
        &CoreSettings::default(),
    )
    .unwrap();
    let lines = cfg["rules"].as_array().unwrap();
    let name_a = format!("SERVER-{}", a.id.replace('-', ""));
    let name_b = format!("SERVER-{}", b.id.replace('-', ""));
    assert_eq!(cfg["proxies"].as_array().unwrap().len(), 3);
    assert!(lines.contains(&json!(format!("DOMAIN,a.com,{name_a}"))));
    assert!(lines.contains(&json!(format!("DOMAIN,b.com,{name_b}"))));
    assert!(lines.contains(&json!("DOMAIN,c.com,DIRECT")));
    assert_eq!(lines.last().unwrap(), &json!(format!("MATCH,{name_b}")));
    assert_eq!(
        lines
            .iter()
            .filter(|l| *l == "IP-CIDR,10.0.0.0/8,DIRECT,no-resolve")
            .count(),
        1
    );
    clash_lib::Config::Str(cfg.to_string()).try_parse().unwrap();

    // A replacement with the same display name must not take over a missing pin.
    store.apply(
        &sub,
        fetched(vec![a.clone(), parse_link("socks://other.test:1080#same").unwrap()]),
    );
    let request = Request::Reload {
        server: a.clone(),
        rules: store.active_routes(),
        settings: CoreSettings::default(),
    };
    let wire = serde_json::to_vec(&request).unwrap();
    let Request::Reload {
        server,
        rules,
        settings,
    } = serde_json::from_slice(&wire).unwrap()
    else {
        panic!()
    };
    let (cfg, _) = build_config(&server, rules.as_ref(), 1080, 9090, "test", true, &settings).unwrap();
    let lines = cfg["rules"].as_array().unwrap();
    assert_eq!(cfg["proxies"].as_array().unwrap().len(), 1);
    assert!(lines.contains(&json!("DOMAIN,a.com,PROXY")));
    assert!(lines.contains(&json!("DOMAIN,b.com,REJECT")));
    assert_eq!(lines.last().unwrap(), "MATCH,REJECT");
    clash_lib::Config::Str(cfg.to_string()).try_parse().unwrap();
}

fn mock_proxy() -> (TcpListener, Connection) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let server = parse_link(&format!("http://{}#same", listener.local_addr().unwrap())).unwrap();
    (listener, server)
}

fn assert_proxy(port: u16, host: &str, expected: &TcpListener) {
    let mut client = TcpStream::connect(("127.0.0.1", port)).unwrap();
    let limit = Duration::from_secs(3);
    client.set_read_timeout(Some(limit)).unwrap();
    client.write_all(&[5, 1, 0]).unwrap();
    let mut method = [0; 2];
    client.read_exact(&mut method).unwrap();
    assert_eq!(method, [5, 0]);
    let mut request = vec![5, 1, 0, 3, host.len() as u8];
    request.extend_from_slice(host.as_bytes());
    request.extend_from_slice(&443u16.to_be_bytes());
    client.write_all(&request).unwrap();
    let start = Instant::now();
    let mut socket = loop {
        if let Ok((socket, _)) = expected.accept() {
            break socket;
        }
        assert!(start.elapsed() < limit, "{host} didn't reach its chosen proxy");
        std::thread::sleep(Duration::from_millis(2));
    };
    socket.set_read_timeout(Some(limit)).unwrap();
    let mut line = String::new();
    BufReader::new(&socket).read_line(&mut line).unwrap();
    assert_eq!(line, format!("CONNECT {host}:443 HTTP/1.1\r\n"));
    socket.write_all(b"HTTP/1.1 200 OK\r\n\r\nok").unwrap();
    let mut reply = [0; 4];
    client.read_exact(&mut reply).unwrap();
    assert_eq!(&reply[..2], &[5, 0]);
    let remaining = match reply[3] {
        1 => 4,
        4 => 16,
        3 => {
            let mut size = [0];
            client.read_exact(&mut size).unwrap();
            size[0] as usize
        }
        _ => panic!("invalid SOCKS address"),
    };
    let mut rest = vec![0; remaining + 2 + 2];
    client.read_exact(&mut rest).unwrap();
    assert!(rest.ends_with(b"ok"));
}

#[test]
fn pinned_servers_stay_fixed_when_the_active_proxy_switches() {
    let (first, a) = mock_proxy();
    let (second, b) = mock_proxy();
    let mut set = RuleSet::new("Two servers".into());
    route(&mut set, "a.test", pin(&a));
    route(&mut set, "b.test", pin(&b));
    let routes = Routes {
        set,
        servers: vec![a.clone(), b.clone()],
    };
    let mut engine = Engine::start(&a, Some(&routes), false).unwrap();
    assert_proxy(engine.port, "a.test", &first);
    assert_proxy(engine.port, "b.test", &second);
    assert_proxy(engine.port, "default.test", &first);
    engine.reload(&b, Some(&routes)).unwrap();
    assert_proxy(engine.port, "a.test", &first);
    assert_proxy(engine.port, "b.test", &second);
    assert_proxy(engine.port, "default.test", &second);
}

#[test]
fn probe_handles_split_headers_and_caps_unfinished_responses() {
    let mut split = (&b"HTTP/1.1 200 OK\r\n\r"[..]).chain(&b"\n"[..]);
    assert_eq!(connect_status(&mut split).unwrap(), "HTTP/1.1 200 OK");
    assert!(connect_status(&mut &b"incomplete"[..]).is_err());
    assert!(
        connect_status(&mut std::io::repeat(b' '))
            .unwrap_err()
            .contains("too long")
    );
}

#[test]
fn separate_groups_get_independent_member_names() {
    let group = |port: u16| {
        crate::proxy::link::group(
            "same",
            vec![
                format!("socks://127.0.0.1:{port}#first"),
                format!("socks://127.0.0.1:{}#second", port + 1),
            ],
        )
        .unwrap()
    };
    let main = group(8000);
    let other = group(9000);
    let mut set = RuleSet::new("groups".into());
    route(&mut set, "b.test", pin(&other));
    let routes = Routes {
        set,
        servers: vec![other],
    };
    let (config, _) = build_config(
        &main,
        Some(&routes),
        1080,
        9090,
        "test",
        false,
        &CoreSettings::default(),
    )
    .unwrap();
    let groups = config["proxy-groups"].as_array().unwrap();
    assert_eq!(groups.len(), 2);
    assert_ne!(groups[0]["name"], groups[1]["name"]);
    assert_ne!(groups[0]["proxies"][0], groups[1]["proxies"][0]);
    assert_eq!(config["proxies"].as_array().unwrap().len(), 4);
    clash_lib::Config::Str(config.to_string()).try_parse().unwrap();
}

#[test]
fn readiness_stops_on_process_exit_or_timeout() {
    assert_eq!(
        wait_for_port(0, Duration::from_secs(8), "late", || Some("exited".into())),
        Err("exited".into())
    );
    assert_eq!(wait_for_port(0, Duration::ZERO, "late", || None), Err("late".into()));
}
