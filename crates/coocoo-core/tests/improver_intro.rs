//! Introducing features on real daemons: each once for all linked hosts, when it is time for it, one a
//! week, none while they are off; and the Improver's example from the user's own numbers.
//! A test binary of its own, because the daemons read `$HOME/.omp`.
#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use coocoo_core::{Daemon, DaemonOptions, ListenOverride};
use coocoo_proto::{Paths, util};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::Message;

const DAY: i64 = 86_400_000;

/// omp's statistics: calls of `edit` with one model, `failed` of 200 before and 2 of 250 after an update.
fn omp_home(home: &Path, failed: i64) {
    std::fs::create_dir_all(home.join(".omp")).unwrap();
    let at = util::now_ms() - 10 * DAY;
    let session = home.join("session.jsonl");
    let line = |version: &str, at: i64| format!("{{\"type\":\"message\",\"id\":\"a\",\"runtime\":{{\"version\":\"{version}\"}},\"message\":{}}}\n", json!({ "role": "assistant", "timestamp": at }));
    std::fs::write(&session, line("19.1.1", at) + &line("19.8.8", at + DAY)).unwrap();
    let mut db = rusqlite::Connection::open(home.join(".omp/stats.db")).unwrap();
    db.execute_batch(
        "CREATE TABLE messages (session_file, model, provider, agent_type, timestamp, duration, ttft, stop_reason, input_tokens, \
         output_tokens, cache_read_tokens, cache_write_tokens, cost_input, cost_output, cost_cache_read, cost_cache_write, cost_total);
         CREATE TABLE tool_calls (session_file, tool_call_id, tool_name, model, timestamp, is_error);
         CREATE TABLE user_messages (session_file, timestamp, model, chars, yelling, profanity, anguish, negation, repetition, blame, prose);",
    )
    .unwrap();
    let tx = db.transaction().unwrap();
    for (from, calls, failed) in [(at, 200, failed), (at + DAY, 250, 2)] {
        for i in 0..calls {
            tx.execute("INSERT INTO tool_calls VALUES (?1, ?2, 'edit', 'm', ?3, ?4)", rusqlite::params![session.display().to_string(), format!("c{from}-{i}"), from + i, i < failed]).unwrap();
        }
    }
    tx.commit().unwrap();
}

/// A host whose first agent is `age` days old, with work on `days` days since.
fn in_use(dir: &Path, age: i64, days: i64) {
    let (now, data) = (util::now_ms(), dir.join("data"));
    std::fs::create_dir_all(data.join("insights")).unwrap();
    std::fs::create_dir_all(data.join("events")).unwrap();
    let agent = json!({ "ts": now - age * DAY, "agentId": "first", "title": "t", "cwd": "/", "createdAt": now - age * DAY });
    std::fs::write(data.join("insights/ledger.jsonl"), format!("{agent}\n")).unwrap();
    for at in (1..days).map(|d| now - (age - d) * DAY) {
        let file = data.join("events").join(format!("{}.jsonl", coocoo_insights::time::utc_month(at)));
        let mut log = std::fs::read_to_string(&file).unwrap_or_default();
        log.push_str(&format!("{{\"ts\":{at},\"kind\":\"agents.prompt\",\"actor\":\"user\",\"agentId\":\"first\",\"ok\":true}}\n"));
        std::fs::write(file, log).unwrap();
    }
}

fn dir(home: &Path, name: &str) -> PathBuf {
    let dir = home.join(name);
    std::fs::create_dir_all(dir.join("config")).unwrap();
    let config = format!("name = {name:?}\n[browser]\nchromePath = \"/nonexistent/chrome\"\n[agents]\nompPath = {:?}\n", home.join("omp").display().to_string());
    if !dir.join("config/config.toml").exists() {
        std::fs::write(dir.join("config/config.toml"), config).unwrap();
    }
    dir
}

/// On the address of `like`, so that hosts linked to that one find it again.
async fn daemon(dir: &Path, like: Option<std::net::SocketAddr>) -> Arc<Daemon> {
    let listen = like.unwrap_or_else(|| "127.0.0.1:0".parse().unwrap());
    Daemon::start(DaemonOptions { paths: Paths::under(dir.to_owned()), listen: Some(ListenOverride::CommandLine(listen)) }).await.unwrap()
}

async fn ask(daemon: &Daemon, method: &str, params: Value) -> Result<Value, Value> {
    let (mut ws, _) = tokio_tungstenite::connect_async(format!("{}?token={}", daemon.ws_url(), daemon.token)).await.unwrap();
    ws.send(Message::Text(json!({ "id": 1, "method": method, "params": params }).to_string().into())).await.unwrap();
    let answer = async {
        loop {
            let Message::Text(text) = ws.next().await.expect("closed").unwrap() else { continue };
            let frame: Value = serde_json::from_str(&text).unwrap();
            if frame["id"] == json!(1) {
                return if frame.get("error").is_some() { Err(frame["error"].clone()) } else { Ok(frame["result"].clone()) };
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(20), answer).await.unwrap()
}

async fn due(daemon: &Daemon, name: &str) -> Value {
    ask(daemon, "intro.due", json!({ "name": name })).await.unwrap()
}

async fn first(daemon: &Daemon) -> Value {
    ask(daemon, "intro.show", json!({ "name": "improver" })).await.unwrap()["first"].clone()
}

async fn link(from: &Daemon, to: &Daemon) {
    ask(from, "hosts.add", json!({ "kind": "direct", "url": to.ws_url(), "token": to.token })).await.unwrap();
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done().await {
        assert!(Instant::now() < deadline, "{what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Whether a daemon keeps that it was shown.
fn kept(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("data/introductions.json")).is_ok_and(|t| t.contains("\"improver\""))
}

async fn once_for_all_hosts(home: &Path) {
    let dirs = ["a", "b", "c"].map(|n| dir(home, n));
    in_use(&dirs[0], 20, 6);
    let mut hosts = Vec::new();
    for d in &dirs {
        hosts.push(daemon(d, None).await);
    }
    let [a, b, c] = [&hosts[0], &hosts[1], &hosts[2]].map(Arc::clone);
    // New on `b`, but Coocoo is not new to its user.
    assert_eq!(due(&b, "improver").await, json!({ "due": false }));
    link(&a, &b).await;
    link(&a, &c).await;
    link(&b, &a).await;
    until("b hears of a", async || due(&b, "improver").await["due"] == true).await;

    // `c` is offline when it is shown. Of two devices one shows it.
    let at_c = c.local_addr();
    c.shutdown().await;
    until("c is gone", async || ask(&a, "hosts.list", json!({})).await.unwrap().as_array().unwrap().iter().any(|h| h["id"] == json!(c.host_id) && h["online"] == false)).await;
    assert_eq!((first(&a).await, first(&a).await), (json!(true), json!(false)));
    until("b is told", async || kept(&dirs[1])).await;
    assert_eq!((due(&a, "improver").await, due(&b, "improver").await, first(&b).await), (json!({ "due": false }), json!({ "due": false }), json!(false)));
    assert!(!kept(&dirs[2]));
    // Names are checked.
    assert_eq!(ask(&a, "intro.show", json!({ "name": "../x" })).await.unwrap_err()["code"], json!("invalid_params"));
    let c = daemon(&dirs[2], Some(at_c)).await;
    until("c is told when it is back", async || kept(&dirs[2])).await;

    // Kept over a restart.
    a.shutdown().await;
    let a = daemon(&dirs[0], None).await;
    assert_eq!(due(&a, "improver").await, json!({ "due": false }));
    tokio::join!(a.shutdown(), b.shutdown(), c.shutdown());
}

async fn when_it_is_time(home: &Path) {
    // Six days old; eight days old with work on three; old enough.
    for (name, age, days, yes) in [("young", 6, 6, false), ("idle", 8, 3, false), ("old", 8, 5, true)] {
        let d = dir(home, name);
        in_use(&d, age, days);
        let a = daemon(&d, None).await;
        assert_eq!(due(&a, "improver").await, json!({ "due": yes }), "{name}");
        a.shutdown().await;
    }

    // One linked in one direction only knows more: this one learns it when it asks.
    let (d, e) = (dir(home, "old"), dir(home, "seen"));
    let (a, b) = (daemon(&d, None).await, daemon(&e, None).await);
    assert_eq!(first(&b).await, json!(true));
    link(&a, &b).await;
    until("learned from b", async || due(&a, "improver").await["due"] == false && kept(&d)).await;
    tokio::join!(a.shutdown(), b.shutdown());

    // On or once on: nothing to introduce, also on a host that only followed it.
    let (d, e) = (dir(home, "on"), dir(home, "follows"));
    in_use(&d, 20, 6);
    in_use(&e, 20, 6);
    let (a, b) = (daemon(&d, None).await, daemon(&e, None).await);
    link(&a, &b).await;
    ask(&a, "improver.set", json!({ "enabled": true })).await.unwrap();
    until("b follows it", async || due(&b, "improver").await["due"] == false).await;
    ask(&a, "improver.set", json!({ "enabled": false })).await.unwrap();
    until("b follows none", async || ask(&b, "improver.get", json!({})).await.unwrap().get("role").is_none()).await;
    assert_eq!((due(&a, "improver").await, due(&b, "improver").await), (json!({ "due": false }), json!({ "due": false })));
    tokio::join!(a.shutdown(), b.shutdown());
}

/// An older daemon knows no introductions: it does not keep them from being shown.
async fn with_an_older_host(home: &Path) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let b = daemon(&dir(home, "older"), None).await;
    let target = b.local_addr();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut path = String::new();
                #[expect(clippy::result_large_err, reason = "the signature is tungstenite's")]
                let see = |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                    path = req.uri().to_string();
                    Ok(res)
                };
                let Ok(near) = tokio_tungstenite::accept_hdr_async(stream, see).await else { return };
                let Ok((far, _)) = tokio_tungstenite::connect_async(format!("ws://{target}{path}")).await else { return };
                let ((to_near, from_near), (to_far, from_far)) = (near.split(), far.split());
                let asked = from_near.map(|m| m.map(|m| if let Message::Text(t) = m { Message::Text(t.replace("\"intro.", "\"notyet.").into()) } else { m }));
                let _ = tokio::join!(asked.forward(to_far), from_far.forward(to_near));
            });
        }
    });
    let d = dir(home, "newer");
    in_use(&d, 20, 6);
    let a = daemon(&d, None).await;
    project(home, &a, "beside-an-older-host", 2).await;
    assert_eq!(due(&a, "coordinator").await["due"], json!(true));
    let host = ask(&a, "hosts.add", json!({ "kind": "direct", "url": url, "token": b.token })).await.unwrap();
    until("linked", async || online(&a, host["id"].as_str().unwrap_or(&b.host_id)).await).await;
    assert_eq!(due(&a, "improver").await["due"], json!(true), "although one cannot say");
    assert_eq!(due(&a, "coordinator").await["due"], json!(false), "it may be in use there");
    assert_eq!(first(&a).await, json!(true));
    tokio::join!(a.shutdown(), b.shutdown());
}

/// The first of all that is due.
async fn next(daemon: &Daemon) -> Value {
    ask(daemon, "intro.next", json!({ "names": ["improver", "coordinator"] })).await.unwrap()
}

/// A project whose user started `agents` agents just now; its id and its coordinator's agent.
async fn project(home: &Path, daemon: &Daemon, name: &str, agents: usize) -> (String, String) {
    let path = home.join("work").join(name);
    std::fs::create_dir_all(&path).unwrap();
    let project = ask(daemon, "projects.add", json!({ "path": path })).await.unwrap()["id"].as_str().unwrap().to_owned();
    for i in 0..agents {
        ask(daemon, "agents.create", json!({ "projectId": project, "title": format!("Agent {i}") })).await.unwrap();
    }
    let coordinators = ask(daemon, "coordinators.list", json!({ "projectId": project })).await.unwrap();
    (project, coordinators[0]["agentId"].as_str().unwrap().to_owned())
}

fn rules(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("data/introduction-rules.json")).unwrap()).unwrap()
}

/// The last introduction was `days` ago.
fn shown_ago(dir: &Path, days: i64) {
    let mut kept = rules(dir);
    kept["lastShown"] = json!(util::now_ms() - days * DAY);
    std::fs::write(dir.join("data/introduction-rules.json"), kept.to_string()).unwrap();
}

async fn one_a_week_in_order(home: &Path) {
    let (d, e) = (dir(home, "week-a"), dir(home, "week-b"));
    in_use(&d, 20, 6);
    let (a, b) = (daemon(&d, None).await, daemon(&e, None).await);
    let (at_a, at_b) = (a.local_addr(), b.local_addr());
    link(&a, &b).await;
    link(&b, &a).await;
    // Several agents work on the other host.
    let (p, coordinator) = project(home, &b, "shop", 2).await;
    let improver = json!({ "name": "improver" });
    let shop = json!({ "name": "coordinator", "about": { "hostId": b.host_id, "projectId": p } });
    let of = |name: &'static str| json!({ "names": [name] });
    until("both are due", async || ask(&a, "intro.next", of("coordinator")).await.unwrap() == shop && next(&a).await == improver).await;
    assert_eq!(due(&a, "coordinator").await, json!({ "due": true }), "older pages ask one by one");
    assert_eq!(next(&b).await, improver);

    // The first one is shown: the other waits, on both hosts, also when it is asked for directly.
    assert_eq!(first(&a).await, json!(true));
    assert_eq!(next(&a).await, json!({}));
    until("b is told", async || next(&b).await == json!({})).await;
    for host in [&a, &b] {
        assert_eq!(ask(host, "intro.show", json!({ "name": "coordinator" })).await.unwrap(), json!({ "first": false }));
    }
    tokio::join!(a.shutdown(), b.shutdown());
    shown_ago(&d, 6);
    shown_ago(&e, 6);
    let (a, b) = (daemon(&d, Some(at_a)).await, daemon(&e, Some(at_b)).await);
    until("linked again", async || online(&a, &b.host_id).await && online(&b, &a.host_id).await).await;
    assert_eq!((next(&a).await, next(&b).await), (json!({}), json!({})));
    tokio::join!(a.shutdown(), b.shutdown());
    shown_ago(&d, 8);
    shown_ago(&e, 8);
    let (a, b) = (daemon(&d, Some(at_a)).await, daemon(&e, Some(at_b)).await);
    until("a week later", async || next(&a).await == shop && next(&b).await == shop).await;

    // Off for all hosts and introductions, whichever host it is said to.
    assert_eq!(ask(&b, "intro.settings", Value::Null).await.unwrap(), json!({ "off": false }));
    assert_eq!(ask(&b, "intro.settings", json!({ "off": true })).await.unwrap(), json!({ "off": true }));
    until("a is told", async || ask(&a, "intro.settings", Value::Null).await.unwrap() == json!({ "off": true })).await;
    assert_eq!((next(&a).await, next(&b).await), (json!({}), json!({})));
    assert_eq!(ask(&a, "intro.show", json!({ "name": "coordinator" })).await.unwrap(), json!({ "first": false }));
    // What was said later counts, also after a while apart.
    b.shutdown().await;
    ask(&a, "intro.settings", json!({ "off": false })).await.unwrap();
    let b = daemon(&e, Some(at_b)).await;
    until("b learns it", async || ask(&b, "intro.settings", Value::Null).await.unwrap() == json!({ "off": false }) && next(&b).await == shop).await;
    until("due again", async || next(&a).await == shop).await;

    // The user writes to a coordinator: no introduction, but the next one need not wait for that.
    let before = rules(&d)["lastShown"].clone();
    let _ = ask(&b, "agents.prompt", json!({ "id": coordinator, "message": "Hi" })).await;
    let told = |dir: &Path| std::fs::read_to_string(dir.join("data/introductions.json")).unwrap().contains("\"coordinator\"");
    until("both know", async || told(&d) && told(&e)).await;
    assert_eq!((next(&a).await, next(&b).await, &rules(&d)["lastShown"]), (json!({}), json!({}), &before));
    tokio::join!(a.shutdown(), b.shutdown());
}

async fn online(daemon: &Daemon, host: &str) -> bool {
    ask(daemon, "hosts.list", json!({})).await.unwrap().as_array().unwrap().iter().any(|h| h["id"] == json!(host) && h["online"] == true)
}

/// Nobody needs to be told what they use.
async fn not_for_who_has_one(home: &Path) {
    for (name, used) in [("unused", false), ("written-to", true), ("log-off", true), ("switched-off", true)] {
        let d = dir(home, name);
        in_use(&d, 20, 6);
        let a = daemon(&d, None).await;
        let (p, coordinator) = project(home, &a, name, 2).await;
        let coordinator_due = async || ask(&a, "intro.next", json!({ "names": ["coordinator"] })).await.unwrap()["name"] == "coordinator";
        assert!(coordinator_due().await, "{name}");
        if name == "switched-off" {
            // An earlier version did not keep that: only the switch tells.
            ask(&a, "coordinators.set", json!({ "projectId": p, "enabled": false })).await.unwrap();
        } else if used {
            if name == "log-off" {
                ask(&a, "insights.settings", json!({ "enabled": false })).await.unwrap();
            }
            let _ = ask(&a, "agents.prompt", json!({ "id": coordinator, "message": "Hi" })).await;
        }
        a.shutdown().await;
        let _ = std::fs::remove_file(d.join("data/introductions.json"));
        if name == "log-off" {
            // It has a session since.
            let meta = d.join("data/agents").join(&coordinator).join("meta.json");
            let mut kept: Value = serde_json::from_str(&std::fs::read_to_string(&meta).unwrap()).unwrap();
            let summary = if kept.get("summary").is_some() { &mut kept["summary"] } else { &mut kept };
            summary["sessionFile"] = json!("/s/a.jsonl");
            std::fs::write(meta, kept.to_string()).unwrap();
        }
        let a = daemon(&d, None).await;
        assert_eq!(ask(&a, "intro.next", json!({ "names": ["coordinator"] })).await.unwrap()["name"] == "coordinator", !used, "{name}");
        a.shutdown().await;
    }
}

/// An agent a schedule started is not one of the user's.
async fn not_for_scheduled_agents(home: &Path) {
    let d = dir(home, "scheduled");
    in_use(&d, 20, 6);
    let a = daemon(&d, None).await;
    let (p, _) = project(home, &a, "scheduled", 1).await;
    let schedule = ask(&a, "schedules.add", json!({ "projectId": p, "name": "Daily", "prompt": "Look around", "cron": "0 8 * * *" })).await.unwrap();
    ask(&a, "schedules.run", json!({ "projectId": p, "scheduleId": schedule["id"], "id": schedule["id"] })).await.unwrap();
    let agents = async || ask(&a, "agents.list", json!({})).await.unwrap().as_array().unwrap().iter().filter(|a| a["role"].is_null()).count();
    until("the run started one", async || agents().await == 2).await;
    assert_eq!(due(&a, "coordinator").await, json!({ "due": false }));
    ask(&a, "agents.create", json!({ "projectId": p, "title": "By hand" })).await.unwrap();
    assert_eq!(due(&a, "coordinator").await, json!({ "due": true }));
    a.shutdown().await;
}

/// The names an earlier version kept are read, and stay readable for it.
async fn after_an_update(home: &Path) {
    for (name, days, due) in [("updated-lately", 2, false), ("updated-late", 8, true)] {
        let d = dir(home, name);
        in_use(&d, 20, 6);
        let before = json!({ "improver": util::now_ms() - days * DAY }).to_string();
        std::fs::write(d.join("data/introductions.json"), &before).unwrap();
        let a = daemon(&d, None).await;
        project(home, &a, name, 2).await;
        assert_eq!(next(&a).await["name"] == "coordinator", due, "{name}");
        a.shutdown().await;
        assert_eq!(std::fs::read_to_string(d.join("data/introductions.json")).unwrap(), before);
    }
}

async fn the_example(home: &Path) {
    let a = daemon(&dir(home, "example"), None).await;
    let begun = Instant::now();
    assert_eq!(ask(&a, "improver.example", json!({})).await.unwrap(), json!({ "pending": true }), "counted behind the call");
    assert!(begun.elapsed() < Duration::from_secs(1));
    let mut got = Value::Null;
    until("counted", async || {
        got = ask(&a, "improver.example", json!({})).await.unwrap();
        got.get("pending").is_none()
    })
    .await;
    let example = json!({ "kind": "tool", "tool": "edit", "before": { "errors": 40, "calls": 200 }, "now": { "errors": 2, "calls": 250 }, "hosts": ["example"], "days": 30 });
    assert_eq!(got, json!({ "example": example }));
    a.shutdown().await;

    // Too little to say anything.
    std::fs::remove_dir_all(home.join(".omp")).unwrap();
    omp_home(home, 5);
    let a = daemon(&dir(home, "little"), None).await;
    until("counted", async || ask(&a, "improver.example", json!({})).await.unwrap() == json!({})).await;
    a.shutdown().await;
}

#[test]
fn features_are_introduced_once() {
    let home = std::env::temp_dir().join(format!("coocoo-test-intro-{}", util::new_id()));
    omp_home(&home, 40);
    std::fs::write(home.join("omp"), "#!/bin/sh\nexit 0\n").unwrap();
    std::fs::set_permissions(home.join("omp"), std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    // SAFETY: no other thread runs yet; this is the only test of the binary.
    unsafe { std::env::set_var("HOME", &home) };
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        once_for_all_hosts(&home).await;
        when_it_is_time(&home).await;
        with_an_older_host(&home).await;
        one_a_week_in_order(&home).await;
        not_for_who_has_one(&home).await;
        not_for_scheduled_agents(&home).await;
        after_an_update(&home).await;
        the_example(&home).await;
    });
    let _ = std::fs::remove_dir_all(&home);
}
