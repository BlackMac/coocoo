//! Two in-process daemons on ephemeral ports: auth, health, CDP routing, peer linking,
//! request forwarding, event relay, offline/reconnect.

use std::io::{Read, Write};
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use coocoo_core::{Daemon, DaemonOptions};
use coocoo_proto::{Paths, util};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{self, Message};

mod common;

const STEP: Duration = Duration::from_secs(20);

struct TempHome(PathBuf);

impl TempHome {
    fn new(tag: &str) -> TempHome {
        // Never launch a real Chromium from these tests; CDP routing is asserted through the error.
        Self::with_config(tag, "[browser]\nchromePath = \"/nonexistent/coocoo-test-chrome\"\n")
    }

    fn with_config(tag: &str, config_toml: &str) -> TempHome {
        let dir = std::env::temp_dir().join(format!("coocoo-test-{tag}-{}", util::new_id()));
        let config = dir.join("config");
        std::fs::create_dir_all(&config).unwrap();
        std::fs::write(config.join("config.toml"), config_toml).unwrap();
        TempHome(dir)
    }

    fn paths(&self) -> Paths {
        Paths::under(self.0.clone())
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn start(home: &TempHome, listen: &str) -> Arc<Daemon> {
    common::start(home.paths(), listen).await
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

struct Client {
    ws: Ws,
    next: u64,
    events: Vec<Value>,
}

impl Client {
    async fn connect(daemon: &Daemon) -> Client {
        let url = format!("{}?token={}", daemon.ws_url(), daemon.token);
        let (ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        Client { ws, next: 1, events: Vec::new() }
    }

    async fn call(&mut self, host: Option<&str>, method: &str, params: Value) -> Result<Value, Value> {
        self.call_within(STEP, host, method, params).await
    }

    async fn call_within(&mut self, limit: Duration, host: Option<&str>, method: &str, params: Value) -> Result<Value, Value> {
        let id = self.next;
        self.next += 1;
        let mut req = json!({ "id": id, "method": method, "params": params });
        if let Some(host) = host {
            req["host"] = json!(host);
        }
        self.ws.send(Message::Text(req.to_string().into())).await.unwrap();
        let wait = async {
            loop {
                let frame = self.next_frame().await;
                if frame.get("event").is_some() {
                    self.events.push(frame);
                } else if frame["id"] == json!(id) {
                    return match frame.get("error") {
                        Some(err) => Err(err.clone()),
                        None => Ok(frame["result"].clone()),
                    };
                }
            }
        };
        tokio::time::timeout(limit, wait).await.unwrap_or_else(|_| panic!("{method} timed out"))
    }

    async fn next_frame(&mut self) -> Value {
        loop {
            match self.ws.next().await.expect("socket closed").unwrap() {
                Message::Text(text) => return serde_json::from_str(text.as_str()).unwrap(),
                _ => continue,
            }
        }
    }

    /// First buffered or future event matching `pred`.
    async fn event(&mut self, what: &str, pred: impl Fn(&Value) -> bool) -> Value {
        if let Some(pos) = self.events.iter().position(&pred) {
            return self.events.remove(pos);
        }
        let mut skipped = Vec::new();
        let wait = async {
            loop {
                let frame = self.next_frame().await;
                if frame.get("event").is_some() && pred(&frame) {
                    return frame;
                }
                skipped.push(format!("{}@{}", frame["event"].as_str().unwrap_or("response"), frame["host"]));
            }
        };
        match tokio::time::timeout(STEP, wait).await {
            Ok(frame) => frame,
            Err(_) => panic!("no {what} event; saw {skipped:?}"),
        }
    }
}

fn http_get(addr: SocketAddr, path: &str, host: &str) -> (u16, String) {
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(STEP)).unwrap();
    write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, body.to_owned())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn http_surface() {
    let home = TempHome::new("http");
    let daemon = start(&home, "127.0.0.1:0").await;
    let addr = daemon.local_addr();
    let host = addr.to_string();

    let (status, body) = tokio::task::spawn_blocking(move || http_get(addr, "/api/health", &host)).await.unwrap();
    assert_eq!(status, 200);
    let health: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(health["ok"], json!(true));
    assert_eq!(health["hostId"], json!(daemon.host_id));

    // Bad token: the upgrade is refused with 401.
    let bad = format!("{}?token=nope", daemon.ws_url());
    match tokio_tungstenite::connect_async(bad).await {
        Err(tungstenite::Error::Http(resp)) => assert_eq!(resp.status(), 401),
        other => panic!("expected 401, got {:?}", other.map(|_| ())),
    }

    // Static UI or the "not built" page; SPA routes fall back to it.
    let host = addr.to_string();
    let (status, _) = tokio::task::spawn_blocking(move || http_get(addr, "/agents/xyz", &host)).await.unwrap();
    assert_eq!(status, 200);

    let mut client = Client::connect(&daemon).await;
    let err = client.call(None, "nope.method", json!({})).await.unwrap_err();
    assert_eq!(err["code"], json!("unknown_method"));
    let err = client.call(Some("not-a-host"), "projects.list", json!({})).await.unwrap_err();
    assert_eq!(err["code"], json!("not_found"));

    // Each profile gets its own loopback discovery root (puppeteer drops any path from
    // `browser.cdpUrl`). Chromium cannot start here, so discovery answers with a JSON error;
    // a foreign Host header is refused.
    let res = client.call(None, "browser.cdpEndpoint", json!({ "profile": "default" })).await.unwrap();
    let url = res["url"].as_str().unwrap().to_owned();
    let again = client.call(None, "browser.cdpEndpoint", json!({ "profile": "default" })).await.unwrap();
    assert_eq!(again["url"].as_str(), Some(url.as_str()));
    let cdp: SocketAddr = url.strip_prefix("http://").unwrap().parse().unwrap();
    assert!(cdp.ip().is_loopback() && cdp.port() != addr.port(), "{url}");
    let host = cdp.to_string();
    let (status, body) = tokio::task::spawn_blocking(move || http_get(cdp, "/json/version", &host)).await.unwrap();
    assert_ne!(status, 200, "{body}");
    assert_ne!(status, 403, "{body}");
    let parsed: Value = serde_json::from_str(&body).unwrap_or_else(|_| panic!("not JSON: {body}"));
    assert!(parsed["code"].is_string(), "{body}");
    let (status, _) =
        tokio::task::spawn_blocking(move || http_get(cdp, "/json/version", "evil.example:80")).await.unwrap();
    assert_eq!(status, 403);
    let profiles = client.call(None, "browser.profiles", json!({})).await.unwrap();
    let default = profiles.as_array().unwrap().iter().find(|p| p["id"] == json!("default")).unwrap();
    assert_eq!(default["cdpUrl"].as_str(), Some(url.as_str()));
    let err = client.call(None, "browser.cdpEndpoint", json!({ "profile": "../x" })).await.unwrap_err();
    assert_eq!(err["code"], json!("invalid_params"));

    daemon.shutdown().await;
}

fn git(dir: &std::path::Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// `doneAction: push`: `boards.cardDone` commits and pushes; a failed push leaves the card done
/// with `gitError`, and `boards.cardPublish` retries it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn board_done_pushes() {
    let home = TempHome::new("push");
    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;

    let bare = home.0.join("up.git");
    let repo = home.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    for (k, v) in [("user.name", "Test"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", "/dev/null")] {
        git(&repo, &["config", k, v]);
    }
    std::fs::write(repo.join("a.txt"), "a\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "initial"]);
    git(&home.0, &["clone", "-q", "--bare", repo.to_str().unwrap(), bare.to_str().unwrap()]);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&repo, &["fetch", "-q", "origin"]);
    git(&repo, &["branch", "-q", "--set-upstream-to", "origin/main"]);

    let project = client.call(None, "projects.add", json!({ "path": repo })).await.unwrap();
    let pid = project["id"].as_str().unwrap().to_owned();
    let board = client.call(None, "boards.update", json!({ "projectId": pid, "doneAction": "push" })).await.unwrap();
    assert_eq!(board["doneAction"], json!("push"));
    let err = client.call(None, "boards.update", json!({ "projectId": pid, "doneAction": "force" })).await.unwrap_err();
    assert_eq!(err["code"], json!("invalid_params"));

    let card = client.call(None, "boards.cardAdd", json!({ "projectId": pid, "title": "Add b" })).await.unwrap();
    std::fs::write(repo.join("b.txt"), "b\n").unwrap();
    let done = client.call(None, "boards.cardDone", json!({ "projectId": pid, "cardId": card["id"] })).await.unwrap();
    assert_eq!(done["card"]["column"], json!("done"), "{done}");
    assert_eq!(done["pushed"], json!(true), "{done}");
    assert!(done["card"].get("gitError").is_none(), "{done}");
    assert_eq!(git(&bare, &["log", "-1", "--format=%s", "main"]), "Add b");

    // The remote is gone: the commit is made and the card is done, the push error is noted.
    let moved = home.0.join("moved.git");
    std::fs::rename(&bare, &moved).unwrap();
    let card = client.call(None, "boards.cardAdd", json!({ "projectId": pid, "title": "Add c" })).await.unwrap();
    std::fs::write(repo.join("c.txt"), "c\n").unwrap();
    let done = client.call(None, "boards.cardDone", json!({ "projectId": pid, "cardId": card["id"] })).await.unwrap();
    assert_eq!(done["card"]["column"], json!("done"), "{done}");
    assert_eq!(done["pushed"], json!(false), "{done}");
    assert!(done["card"]["gitError"].as_str().unwrap().starts_with("push failed"), "{done}");
    assert_eq!(git(&repo, &["log", "-1", "--format=%s"]), "Add c");

    // Retry once the remote is back.
    std::fs::rename(&moved, &bare).unwrap();
    let retried = client.call(None, "boards.cardPublish", json!({ "projectId": pid, "cardId": card["id"] })).await.unwrap();
    assert_eq!(retried["pushed"], json!(true), "{retried}");
    assert!(retried["card"].get("gitError").is_none(), "{retried}");
    assert_eq!(git(&bare, &["log", "-1", "--format=%s", "main"]), "Add c");

    daemon.shutdown().await;
}

/// A repository on `main` with one commit, and hooks (none yet) in `hooks` beside it.
fn repository(dir: &std::path::Path) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::create_dir_all(dir.with_file_name("hooks")).unwrap();
    git(dir, &["init", "-q", "-b", "main"]);
    let hooks = dir.with_file_name("hooks");
    for (k, v) in [("user.name", "Test"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", hooks.to_str().unwrap())] {
        git(dir, &["config", k, v]);
    }
    std::fs::write(dir.join("a.txt"), "a\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", "initial"]);
}

/// Add a card and finish it.
async fn finish(client: &mut Client, project: &Value, title: &str) -> Result<Value, Value> {
    let card = client.call(None, "boards.cardAdd", json!({ "projectId": project, "title": title })).await.unwrap()["id"].clone();
    client.call(None, "boards.cardDone", json!({ "projectId": project, "cardId": card })).await
}

/// `boards.cardDone` finishes a card only when its work is committed or there is none: any other
/// failure of git leaves the card and the remote as they were and comes back in git's words.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn board_done_needs_the_commit() {
    let home = TempHome::new("commit");
    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;
    let (repo, bare, hook) = (home.0.join("repo"), home.0.join("up.git"), home.0.join("hooks/pre-commit"));
    repository(&repo);
    git(&home.0, &["clone", "-q", "--bare", repo.to_str().unwrap(), bare.to_str().unwrap()]);
    git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&repo, &["fetch", "-q", "origin"]);
    git(&repo, &["branch", "-q", "--set-upstream-to", "origin/main"]);
    // Not pushed yet: goes out with the next card that is finished, not with one that is not.
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "earlier"]);
    let pid = client.call(None, "projects.add", json!({ "path": repo })).await.unwrap()["id"].clone();
    let lock = repo.join(".git/index.lock");
    let refuse = |script: &str| {
        std::fs::write(&hook, format!("#!/bin/sh\n{script}\nexit 1\n")).unwrap();
        std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    };

    for action in ["push", "pullRequest"] {
        client.call(None, "boards.update", json!({ "projectId": pid, "doneAction": action })).await.unwrap();
        let card = client.call(None, "boards.cardAdd", json!({ "projectId": pid, "title": action, "column": "doing" })).await.unwrap()["id"].clone();
        let done = json!({ "projectId": pid, "cardId": card, "note": "all good" });
        let pushed = git(&bare, &["rev-parse", "main"]);
        std::fs::write(repo.join(action), "new\n").unwrap();

        for (what, says) in [("hook", "lint: 3 problems"), ("silent hook", "git commit failed"), ("lock", "index.lock"), ("lock, all staged", "index.lock")] {
            match what {
                "hook" => refuse("echo 'lint: 3 problems' >&2"),
                "silent hook" => refuse(""),
                "lock" => std::fs::write(&lock, "").unwrap(),
                _ => {
                    git(&repo, &["add", "-A"]);
                    std::fs::write(&lock, "").unwrap();
                }
            }
            let result = client.call(None, "boards.cardDone", done.clone()).await;
            let _ = (std::fs::remove_file(&hook), std::fs::remove_file(&lock));
            let err = result.expect_err(what);
            let message = err["message"].as_str().unwrap();
            assert!(message.contains(says) && message.contains("stays where it is") && !message.trim_end().ends_with(':'), "{what}: {err}");
            let board = client.call(None, "boards.get", json!({ "projectId": pid })).await.unwrap();
            let now = board["cards"].as_array().unwrap().iter().find(|c| c["id"] == card).unwrap().clone();
            assert!(now["column"] == "doing" && now["note"].is_null() && now["gitError"].is_null(), "{what}: {now}");
            assert_eq!(git(&bare, &["rev-parse", "main"]), pushed, "{what}");
        }
        // Everything is staged by now; with the trouble gone the same call commits and pushes it.
        let result = client.call(None, "boards.cardDone", done).await.unwrap();
        assert!(result["commit"]["summary"] == action && result["pushed"] == true && result["card"]["note"].as_str().unwrap().starts_with("all good"), "{result}");
        assert_eq!(git(&bare, &["log", "-1", "--format=%s", "main"]), action);
        assert_eq!(git(&repo, &["status", "--porcelain"]), "");
        // Finished again without a change, the card keeps its commit.
        let again = client.call(None, "boards.cardDone", json!({ "projectId": pid, "cardId": card })).await.unwrap();
        assert!(again["commitSkipped"] == "nothing to commit" && again["card"]["commit"] == result["commit"], "{again}");
    }
    client.call(None, "boards.update", json!({ "projectId": pid, "doneAction": "commit" })).await.unwrap();

    // Nothing changed, then only an untracked file, then a merge that changes no file.
    let result = finish(&mut client, &pid, "nothing").await.unwrap();
    assert_eq!((&result["commitSkipped"], &result["commit"], &result["card"]["column"]), (&json!("nothing to commit"), &Value::Null, &json!("done")));
    std::fs::write(repo.join("untracked"), "x\n").unwrap();
    assert_eq!(finish(&mut client, &pid, "untracked").await.unwrap()["commit"]["summary"], "untracked");
    git(&repo, &["checkout", "-q", "-b", "side", "HEAD~1"]);
    git(&repo, &["commit", "-q", "--allow-empty", "-m", "side"]);
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["merge", "-q", "-s", "ours", "--no-commit", "--no-ff", "side"]);
    assert_eq!(finish(&mut client, &pid, "merge").await.unwrap()["commit"]["summary"], "merge");
    assert_eq!(git(&repo, &["log", "-1", "--format=%P"]).split(' ').count(), 2);

    // No repository is no failure; a repository git cannot read is one.
    let plain = home.0.join("plain");
    std::fs::create_dir_all(&plain).unwrap();
    let id = client.call(None, "projects.add", json!({ "path": plain })).await.unwrap()["id"].clone();
    let result = finish(&mut client, &id, "plain").await.unwrap();
    assert_eq!((&result["commitSkipped"], &result["card"]["column"]), (&json!("not a git repository"), &json!("done")));
    std::fs::write(plain.join(".git"), "gitdir: /nonexistent/worktrees/gone\n").unwrap();
    let err = finish(&mut client, &id, "broken").await.unwrap_err();
    // What git says about it differs between its versions.
    assert!(err["code"] == "conflict" && err["message"].as_str().unwrap().contains("git cannot use the repository of"), "{err}");

    daemon.shutdown().await;
}

/// Many requests that wait for a slow git keep nothing else on their connection from being answered,
/// also not on the one link to another host.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn slow_git_holds_nobody_up() {
    let (home_a, home_b) = (TempHome::new("slowgit-a"), TempHome::new("slowgit-b"));
    let (a, b) = (start(&home_a, "127.0.0.1:0").await, start(&home_b, "127.0.0.1:0").await);
    let repo = home_b.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    let mut client = Client::connect(&a).await;
    client.call(None, "hosts.add", json!({ "kind": "direct", "url": b.ws_url(), "token": b.token })).await.unwrap();
    client.call(Some(&b.host_id), "projects.add", json!({ "path": repo })).await.unwrap();
    // From now on every look at the files takes this long.
    let slow = home_b.0.join("slow");
    std::fs::write(&slow, "#!/bin/sh\nsleep 2\nexit 1\n").unwrap();
    std::fs::set_permissions(&slow, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(&repo, &["config", "core.fsmonitor", slow.to_str().unwrap()]);
    for host in [&b.host_id, &a.host_id] {
        for id in 1000..1100 {
            let req = json!({ "id": id, "host": host, "method": "git.diff", "params": { "cwd": repo } });
            client.ws.send(Message::Text(req.to_string().into())).await.unwrap();
        }
        client.ws.send(Message::Text(json!({ "id": 1, "host": host, "method": "agents.list" }).to_string().into())).await.unwrap();
        let first = tokio::time::timeout(STEP, async {
            loop {
                let frame = client.next_frame().await;
                if frame.get("event").is_none() {
                    return frame;
                }
            }
        });
        assert_eq!(first.await.expect("no answer")["id"], json!(1));
        client = Client::connect(&a).await;
    }
    a.shutdown().await;
    b.shutdown().await;
}

/// An omp stand-in for `--mode rpc-ui`: accepts every command and fails every prompt the way a
/// provider limit does (a `prompt_result` with status `error`).
const FAILING_OMP: &str = r#"#!/usr/bin/env python3
import json, sys
def send(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()
send({"type": "ready"})
for line in sys.stdin:
    msg = json.loads(line)
    kind, rid = msg.get("type"), msg.get("id")
    data = {"toolNames": [t["name"] for t in msg.get("tools", [])]} if kind == "set_host_tools" else {}
    if kind == "prompt":
        data = {"agentInvoked": True}
    send({"type": "response", "id": rid, "command": kind, "success": True, "data": data})
    if kind == "prompt":
        send({"type": "agent_start"})
        send({"type": "prompt_result", "id": rid, "agentInvoked": True, "status": "error", "sessionSettled": True,
              "error": {"message": "You have reached your specified API usage limits\nretry later", "retryable": False}})
"#;

/// A refining agent whose run fails before it calls `kanban_refine` no longer leaves the card
/// marked `refining`; the error's first line becomes the card's note.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failed_refinement_clears_refining() {
    let dir = std::env::temp_dir().join(format!("coocoo-test-omp-{}", util::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let omp = dir.join("omp");
    std::fs::write(&omp, FAILING_OMP).unwrap();
    std::fs::set_permissions(&omp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let config = format!("[browser]\nchromePath = \"/nonexistent/coocoo-test-chrome\"\n[agents]\nompPath = {:?}\n", omp.to_str().unwrap());
    let home = TempHome::with_config("refine", &config);
    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;

    let repo = home.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let project = client.call(None, "projects.add", json!({ "path": repo })).await.unwrap();
    let pid = project["id"].as_str().unwrap().to_owned();
    let card = client.call(None, "boards.cardAdd", json!({ "projectId": pid, "title": "Plan it" })).await.unwrap();
    let started = client.call(None, "boards.cardRefine", json!({ "projectId": pid, "cardId": card["id"] })).await.unwrap();
    assert!(started["agentId"].is_string(), "{started}");

    let deadline = tokio::time::Instant::now() + STEP;
    let card = loop {
        let board = client.call(None, "boards.get", json!({ "projectId": pid })).await.unwrap();
        let card = board["cards"].as_array().unwrap().iter().find(|c| c["id"] == card["id"]).unwrap().clone();
        if card.get("refining").is_none() {
            break card;
        }
        assert!(tokio::time::Instant::now() < deadline, "card still refining: {card}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(card["note"], json!("Refinement aborted: You have reached your specified API usage limits"), "{card}");
    assert_eq!(card["column"], json!("todo"), "{card}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An omp stand-in that answers every prompt with streamed text: `You said: <message>`.
const ECHO_OMP: &str = r#"#!/usr/bin/env python3
import json, sys
def send(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()
send({"type": "ready"})
n = 0
for line in sys.stdin:
    msg = json.loads(line)
    kind, rid = msg.get("type"), msg.get("id")
    data = {"toolNames": [t["name"] for t in msg.get("tools", [])]} if kind == "set_host_tools" else {}
    if kind == "prompt":
        data = {"agentInvoked": True}
    send({"type": "response", "id": rid, "command": kind, "success": True, "data": data})
    if kind == "prompt":
        n += 1
        user = {"role": "user", "content": [{"type": "text", "text": msg["message"]}], "timestamp": 1}
        text = "You said: " + msg["message"]
        mid = "a%d" % n
        send({"type": "agent_start"})
        send({"type": "turn_start"})
        send({"type": "message_start", "message": user, "messageId": "u%d" % n})
        send({"type": "message_end", "message": user, "messageId": "u%d" % n})
        send({"type": "message_start", "message": {"role": "assistant", "content": []}, "messageId": mid})
        send({"type": "message_update", "assistantMessageEvent": {"type": "text_start", "contentIndex": 0}, "message": {"role": "assistant"}, "messageId": mid})
        for part in ("You said: ", msg["message"]):
            send({"type": "message_update", "assistantMessageEvent": {"type": "text_delta", "contentIndex": 0, "delta": part}, "message": {"role": "assistant"}, "messageId": mid})
        final = {"role": "assistant", "content": [{"type": "text", "text": text}]}
        send({"type": "message_update", "assistantMessageEvent": {"type": "text_end", "contentIndex": 0, "content": text}, "message": {"role": "assistant"}, "messageId": mid})
        send({"type": "message_end", "message": final, "messageId": mid})
        send({"type": "turn_end", "message": final})
        send({"type": "agent_end", "messages": [user, final]})
        send({"type": "prompt_result", "id": rid, "agentInvoked": True, "status": "completed", "sessionSettled": True})
        send({"type": "session_settled"})
"#;

/// `METHOD path` with a bearer token and JSON body; the body de-chunked.
fn http_json(addr: SocketAddr, method: &str, path: &str, token: &str, body: &str) -> (u16, String) {
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(STEP)).unwrap();
    write!(
        stream,
        "{method} {path} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    )
    .unwrap();
    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    let (head, mut rest) = response.split_once("\r\n\r\n").unwrap();
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    if !head.to_ascii_lowercase().contains("transfer-encoding: chunked") {
        return (status, rest.to_owned());
    }
    let mut body = String::new();
    while let Some((size, after)) = rest.split_once("\r\n") {
        let size = usize::from_str_radix(size.trim(), 16).unwrap();
        if size == 0 {
            break;
        }
        body.push_str(&after[..size]);
        rest = &after[size + 2..];
    }
    (status, body)
}

/// Waits until the agent's turn is over.
async fn until_idle(client: &mut Client, host: Option<&str>, id: &str) {
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let out = client.call(host, "agents.output", json!({ "id": id })).await.unwrap();
        if out["status"] == json!("idle") {
            return;
        }
        assert!(tokio::time::Instant::now() < deadline, "agent still {}", out["status"]);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

/// The OpenAI-compatible API: models, a plain and a streamed completion of a local agent (only
/// the new turn's text), and a completion of an agent on a peer through the home daemon.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn openai_api() {
    let dir = std::env::temp_dir().join(format!("coocoo-test-omp-{}", util::new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    let omp = dir.join("omp");
    std::fs::write(&omp, ECHO_OMP).unwrap();
    std::fs::set_permissions(&omp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let config = format!("[browser]\nchromePath = \"/nonexistent/coocoo-test-chrome\"\n[agents]\nompPath = {:?}\n", omp.to_str().unwrap());
    let home_a = TempHome::with_config("oai-a", &config);
    let home_b = TempHome::with_config("oai-b", &config);
    let a = start(&home_a, "127.0.0.1:0").await;
    let b = start(&home_b, "127.0.0.1:0").await;
    let mut client = Client::connect(&a).await;
    client.call(None, "hosts.add", json!({ "kind": "direct", "url": b.ws_url(), "token": b.token })).await.unwrap();

    let local = client.call(None, "agents.create", json!({ "cwd": home_a.0, "prompt": "first" })).await.unwrap();
    let local = local["id"].as_str().unwrap().to_owned();
    let remote = client.call(Some(&b.host_id), "agents.create", json!({ "cwd": home_b.0, "prompt": "first" })).await.unwrap();
    let remote = remote["id"].as_str().unwrap().to_owned();
    until_idle(&mut client, None, &local).await;
    until_idle(&mut client, Some(&b.host_id), &remote).await;

    let addr = a.local_addr();
    let token = a.token.clone();
    let req = move |method: &'static str, path: String, token: String, body: String| {
        tokio::task::spawn_blocking(move || http_json(addr, method, &path, &token, &body))
    };

    let (status, _) = req("GET", "/v1/models".into(), "nope".into(), String::new()).await.unwrap();
    assert_eq!(status, 401);
    let (status, body) = req("GET", "/v1/models".into(), token.clone(), String::new()).await.unwrap();
    assert_eq!(status, 200, "{body}");
    let models: Value = serde_json::from_str(&body).unwrap();
    let ids: Vec<&str> = models["data"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert!(ids.contains(&local.as_str()) && ids.contains(&remote.as_str()), "{body}");

    // Only the last user message goes to the agent; the answer is that turn's text alone.
    let chat = json!({ "model": local, "messages": [
        { "role": "user", "content": "ignored" }, { "role": "assistant", "content": "x" }, { "role": "user", "content": "hello" }
    ] });
    let (status, body) = req("POST", "/v1/chat/completions".into(), token.clone(), chat.to_string()).await.unwrap();
    assert_eq!(status, 200, "{body}");
    let done: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(done["choices"][0]["message"]["content"], json!("You said: hello"), "{body}");
    assert_eq!(done["object"], json!("chat.completion"));

    // Streamed, through the agent's own base URL (`model` ignored).
    let chat = json!({ "model": "whatever", "stream": true, "messages": [{ "role": "user", "content": "again" }] });
    let (status, body) = req("POST", format!("/agents/{local}/v1/chat/completions"), token.clone(), chat.to_string()).await.unwrap();
    assert_eq!(status, 200, "{body}");
    let data: Vec<&str> = body.lines().filter_map(|l| l.strip_prefix("data: ")).collect();
    assert_eq!(data.last(), Some(&"[DONE]"), "{body}");
    let chunks: Vec<Value> = data[..data.len() - 1].iter().map(|d| serde_json::from_str(d).unwrap()).collect();
    let text: String = chunks.iter().filter_map(|c| c["choices"][0]["delta"]["content"].as_str()).collect();
    assert_eq!(text, "You said: again", "{body}");
    assert_eq!(chunks.last().unwrap()["choices"][0]["finish_reason"], json!("stop"));

    // An agent on the peer, through the home daemon.
    let chat = json!({ "model": remote, "messages": [{ "role": "user", "content": "over there" }] });
    let (status, body) = req("POST", "/v1/chat/completions".into(), token.clone(), chat.to_string()).await.unwrap();
    assert_eq!(status, 200, "{body}");
    let done: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(done["choices"][0]["message"]["content"], json!("You said: over there"), "{body}");

    let chat = json!({ "model": "no-such-agent", "messages": [{ "role": "user", "content": "hi" }] });
    let (status, body) = req("POST", "/v1/chat/completions".into(), token.clone(), chat.to_string()).await.unwrap();
    assert_eq!(status, 404, "{body}");
    assert!(serde_json::from_str::<Value>(&body).unwrap()["error"]["message"].is_string());

    a.shutdown().await;
    b.shutdown().await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// A project new to the host gets a coordinator that sleeps until its first message; adding the
/// same directory again changes nothing; removed and added again, one that was on is replaced and
/// one that was off (even with its agent deleted) stays off; a persona project gets none.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn new_projects_get_a_coordinator() {
    let home = TempHome::new("coordinator");
    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;
    let coordinators = |list: &Value| list.as_array().unwrap().iter().filter(|a| a["role"] == json!("coordinator")).cloned().collect::<Vec<_>>();

    let repo = home.0.join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let project = client.call(None, "projects.add", json!({ "path": repo })).await.unwrap();
    let pid = project["id"].as_str().unwrap().to_owned();
    let agents = client.call(None, "agents.list", json!({})).await.unwrap();
    let found = coordinators(&agents);
    assert_eq!(found.len(), 1, "{agents}");
    assert_eq!(found[0]["projectId"], json!(pid));
    assert_eq!(found[0]["status"], json!("hibernated"), "no process before its first message");
    let list = client.call(None, "coordinators.list", json!({ "projectId": pid })).await.unwrap();
    assert_eq!(list[0]["enabled"], json!(true), "{list}");
    assert!(list[0]["lookedAt"].is_i64() && list[0].get("nextRoundAt").is_none(), "no round before its first message: {list}");
    // Other settings change nothing about that; switched off and on by the user it makes its rounds.
    let set = client.call(None, "coordinators.set", json!({ "projectId": pid, "time": "09:00" })).await.unwrap();
    assert!(set["time"] == json!("09:00") && set.get("nextRoundAt").is_none(), "{set}");
    client.call(None, "coordinators.set", json!({ "projectId": pid, "enabled": false })).await.unwrap();
    let on = client.call(None, "coordinators.set", json!({ "projectId": pid, "enabled": true })).await.unwrap();
    assert!(on["nextRoundAt"].is_i64(), "{on}");

    // The same directory again: the same project, no second coordinator.
    let again = client.call(None, "projects.add", json!({ "path": repo })).await.unwrap();
    assert_eq!(again["id"], json!(pid));
    assert_eq!(coordinators(&client.call(None, "agents.list", json!({})).await.unwrap()).len(), 1);

    // Removed while on and added again: the new project gets its own, the old agent is ordinary.
    let old_agent = found[0]["id"].clone();
    client.call(None, "projects.remove", json!({ "id": pid })).await.unwrap();
    let readded = client.call(None, "projects.add", json!({ "path": repo })).await.unwrap();
    let pid = readded["id"].as_str().unwrap().to_owned();
    let all = client.call(None, "coordinators.list", json!({})).await.unwrap();
    assert_eq!(all.as_array().unwrap().len(), 1, "{all}");
    assert_eq!(all[0]["projectId"], json!(pid));
    let found = coordinators(&client.call(None, "agents.list", json!({})).await.unwrap());
    assert_eq!(found.len(), 1);
    assert_eq!(found[0]["projectId"], json!(pid));
    assert_ne!(found[0]["id"], old_agent);

    // Switched off and its agent deleted, removed and added again: it stays off.
    client.call(None, "coordinators.set", json!({ "projectId": pid, "enabled": false })).await.unwrap();
    client.call(None, "agents.delete", json!({ "id": found[0]["id"] })).await.unwrap();
    client.call(None, "projects.remove", json!({ "id": pid })).await.unwrap();
    let readded = client.call(None, "projects.add", json!({ "path": repo })).await.unwrap();
    let none = client.call(None, "coordinators.list", json!({ "projectId": readded["id"] })).await.unwrap();
    assert_eq!(none, json!([]));
    assert_eq!(coordinators(&client.call(None, "agents.list", json!({})).await.unwrap()), Vec::<Value>::new());

    // A persona project's assistant manages agents already.
    let persona = home.0.join("persona");
    std::fs::create_dir_all(persona.join(".coocoo")).unwrap();
    std::fs::write(persona.join(".coocoo/persona.toml"), "name = \"Orlando\"\n").unwrap();
    let project = client.call(None, "projects.add", json!({ "path": persona })).await.unwrap();
    assert_eq!(project["persona"]["name"], json!("Orlando"), "{project}");
    let none = client.call(None, "coordinators.list", json!({ "projectId": project["id"] })).await.unwrap();
    assert_eq!(none, json!([]));

    daemon.shutdown().await;
}

/// `projects.setPath`: same project, same coordinator in another folder, also after a restart; the
/// old folder added again is a new project with a coordinator of its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_project_changes_its_folder() {
    let home = TempHome::new("folder");
    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;
    let root = std::fs::canonicalize(&home.0).unwrap();
    let (old, new) = (root.join("all"), root.join("all/app"));
    std::fs::create_dir_all(&new).unwrap();
    let project = client.call(None, "projects.add", json!({ "path": old, "name": "App" })).await.unwrap();
    let pid = project["id"].clone();
    client.call(None, "coordinators.set", json!({ "projectId": pid, "maxAgents": 7 })).await.unwrap();
    client.call(None, "coordinators.rulesSave", json!({ "projectId": pid, "text": "be nice" })).await.unwrap();

    let same = client.call(None, "projects.setPath", json!({ "id": pid, "path": old })).await.unwrap();
    assert_eq!((&same["coordinatorMoved"], &same["rules"]), (&json!(false), &json!("none")));
    let change = client.call(None, "projects.setPath", json!({ "id": pid, "path": new })).await.unwrap();
    assert_eq!((&change["coordinatorMoved"], &change["rules"]), (&json!(true), &json!("copied")));
    assert_eq!((&change["project"]["id"], &change["project"]["name"], &change["project"]["path"]), (&pid, &json!("App"), &json!(new)));

    let readded = client.call(None, "projects.add", json!({ "path": old })).await.unwrap();
    assert_ne!(readded["id"], pid);
    let taken = client.call(None, "projects.setPath", json!({ "id": pid, "path": old })).await.unwrap_err();
    assert_eq!(taken["code"], json!("conflict"));
    daemon.shutdown().await;
    drop(daemon);

    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;
    assert_eq!(client.call(None, "projects.get", json!({ "id": pid })).await.unwrap()["path"], json!(new));
    let coordinators = client.call(None, "coordinators.list", json!({})).await.unwrap();
    let agents = client.call(None, "agents.list", json!({})).await.unwrap();
    for (project, dir, max) in [(&pid, &new, 7), (&readded["id"], &old, 3)] {
        let c = coordinators.as_array().unwrap().iter().find(|c| c["projectId"] == *project).unwrap();
        assert_eq!((&c["projectPath"], &c["maxAgents"], &c["enabled"]), (&json!(dir), &json!(max), &json!(true)));
        let agent = agents.as_array().unwrap().iter().find(|a| a["id"] == c["agentId"]).unwrap();
        assert_eq!((&agent["cwd"], &agent["role"]), (&json!(dir), &json!("coordinator")));
    }
    let rules = client.call(None, "coordinators.rules", json!({ "projectId": pid })).await.unwrap();
    assert_eq!(rules["text"], json!("be nice"));
    daemon.shutdown().await;
}

/// A removed project's coordinator gets no round, also when it was removed while an older daemon
/// ran; it stays on, so adding the directory again sets up a new one, even after its left-over
/// agent was deleted.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn removed_projects_get_no_rounds() {
    let home = TempHome::new("rounds");
    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;
    let mut ids = Vec::new();
    for name in ["gone", "kept"] {
        let dir = home.0.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        ids.push(client.call(None, "projects.add", json!({ "path": dir })).await.unwrap()["id"].clone());
    }
    // An unused one of the earlier version waits for its first message from now on.
    let unused = home.0.join("unused");
    std::fs::create_dir_all(&unused).unwrap();
    let unused = client.call(None, "projects.add", json!({ "path": unused })).await.unwrap()["id"].clone();
    client.call(None, "projects.remove", json!({ "id": ids[0] })).await.unwrap();
    let err = client.call(None, "coordinators.run", json!({ "projectId": ids[0] })).await.unwrap_err();
    assert_eq!(err["code"], json!("not_found"));
    daemon.shutdown().await;
    drop(daemon);

    // Both rounds are overdue when the daemon starts again.
    let file = home.paths().data_dir.join("coordinators.json");
    let mut stored: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    for c in stored.as_array_mut().unwrap() {
        c["nextRoundAt"] = json!(1);
        c.as_object_mut().unwrap().remove("waitsKnown");
        if c["projectId"] != unused {
            // These worked before.
            let meta = home.paths().data_dir.join("agents").join(c["agentId"].as_str().unwrap()).join("meta.json");
            let mut agent: Value = serde_json::from_slice(&std::fs::read(&meta).unwrap()).unwrap();
            agent["summary"]["sessionFile"] = json!("/s/a.jsonl");
            std::fs::write(&meta, agent.to_string()).unwrap();
        }
    }
    std::fs::write(&file, stored.to_string()).unwrap();
    let daemon = start(&home, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;

    let deadline = tokio::time::Instant::now() + STEP;
    let (gone, kept) = loop {
        let list = client.call(None, "coordinators.list", json!({})).await.unwrap();
        let of = |id: &Value| list.as_array().unwrap().iter().find(|c| c["projectId"] == *id).unwrap().clone();
        let (gone, kept) = (of(&ids[0]), of(&ids[1]));
        if gone.get("nextRoundAt").is_none() && kept.get("lastRound").is_some() {
            break (gone, kept);
        }
        assert!(tokio::time::Instant::now() < deadline, "rounds still due: {list}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert!(gone.get("lastRound").is_none(), "no round for a removed project: {gone}");
    assert_eq!(gone["enabled"], json!(true), "{gone}");
    assert_eq!(kept["lastRound"]["outcome"], json!("skipped"), "{kept}");
    assert!(kept["nextRoundAt"].as_i64().unwrap() > 1, "{kept}");
    let list = client.call(None, "coordinators.list", json!({ "projectId": unused })).await.unwrap();
    assert!(list[0].get("nextRoundAt").is_none() && list[0].get("lastRound").is_none(), "{list}");

    client.call(None, "agents.delete", json!({ "id": gone["agentId"] })).await.unwrap();
    let readded = client.call(None, "projects.add", json!({ "path": home.0.join("gone") })).await.unwrap();
    let new = client.call(None, "coordinators.list", json!({ "projectId": readded["id"] })).await.unwrap();
    assert_eq!(new[0]["enabled"], json!(true), "{new}");
    assert!(new[0].get("nextRoundAt").is_none(), "{new}");

    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_daemon_fleet() {
    let home_a = TempHome::new("a");
    let home_b = TempHome::new("b");
    let a = start(&home_a, "127.0.0.1:0").await;
    let b = start(&home_b, "127.0.0.1:0").await;
    let b_id = b.host_id.clone();
    let mut client = Client::connect(&a).await;

    let hello = client.call(None, "system.hello", Value::Null).await.unwrap();
    assert_eq!(hello["host"]["id"], json!(a.host_id));
    assert_eq!(hello["hosts"].as_array().unwrap().len(), 1);

    // Link B to A.
    let info = client
        .call(None, "hosts.add", json!({ "kind": "direct", "url": b.ws_url(), "token": b.token, "name": "box-b" }))
        .await
        .unwrap();
    assert_eq!(info["id"], json!(b_id));
    assert_eq!(info["online"], json!(true));
    assert_eq!(info["kind"], json!("direct"));
    assert_eq!(info["name"], json!("box-b"));
    let saved = std::fs::read_to_string(home_a.0.join("config/config.toml")).unwrap();
    assert!(saved.contains(&b_id), "peer id not persisted:\n{saved}");

    let hello = client.call(None, "system.hello", Value::Null).await.unwrap();
    let hosts = hello["hosts"].as_array().unwrap();
    let peer = hosts.iter().find(|h| h["id"] == json!(b_id)).expect("B in hello");
    assert_eq!(peer["online"], json!(true));

    // Adding the same daemon twice is rejected.
    let dup = client.call(None, "hosts.add", json!({ "kind": "direct", "url": b.ws_url(), "token": b.token })).await;
    assert_eq!(dup.unwrap_err()["code"], json!("conflict"));
    // Linking a daemon to itself is rejected.
    let me = client.call(None, "hosts.add", json!({ "kind": "direct", "url": a.ws_url(), "token": a.token })).await;
    assert!(me.is_err());

    // Forwarded request; B's event is relayed to A's client tagged with B.
    let project_dir = home_b.0.join("project");
    std::fs::create_dir_all(&project_dir).unwrap();
    let project =
        client.call(Some(&b_id), "projects.add", json!({ "path": project_dir.to_string_lossy() })).await.unwrap();
    assert_eq!(project["hostId"], json!(b_id));
    let event = client.event("project.updated", |e| e["event"] == json!("project.updated") && e["host"] == json!(b_id)).await;
    assert_eq!(event["data"]["id"], project["id"]);
    let listed = client.call(Some(&b_id), "projects.list", json!({})).await.unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);
    let local = client.call(None, "projects.list", json!({})).await.unwrap();
    assert_eq!(local.as_array().unwrap().len(), 0);
    // B sets up the new project's coordinator itself.
    let coordinators = client.call(Some(&b_id), "coordinators.list", json!({ "projectId": project["id"] })).await.unwrap();
    assert_eq!(coordinators.as_array().unwrap().len(), 1, "{coordinators}");

    // Stream subscription through the link: B's stats reach A's client.
    client.call(Some(&b_id), "stats.watch", json!({ "enabled": true })).await.unwrap();
    client.event("host.stats", |e| e["event"] == json!("host.stats") && e["host"] == json!(b_id)).await;
    client.call(Some(&b_id), "stats.watch", json!({ "enabled": false })).await.unwrap();

    // Rename the peer locally.
    let renamed = client.call(None, "hosts.rename", json!({ "id": b_id, "name": "build-box" })).await.unwrap();
    assert_eq!(renamed["name"], json!("build-box"));

    // B goes away: A reports it offline and fails requests fast.
    let b_addr = b.local_addr();
    client.events.clear();
    b.shutdown().await;
    drop(b);
    client
        .event("host offline", |e| {
            e["event"] == json!("host.updated") && e["data"]["id"] == json!(b_id) && e["data"]["online"] == json!(false)
        })
        .await;
    let err = client.call(Some(&b_id), "projects.list", json!({})).await.unwrap_err();
    assert_eq!(err["code"], json!("unavailable"));

    // B comes back on the same address: the link reconnects on its own.
    client.events.clear();
    let b = start(&home_b, &b_addr.to_string()).await;
    assert_eq!(b.host_id, b_id);
    client
        .event("host online", |e| {
            e["event"] == json!("host.updated") && e["data"]["id"] == json!(b_id) && e["data"]["online"] == json!(true)
        })
        .await;
    let listed = client.call(Some(&b_id), "projects.list", json!({})).await.unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1);

    // Remove B from the fleet.
    client.call(None, "hosts.remove", json!({ "id": b_id })).await.unwrap();
    client.event("host.removed", |e| e["event"] == json!("host.removed") && e["data"]["id"] == json!(b_id)).await;
    let hosts = client.call(None, "hosts.list", Value::Null).await.unwrap();
    assert_eq!(hosts.as_array().unwrap().len(), 1);
    let err = client.call(Some(&b_id), "projects.list", json!({})).await.unwrap_err();
    assert_eq!(err["code"], json!("not_found"));

    a.shutdown().await;
    b.shutdown().await;
}

/// A tab running on peer B is live-viewed by two clients of A through one remote stream; the
/// stream survives one viewer leaving. Needs a local Chromium (skipped otherwise).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_browser_stream() {
    let chrome = std::env::var("COOCOO_CHROME").ok().filter(|p| !p.is_empty()).or_else(|| {
        ["/usr/bin/google-chrome", "/usr/bin/chromium", "/usr/bin/chromium-browser"]
            .into_iter()
            .find(|p| std::path::Path::new(p).exists())
            .map(str::to_owned)
    });
    let Some(chrome) = chrome else {
        eprintln!("remote_browser_stream: no Chromium found, skipping");
        return;
    };
    let home_a = TempHome::new("browser-a");
    let home_b = TempHome::with_config("browser-b", &format!("[browser]\nchromePath = {chrome:?}\n"));
    let a = start(&home_a, "127.0.0.1:0").await;
    let b = start(&home_b, "127.0.0.1:0").await;
    let b_id = b.host_id.clone();
    let mut viewer1 = Client::connect(&a).await;
    let mut viewer2 = Client::connect(&a).await;
    viewer1.call(None, "hosts.add", json!({ "kind": "direct", "url": b.ws_url(), "token": b.token })).await.unwrap();

    // It starts the browser.
    let tab = viewer1
        .call_within(Duration::from_secs(45), Some(&b_id), "browser.open", json!({ "profile": "default", "url": format!("http://{}/", b.local_addr()) }))
        .await
        .unwrap();
    let target_id = tab["targetId"].as_str().unwrap().to_owned();
    let watch = json!({ "profile": "default", "targetId": target_id, "maxWidth": 640, "maxHeight": 480 });
    let is_frame = |e: &Value| {
        e["event"] == json!("browser.frame") && e["host"] == json!(b_id) && e["data"]["targetId"] == json!(target_id)
    };
    viewer1.call(Some(&b_id), "browser.watch", watch.clone()).await.unwrap();
    viewer2.call(Some(&b_id), "browser.watch", watch.clone()).await.unwrap();
    // Force a repaint so frames flow even for a static page.
    viewer1
        .call(Some(&b_id), "browser.resize", json!({ "profile": "default", "targetId": target_id, "width": 600, "height": 400 }))
        .await
        .unwrap();
    viewer1.event("browser.frame (viewer 1)", is_frame).await;
    viewer2.event("browser.frame (viewer 2)", is_frame).await;

    // Viewer 1 leaves; viewer 2 keeps receiving frames from the shared remote stream.
    drop(viewer1);
    tokio::time::sleep(Duration::from_millis(300)).await;
    viewer2.events.clear();
    viewer2
        .call(Some(&b_id), "browser.resize", json!({ "profile": "default", "targetId": target_id, "width": 640, "height": 420 }))
        .await
        .unwrap();
    viewer2.event("browser.frame after viewer 1 left", is_frame).await;

    viewer2.call(Some(&b_id), "browser.unwatch", json!({ "profile": "default", "targetId": target_id })).await.unwrap();
    viewer2.call(Some(&b_id), "browser.stop", json!({ "profile": "default" })).await.unwrap();
    a.shutdown().await;
    b.shutdown().await;
}

/// IPv4 address of this machine's default route, if it has one (no packets are sent).
fn lan_ip() -> Option<std::net::IpAddr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("192.0.2.1:9").ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_loopback() && !ip.is_unspecified()).then_some(ip)
}

fn config_listen(home: &TempHome) -> String {
    let text = std::fs::read_to_string(home.0.join("config/config.toml")).unwrap();
    let table: toml::Table = toml::from_str(&text).unwrap();
    table["listen"].as_str().unwrap().to_owned()
}

/// `system.network`: switching network access moves the listener (same port) without dropping
/// loopback clients, stores `listen`, refuses to strand a network client without `force` and
/// closes it with it; `--listen` is reported and not changed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn network_switch() {
    // A port outside the ephemeral range: outgoing connections on a busy machine may hold an
    // ephemeral one on another address, which would make `0.0.0.0:<port>` fail.
    let offset = (std::process::id() % 10_000) as u16;
    let free = (0..10_000u16)
        .map(|i| 20_000 + (i + offset) % 10_000)
        .find(|p| std::net::TcpListener::bind(("0.0.0.0", *p)).is_ok())
        .unwrap();
    let config = format!("listen = \"127.0.0.1:{free}\"\n[browser]\nchromePath = \"/nonexistent/coocoo-test-chrome\"\n");
    let home = TempHome::with_config("net", &config);
    let daemon = Daemon::start(DaemonOptions { paths: home.paths(), listen: None }).await.unwrap();
    let port = daemon.local_addr().port();
    let mut client = Client::connect(&daemon).await;

    let info = client.call(None, "system.network", json!(null)).await.unwrap();
    assert_eq!(info["allowNetwork"], json!(false));
    assert_eq!(info["bound"], json!(format!("127.0.0.1:{port}")));
    assert_eq!(info["connection"], json!("local"));
    assert_eq!(info["links"], json!([]), "no link for other devices while loopback-only");
    assert!(info.get("overridden").is_none());

    let info = client.call(None, "system.network", json!({ "allowNetwork": true })).await.unwrap();
    assert_eq!(info["allowNetwork"], json!(true));
    assert_eq!(info["bound"], json!(format!("0.0.0.0:{port}")));
    assert_eq!(daemon.local_addr(), format!("0.0.0.0:{port}").parse().unwrap());
    assert_eq!(config_listen(&home), format!("0.0.0.0:{port}"));
    for link in info["links"].as_array().unwrap() {
        let url = link["url"].as_str().unwrap();
        assert!(!url.contains("//127.") && url.ends_with(&format!(":{port}/#token={}", daemon.token)), "{url}");
    }
    // The connection that flipped the switch keeps working; new loopback connections too.
    client.call(None, "hosts.list", json!({})).await.unwrap();
    let mut again = Client::connect(&daemon).await;
    again.call(None, "hosts.list", json!({})).await.unwrap();

    if let Some(ip) = lan_ip() {
        let lan = SocketAddr::new(ip, port);
        let host = lan.to_string();
        let (status, _) = tokio::task::spawn_blocking(move || http_get(lan, "/api/health", &host)).await.unwrap();
        assert_eq!(status, 200);
        let url = format!("ws://{lan}/ws?token={}", daemon.token);
        let (ws, _) = tokio_tungstenite::connect_async(url).await.unwrap();
        let mut remote = Client { ws, next: 1, events: Vec::new() };
        let info = remote.call(None, "system.network", json!(null)).await.unwrap();
        assert_eq!(info["connection"], json!("network"));
        assert_eq!(info["links"][0]["host"], json!(ip.to_string()), "the address in use comes first");
        assert_eq!(info["links"][0]["proven"], json!(true));
        // An HTTP keep-alive connection over the LAN address, opened before the switch.
        let mut keep_alive = std::net::TcpStream::connect(lan).unwrap();
        keep_alive.set_read_timeout(Some(STEP)).unwrap();
        let request = format!("GET /api/health HTTP/1.1\r\nHost: {lan}\r\n\r\n");
        keep_alive.write_all(request.as_bytes()).unwrap();
        let mut buf = [0u8; 4096];
        let n = keep_alive.read(&mut buf).unwrap();
        assert!(String::from_utf8_lossy(&buf[..n]).starts_with("HTTP/1.1 200"));
        let err = remote.call(None, "system.network", json!({ "allowNetwork": false })).await.unwrap_err();
        assert_eq!(err["code"], json!("conflict"));
        let info = remote.call(None, "system.network", json!({ "allowNetwork": false, "force": true })).await.unwrap();
        assert_eq!(info["allowNetwork"], json!(false));
        // The network client is closed; the network address refuses connections.
        let closed = tokio::time::timeout(STEP, async {
            loop {
                match remote.ws.next().await {
                    None | Some(Err(_)) | Some(Ok(Message::Close(_))) => return,
                    Some(Ok(_)) => {}
                }
            }
        });
        closed.await.expect("network client not closed");
        assert!(std::net::TcpStream::connect(lan).is_err());
        // The keep-alive connection gets no more answers and is closed.
        keep_alive.write_all(request.as_bytes()).unwrap();
        let mut rest = String::new();
        keep_alive.read_to_string(&mut rest).unwrap();
        assert!(rest.starts_with("HTTP/1.1 503"), "{rest}");
    } else {
        client.call(None, "system.network", json!({ "allowNetwork": false })).await.unwrap();
    }
    assert_eq!(daemon.local_addr(), format!("127.0.0.1:{port}").parse().unwrap());
    assert_eq!(config_listen(&home), format!("127.0.0.1:{port}"));
    client.call(None, "hosts.list", json!({})).await.unwrap();
    daemon.shutdown().await;

    // `--listen` wins over config.toml and cannot be changed from the UI.
    let forced = TempHome::new("net-cli");
    let daemon = start(&forced, "127.0.0.1:0").await;
    let mut client = Client::connect(&daemon).await;
    let info = client.call(None, "system.network", json!(null)).await.unwrap();
    assert_eq!(info["overridden"], json!("commandLine"));
    assert_eq!(info["bound"], json!(daemon.local_addr().to_string()));
    let err = client.call(None, "system.network", json!({ "allowNetwork": true })).await.unwrap_err();
    assert_eq!(err["code"], json!("conflict"));
    assert!(daemon.local_addr().ip().is_loopback());
    daemon.shutdown().await;
}
