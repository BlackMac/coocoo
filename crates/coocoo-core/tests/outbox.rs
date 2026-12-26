//! Messages accepted for an agent arrive, once and in order, also when omp drops one after
//! acknowledging it or the process ends while messages wait. A scripted omp stands in for the
//! real one and does what the real one was seen to do.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use coocoo_core::{Daemon, DaemonOptions, ListenOverride};
use coocoo_proto::{Paths, util};
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;

const STEP: Duration = Duration::from_secs(20);

/// An omp that writes every message the agent reads into its session file, and does what the
/// first word of a message says:
/// - `DROP`: acknowledges it, prepares the turn for a while and drops it, once.
/// - `NEVER`: the same every time. `FAIL`: the prompt ends with an error.
/// - `HOLD`: a turn that lasts until the file `go` exists; prompts are queued meanwhile, `abort`
///   ends it and keeps the queue, `die` makes the process exit.
/// - `SECRET`: reads the message, but dies before it says so.
const OMP: &str = r#"#!/usr/bin/env python3
import json, os, queue as q, sys, threading, time
if "--mode" not in sys.argv:
    sys.exit(1)
lines = q.Queue()
def pump():
    for line in sys.stdin:
        lines.put(json.loads(line))
    os._exit(0)
threading.Thread(target=pump, daemon=True).start()
session = sys.argv[sys.argv.index("--resume") + 1] if "--resume" in sys.argv else os.path.abspath("session.jsonl")
open(session, "a").close()
def send(frame):
    sys.stdout.write(json.dumps(frame) + "\n")
    sys.stdout.flush()
send({"type": "ready"})
queue, held = [], False
def handle(msg):
    global held
    kind, data = msg.get("type"), {}
    if kind == "set_host_tools":
        data = {"toolNames": [t["name"] for t in msg.get("tools", [])]}
    if kind == "get_state":
        data = {"sessionId": "s", "sessionFile": session}
    if kind == "prompt":
        queue.append(msg)
        held = False
    if kind == "remove_queued_message":
        found = [m for m in queue if m["message"] == msg["message"]]
        for m in found:
            queue.remove(m)
            over(m, "aborted", False)
        data = {"removed": bool(found)}
    send({"type": "response", "id": msg.get("id"), "command": kind, "success": True, "data": data})
    return kind
def poll(wait):
    try:
        return handle(lines.get(timeout=wait))
    except q.Empty:
        return None
def over(msg, status, settled=True, error=None):
    send(dict({"type": "prompt_result", "id": msg["id"], "agentInvoked": True, "status": status, "sessionSettled": settled}, **({"error": {"message": error, "retryable": False}} if error else {})))
def once(name):
    if os.path.exists(name):
        return False
    open(name, "w").close()
    return True
while True:
    while not queue or held:
        poll(None)
    msg = queue.pop(0)
    text = msg["message"]
    word = text.split()[0]
    if word in ("DROP", "NEVER", "FAIL") and (word != "DROP" or once("dropped")):
        send({"type": "auto_compaction_start", "reason": "idle", "action": "shake"})
        end = time.time() + 0.4
        while time.time() < end:
            poll(0.02)
        over(msg, "error" if word == "FAIL" else "aborted", not queue, "no key" if word == "FAIL" else None)
        continue
    user = {"role": "user", "content": [{"type": "text", "text": text}], "timestamp": int(time.time() * 1000)}
    send({"type": "agent_start"})
    open(session, "a").write(json.dumps({"type": "message", "message": user}) + "\n")
    if word == "SECRET" and once("died"):
        os._exit(3)
    send({"type": "message_end", "message": user, "messageId": "u"})
    status = "completed"
    while word == "HOLD" and not os.path.exists("go"):
        if os.path.exists("die"):
            os.remove("die")
            os._exit(3)
        if poll(0.02) == "abort":
            status, held = "aborted", True
            break
    final = {"role": "assistant", "content": [{"type": "text", "text": "read " + text}]}
    send({"type": "message_end", "message": final, "messageId": "a"})
    send({"type": "agent_end", "messages": [user, final]})
    over(msg, status, held or not queue)
"#;

struct Home(PathBuf);

impl Home {
    fn new(tag: &str) -> Home {
        let dir = std::env::temp_dir().join(format!("coocoo-outbox-{tag}-{}", util::new_id()));
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::create_dir_all(dir.join("work")).unwrap();
        let omp = dir.join("omp");
        std::fs::write(&omp, OMP).unwrap();
        std::fs::set_permissions(&omp, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
        let config = format!("name = {tag:?}\n[browser]\nchromePath = \"/nonexistent/chrome\"\n[agents]\nompPath = {omp:?}\n");
        std::fs::write(dir.join("config/config.toml"), config).unwrap();
        Home(dir)
    }

    async fn start(&self) -> Arc<Daemon> {
        let listen = ListenOverride::CommandLine("127.0.0.1:0".parse().unwrap());
        Daemon::start(DaemonOptions { paths: Paths::under(self.0.clone()), listen: Some(listen) }).await.unwrap()
    }

    fn touch(&self, name: &str) {
        std::fs::write(self.0.join("work").join(name), "").unwrap();
    }

    /// The messages the agent read.
    fn read(&self) -> Vec<String> {
        let session = std::fs::read_to_string(self.0.join("work/session.jsonl")).unwrap_or_default();
        session.lines().map(|l| serde_json::from_str::<Value>(l).unwrap()["message"]["content"][0]["text"].as_str().unwrap().to_owned()).collect()
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Client {
    ws: tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<TcpStream>>,
    next: u64,
}

impl Client {
    async fn connect(daemon: &Daemon) -> Client {
        Client { ws: tokio_tungstenite::connect_async(format!("{}?token={}", daemon.ws_url(), daemon.token)).await.unwrap().0, next: 0 }
    }

    /// Send all `calls` at once; their results in the same order.
    async fn all(&mut self, calls: Vec<(&str, Value)>) -> Vec<Result<Value, Value>> {
        let first = self.next + 1;
        for (method, params) in &calls {
            self.next += 1;
            self.ws.feed(Message::Text(json!({ "id": self.next, "method": method, "params": params }).to_string().into())).await.unwrap();
        }
        self.ws.flush().await.unwrap();
        let mut results: Vec<Option<Result<Value, Value>>> = vec![None; calls.len()];
        let wait = async {
            while results.iter().any(Option::is_none) {
                let Message::Text(text) = self.ws.next().await.expect("socket closed").unwrap() else { continue };
                let got: Value = serde_json::from_str(text.as_str()).unwrap();
                if let Some(at) = got["id"].as_u64().and_then(|id| id.checked_sub(first)) {
                    results[at as usize] = Some(match got.get("error") {
                        Some(err) => Err(err.clone()),
                        None => Ok(got["result"].clone()),
                    });
                }
            }
        };
        tokio::time::timeout(STEP, wait).await.expect("no answer");
        results.into_iter().flatten().collect()
    }

    async fn ok(&mut self, method: &str, params: Value) -> Value {
        self.all(vec![(method, params)]).await.remove(0).unwrap_or_else(|e| panic!("{method}: {e}"))
    }

    /// Send `messages` at once, all of which have to be accepted.
    async fn send(&mut self, agent: &str, messages: &[&str]) -> Vec<Value> {
        let calls = messages.iter().map(|m| ("agents.prompt", json!({ "id": agent, "message": m }))).collect();
        self.all(calls).await.into_iter().map(|r| r.unwrap()).collect()
    }

    async fn agent(&mut self, home: &Home, prompt: Option<&str>) -> String {
        let agent = self.ok("agents.create", json!({ "cwd": home.0.join("work"), "title": "t", "prompt": prompt })).await;
        agent["id"].as_str().unwrap().to_owned()
    }

    async fn until(&mut self, agent: &str, what: &str, done: impl Fn(&Value) -> bool) -> Value {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let got = self.ok("agents.get", json!({ "id": agent })).await;
            if done(&got) {
                return got;
            }
            assert!(tokio::time::Instant::now() < deadline, "not {what}: {got}");
            tokio::time::sleep(Duration::from_millis(30)).await;
        }
    }

    async fn status(&mut self, agent: &str, status: &str) -> Value {
        self.until(agent, status, |a| a["summary"]["status"] == status).await
    }

    /// Until the agent read `n` messages in all and is idle.
    async fn read(&mut self, home: &Home, agent: &str, n: usize) -> Vec<String> {
        self.until(agent, &format!("done with {n} messages"), |a| home.read().len() >= n && a["summary"]["status"] == "idle").await;
        // Nothing comes twice.
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.status(agent, "idle").await;
        home.read()
    }

    async fn chat(&mut self, agent: &str, kind: &str) -> Vec<String> {
        let page = self.ok("agents.timeline", json!({ "id": agent })).await;
        page["items"].as_array().unwrap().iter().filter(|i| i["kind"] == kind).map(|i| i["text"].as_str().unwrap_or_default().to_owned()).collect()
    }
}

/// An agent that has read `hello` and hibernates, as the one of the report.
async fn sleeper(home: &Home) -> (Arc<Daemon>, Client, String) {
    let daemon = home.start().await;
    let mut ui = Client::connect(&daemon).await;
    let id = ui.agent(home, Some("hello")).await;
    ui.read(home, &id, 1).await;
    ui.ok("agents.hibernate", json!({ "id": id })).await;
    (daemon, ui, id)
}

fn outbox(home: &Home, agent: &str) -> bool {
    home.0.join("data/agents").join(agent).join("outbox.json").exists()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_dropped_while_the_context_is_compacted_arrives_before_the_next_ones() {
    let home = Home::new("drop");
    let (daemon, mut ui, id) = sleeper(&home).await;
    let answers = ui.send(&id, &["DROP 1", "2", "3"]).await;
    assert_eq!((answers[0].get("queued"), &answers[1]["queued"]), (None, &json!(true)));
    let expected = ["hello", "DROP 1", "2", "3"];
    assert_eq!(ui.read(&home, &id, 4).await, expected);
    assert_eq!(ui.chat(&id, "user").await, expected);
    assert!(ui.chat(&id, "error").await.is_empty());
    assert!(!outbox(&home, &id), "nothing is on its way any more");
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn messages_sent_at_once_keep_their_order() {
    let home = Home::new("order");
    let (daemon, mut ui, id) = sleeper(&home).await;
    let texts: Vec<String> = (0..40).map(|i| format!("m{i}")).collect();
    ui.send(&id, &texts.iter().map(String::as_str).collect::<Vec<_>>()).await;
    assert_eq!(ui.read(&home, &id, 41).await[1..], texts);
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_that_cannot_be_delivered_ends_as_an_error() {
    let home = Home::new("never");
    let (daemon, mut ui, id) = sleeper(&home).await;
    ui.send(&id, &["NEVER 1", "2"]).await;
    assert_eq!(ui.read(&home, &id, 2).await, ["hello", "2"]);
    let errors = ui.chat(&id, "error").await;
    assert!(errors.len() == 1 && errors[0].starts_with("Message not delivered: omp dropped it twice") && errors[0].ends_with("NEVER 1"), "{errors:?}");

    ui.send(&id, &["FAIL 1"]).await;
    let failed = ui.status(&id, "error").await;
    assert!(failed["summary"]["error"].as_str().unwrap().contains("no key"), "{failed}");
    assert!(ui.chat(&id, "error").await.iter().any(|e| e.starts_with("Message not delivered: no key") && e.ends_with("FAIL 1")));
    // A long one: its end is where the answers are.
    let long = format!("FAIL {} the end", "x".repeat(9_000));
    ui.send(&id, &[&long]).await;
    ui.until(&id, "the long one", |a| a["summary"]["status"] == "error").await;
    let mut shown = String::new();
    for _ in 0..100 {
        if let Some(e) = ui.chat(&id, "error").await.into_iter().find(|e| e.contains("The whole message is in `")) {
            shown = e;
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let path = shown.rsplit('`').nth(1).unwrap_or_default().to_owned();
    assert_eq!(std::fs::read_to_string(path).unwrap(), long);
    assert!(!outbox(&home, &id));
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_messages_survive_a_crash_of_omp() {
    let home = Home::new("crash");
    let (daemon, mut ui, id) = sleeper(&home).await;
    ui.send(&id, &["HOLD 1", "2", "3"]).await;
    ui.ok("agents.prompt", json!({ "id": id, "message": "4", "mode": "aside" })).await;
    home.touch("die");
    assert_eq!(ui.read(&home, &id, 5).await, ["hello", "HOLD 1", "2", "3", "4"], "what was read is not sent again");
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_message_read_right_before_the_crash_is_not_sent_again() {
    let home = Home::new("read");
    let (daemon, mut ui, id) = sleeper(&home).await;
    ui.send(&id, &["SECRET 1"]).await;
    while ui.chat(&id, "error").await.is_empty() {
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    ui.send(&id, &["2"]).await;
    assert_eq!(ui.read(&home, &id, 3).await, ["hello", "SECRET 1", "2"]);
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn queued_messages_survive_a_restart_of_the_daemon() {
    let home = Home::new("restart");
    let (daemon, mut ui, id) = sleeper(&home).await;
    ui.send(&id, &["HOLD 1", "2", "3"]).await;
    ui.until(&id, "in the turn", |_| home.read().len() == 2).await;
    daemon.shutdown().await;
    let daemon = home.start().await;
    let mut ui = Client::connect(&daemon).await;
    assert_eq!(ui.read(&home, &id, 4).await, ["hello", "HOLD 1", "2", "3"]);
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hibernated_agent_keeps_unread_messages_for_its_next_one() {
    let home = Home::new("hibernate");
    let (daemon, mut ui, id) = sleeper(&home).await;
    ui.send(&id, &["HOLD 1", "2", "3"]).await;
    ui.until(&id, "in the turn", |_| home.read().len() == 2).await;
    ui.ok("agents.hibernate", json!({ "id": id })).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let asleep = ui.status(&id, "hibernated").await;
    assert_eq!(asleep["queuedFollowUp"], json!(["2", "3"]));
    assert!(outbox(&home, &id), "kept on disk");
    let removed = ui.ok("agents.removeQueued", json!({ "id": id, "queue": "followUp", "message": "2" })).await;
    assert_eq!(removed["removed"], true);
    ui.send(&id, &["4"]).await;
    assert_eq!(ui.read(&home, &id, 4).await, ["hello", "HOLD 1", "3", "4"]);
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn stopping_and_withdrawing_send_nothing_again() {
    let home = Home::new("stop");
    let (daemon, mut ui, id) = sleeper(&home).await;
    // Stopped before the agent read it.
    ui.send(&id, &["DROP 1"]).await;
    ui.ok("agents.abort", json!({ "id": id })).await;
    ui.status(&id, "idle").await;
    let errors = ui.chat(&id, "error").await;
    assert!(errors.len() == 1 && errors[0].contains("stopped before it read it") && errors[0].ends_with("DROP 1"), "{errors:?}");
    assert_eq!(home.read(), ["hello"]);

    // Taken back from omp's queue.
    ui.send(&id, &["HOLD 2", "3"]).await;
    ui.until(&id, "in the turn", |_| home.read().len() == 2).await;
    assert_eq!(ui.ok("agents.removeQueued", json!({ "id": id, "queue": "followUp", "message": "3" })).await["removed"], true);
    // Left in omp's queue by the user's stop.
    ui.send(&id, &["4"]).await;
    ui.ok("agents.abort", json!({ "id": id })).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(home.read(), ["hello", "HOLD 2"]);
    ui.send(&id, &["5"]).await;
    assert_eq!(ui.read(&home, &id, 4).await, ["hello", "HOLD 2", "4", "5"]);
    daemon.shutdown().await;
}
