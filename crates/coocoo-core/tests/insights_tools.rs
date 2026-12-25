//! `insights.tools` and `insights.swarm` over linked hosts: a current one, one with an older
//! Coocoo, one offline.
//! A test binary of its own, because the daemons read `$HOME/.omp`.
#![cfg(unix)]

use std::path::Path;
use std::time::Duration;

use coocoo_core::{Daemon, DaemonOptions, ListenOverride};
use coocoo_proto::{Paths, util};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::server::{Request, Response};

const T: i64 = 1_798_000_000_000;

/// omp's statistics with one failed `edit`, and the session file that knows its version.
fn omp_home(home: &Path) {
    std::fs::create_dir_all(home.join(".omp")).unwrap();
    let session = home.join("session.jsonl");
    let line = |id: &str, message: Value| format!("{{\"type\":\"message\",\"id\":\"{id}\",\"runtime\":{{\"version\":\"19.8.7\"}},\"message\":{message}}}\n");
    let text = line("a", json!({ "role": "assistant", "timestamp": T }))
        + &line("b", json!({ "role": "toolResult", "toolCallId": "c1", "details": { "errorKind": "stale_tag" }, "isError": true, "timestamp": T + 1 }));
    std::fs::write(&session, text).unwrap();
    let db = rusqlite::Connection::open(home.join(".omp/stats.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE messages (session_file, model, provider, agent_type, timestamp, duration, ttft, stop_reason, input_tokens, \
         output_tokens, cache_read_tokens, cache_write_tokens, cost_input, cost_output, cost_cache_read, cost_cache_write, cost_total);
         CREATE TABLE tool_calls (session_file, tool_call_id, tool_name, model, timestamp, is_error);
         CREATE TABLE user_messages (session_file, timestamp, model, chars, yelling, profanity, anguish, negation, repetition, blame, prose);",
    )
    .unwrap();
    db.execute("INSERT INTO tool_calls VALUES (?1, 'c1', 'edit', 'm', ?2, 1)", rusqlite::params![session.display().to_string(), T]).unwrap();
}

async fn daemon(home: &Path, name: &str) -> std::sync::Arc<Daemon> {
    let dir = home.join(name);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    let config = format!("[browser]\nchromePath = \"/nonexistent/coocoo-test-chrome\"\n[agents]\nompPath = {:?}\n", home.join("omp").display().to_string());
    std::fs::write(dir.join("config/config.toml"), config).unwrap();
    Daemon::start(DaemonOptions { paths: Paths::under(dir), listen: Some(ListenOverride::CommandLine("127.0.0.1:0".parse().unwrap())) }).await.unwrap()
}

/// In front of `target` (`host:port`): a daemon that does not know them yet.
async fn older(target: std::net::SocketAddr) -> std::net::SocketAddr {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut path = String::new();
                #[allow(clippy::result_large_err)]
                let note = |request: &Request, response: Response| {
                    path = request.uri().to_string();
                    Ok(response)
                };
                let Ok(near) = tokio_tungstenite::accept_hdr_async(stream, note).await else { return };
                let Ok((far, _)) = tokio_tungstenite::connect_async(format!("ws://{target}{path}")).await else { return };
                let ((to_near, from_near), (to_far, from_far)) = (near.split(), far.split());
                let asked = from_near.map(|m| {
                    m.map(|m| match m {
                        Message::Text(t) => Message::Text(t.replace("insights.tools", "insights.notyet").replace("insights.swarm", "insights.notyet").into()),
                        m => m,
                    })
                });
                let _ = tokio::join!(asked.forward(to_far), from_far.forward(to_near));
            });
        }
    });
    addr
}

async fn call(daemon: &Daemon, method: &str, params: Value) -> Value {
    let frame = call_on(daemon, None, method, params).await;
    assert!(frame.get("error").is_none(), "{frame}");
    frame["result"].clone()
}

/// The whole answer of `host` (none: `daemon` itself), asked through `daemon`.
async fn call_on(daemon: &Daemon, host: Option<&str>, method: &str, params: Value) -> Value {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token={}", daemon.ws_url(), daemon.token)).await.unwrap();
    ws.send(Message::Text(json!({ "id": 1, "host": host, "method": method, "params": params }).to_string().into())).await.unwrap();
    let answer = async {
        while let Some(Ok(message)) = ws.next().await {
            let Message::Text(text) = message else { continue };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["id"] == json!(1) {
                return frame;
            }
        }
        panic!("closed")
    };
    tokio::time::timeout(Duration::from_secs(20), answer).await.unwrap()
}

#[test]
fn hosts_answer_for_themselves_and_missing_ones_are_named() {
    let home = std::env::temp_dir().join(format!("coocoo-test-tools-{}", util::new_id()));
    omp_home(&home);
    std::fs::write(home.join("omp"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(home.join("omp"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // SAFETY: no other thread runs yet; this is the only test of the binary.
    unsafe { std::env::set_var("HOME", &home) };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        // What `b` logged: a message from an agent of another host, and one through the API.
        let events = home.join("b/data/events");
        std::fs::create_dir_all(&events).unwrap();
        let at = util::now_ms() - 60_000;
        let prompt = |more: &str| format!("{{\"ts\":{at},\"kind\":\"agents.prompt\",\"agentId\":\"dead\",{more},\"ok\":true}}\n");
        let log = prompt("\"actor\":\"agent\",\"meta\":{\"by\":\"far\"}") + &prompt("\"actor\":\"user\"");
        std::fs::write(events.join(format!("{}.jsonl", coocoo_insights::time::utc_month(at))), log).unwrap();
        let (a, b, old, gone) = tokio::join!(daemon(&home, "a"), daemon(&home, "b"), daemon(&home, "old"), daemon(&home, "gone"));
        let old_url = old.ws_url().replace(&old.local_addr().to_string(), &older(old.local_addr()).await.to_string());
        for (peer, url, name) in [(&b, b.ws_url(), "b"), (&old, old_url, "old"), (&gone, gone.ws_url(), "gone")] {
            call(&a, "hosts.add", json!({ "kind": "direct", "url": url, "token": peer.token, "name": name })).await;
        }
        gone.shutdown().await;
        let query = json!({ "from": T - 1000, "to": T + 1000, "tool": "edit" });
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        let report = loop {
            let report = call(&a, "insights.tools", query.clone()).await;
            if report["hosts"].as_array().unwrap().iter().any(|h| h["error"] == "offline") {
                break report;
            }
            assert!(tokio::time::Instant::now() < deadline, "{report}");
            tokio::time::sleep(Duration::from_millis(100)).await;
        };
        let source = |id: &str| report["hosts"].as_array().unwrap().iter().find(|h| h["hostId"] == id).unwrap().clone();
        assert_eq!((&source(&a.host_id)["ok"], &source(&b.host_id)["ok"]), (&json!(true), &json!(true)), "{report}");
        assert_eq!((&source(&old.host_id)["ok"], &source(&old.host_id)["name"]), (&json!(false), &json!("old")));
        assert!(source(&old.host_id)["error"].as_str().unwrap().contains("too old"), "{report}");
        assert_eq!(source(&gone.host_id)["ok"], json!(false));
        let edit = &report["tools"][0];
        assert_eq!((&edit["calls"], &edit["errors"], &edit["classes"]), (&json!(2), &json!(2), &json!({ "staleAnchor": 2 })), "{report}");
        assert_eq!(edit["versions"]["19.8.7"]["calls"], json!(2));
        assert_eq!(edit["hosts"].as_object().unwrap().len(), 2);
        assert!(!report.to_string().contains(&home.display().to_string()), "no paths: {report}");

        // Each host answers for itself; the client puts the parts together.
        let days = json!({ "days": 1 });
        let part = call_on(&a, Some(&b.host_id), "insights.swarm", days.clone()).await["result"].clone();
        assert_eq!(part["messages"], json!([{ "from": "far", "to": "dead", "count": 1 }]), "{part}");
        assert_eq!((&part["agents"][0]["id"], &part["agents"][0]["api"]), (&json!("dead"), &json!(1)), "{part}");
        assert_eq!(call(&a, "insights.swarm", days.clone()).await["messages"], json!([]), "not b's as well");
        assert_eq!(call_on(&a, Some(&old.host_id), "insights.swarm", days.clone()).await["error"]["code"], json!("unknown_method"));
        assert!(call_on(&a, Some(&gone.host_id), "insights.swarm", days).await["error"].is_object());
        tokio::join!(a.shutdown(), b.shutdown(), old.shutdown());
    });
    let _ = std::fs::remove_dir_all(&home);
}
