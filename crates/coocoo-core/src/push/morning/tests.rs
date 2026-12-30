use ece::crypto::EcKeyComponents;
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::Message;

use super::*;
use crate::{Daemon, DaemonOptions, ListenOverride};

/// 2027-01-05 08:00 in Berlin.
const EIGHT: i64 = 1_799_132_400_000;
const HOUR: i64 = 3_600_000;
const DAY: i64 = 24 * HOUR;

/// A push service, at least as strict about the `Topic` as Apple's, and the device behind it: what arrived,
/// decrypted, with its `topic`.
struct Phone {
    url: String,
    keys: PushKeys,
    got: Arc<Mutex<Vec<Value>>>,
    /// What it answers.
    status: Arc<Mutex<u16>>,
}

impl Phone {
    async fn new() -> Phone {
        crate::ece_backend::install();
        let (pair, auth) = ece::generate_keypair_and_auth_secret().unwrap();
        let (public, private) = (pair.pub_as_raw().unwrap(), pair.raw_components().unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/push", listener.local_addr().unwrap());
        let (got, status) = (Arc::new(Mutex::new(Vec::new())), Arc::new(Mutex::new(201)));
        let (seen, answer) = (got.clone(), status.clone());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let (private, seen, answer) = (private.clone(), seen.clone(), answer.clone());
                tokio::spawn(async move { while let Some(()) = Self::serve(&mut socket, &private, &auth, &seen, &answer).await {} });
            }
        });
        Phone { url, keys: PushKeys { p256dh: B64.encode(public), auth: B64.encode(auth) }, got, status }
    }

    async fn serve(socket: &mut tokio::net::TcpStream, private: &EcKeyComponents, auth: &[u8], seen: &Mutex<Vec<Value>>, answer: &Mutex<u16>) -> Option<()> {
        let mut data = Vec::new();
        let (head, len, topic) = loop {
            let mut buf = [0u8; 4096];
            let n = socket.read(&mut buf).await.ok().filter(|n| *n > 0)?;
            data.extend_from_slice(&buf[..n]);
            if let Some(end) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                let lines = String::from_utf8_lossy(&data[..end]).into_owned();
                let header = |name: &str| lines.lines().filter_map(|l| l.split_once(':')).find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_owned());
                let len: usize = header("content-length")?.parse().ok()?;
                if data.len() >= end + 4 + len {
                    break (end + 4, len, header("topic")?);
                }
            }
        };
        let status = if topic.len() <= 32 && B64.decode(&topic).is_ok() { *answer.lock() } else { 400 };
        if status < 300 {
            let text = ece::decrypt(private, auth, &data[head..head + len]).unwrap();
            let mut message: Value = serde_json::from_slice(&text).unwrap();
            message["topic"] = topic.into();
            seen.lock().push(message);
        }
        socket.write_all(format!("HTTP/1.1 {status} X\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.ok()
    }

    fn take(&self) -> Vec<Value> {
        std::mem::take(&mut self.got.lock())
    }

    /// Text of the only message that arrived.
    fn one(&self) -> String {
        let got = self.take();
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!((&got[0]["tag"], &got[0]["hash"], &got[0]["always"]), (&json!("morning"), &json!("#/"), &json!(true)));
        got[0]["body"].as_str().unwrap().to_owned()
    }

    /// Registered with `host` since the evening before [`EIGHT`].
    fn on(&self, host: &Host, key: Option<&str>, prefs: PushPrefs) {
        let sub = PushSubscription {
            endpoint: self.url.clone(),
            keys: self.keys.clone(),
            device_key: key.map(str::to_owned),
            day: Some("2027-01-04".to_owned()),
            prefs: PushPrefs { time_zone: Some("Europe/Berlin".to_owned()), ..prefs },
            ..PushSubscription::new("phone", EIGHT - DAY)
        };
        let mut subs = host.push().subscriptions.lock();
        subs.push(sub);
        host.push().save(&subs);
    }
}

struct Host {
    daemon: Arc<Daemon>,
    dir: PathBuf,
}

impl Host {
    /// With the agents (`id`, `status`, `unread`) and entries of “Needs you”.
    async fn new(name: &str, agents: &[(&str, &str, bool)], needs: Value) -> Host {
        let dir = std::env::temp_dir().join(format!("coocoo-morning-{}", coocoo_proto::util::new_id()));
        std::fs::create_dir_all(dir.join("config")).unwrap();
        std::fs::write(dir.join("config/config.toml"), format!("hostId = \"{name}\"\nname = \"{name}\"\n")).unwrap();
        let data = Paths::under(dir.clone()).data_dir;
        for (id, status, unread) in agents {
            let meta = json!({ "summary": {
                "id": id, "hostId": name, "title": format!("Agent {id}"), "cwd": "/tmp", "status": status, "createdAt": 1,
                "lastActivityAt": 1, "unread": unread, "pendingRequests": 0,
                "error": (*status == "error").then_some("the login failed"),
            } });
            write_json_atomic(&data.join("agents").join(id).join("meta.json"), &meta).unwrap();
        }
        let entry = |n: &Value| {
            let mut entry = json!({
                "id": n["title"], "hostId": name, "kind": "todo", "reason": "Because.", "createdAt": 1, "updatedAt": 1,
                "author": { "id": "x", "title": format!("Agent of {}", n["title"].as_str().unwrap()) },
            });
            entry.as_object_mut().unwrap().extend(n.as_object().unwrap().clone());
            entry
        };
        let entries: Vec<Value> = needs.as_array().unwrap().iter().map(entry).collect();
        write_json_atomic(&data.join("needs.json"), &json!({ "entries": entries, "later": {} })).unwrap();
        Host { daemon: Self::start(&dir).await, dir }
    }

    async fn start(dir: &Path) -> Arc<Daemon> {
        let listen = Some(ListenOverride::CommandLine("127.0.0.1:0".parse().unwrap()));
        Daemon::start(DaemonOptions { paths: Paths::under(dir.to_path_buf()), listen }).await.unwrap()
    }

    async fn restart(&mut self) {
        self.daemon.shutdown().await;
        self.daemon = Self::start(&self.dir).await;
    }

    fn push(&self) -> &Arc<Push> {
        &self.daemon.app.push
    }

    async fn link(&self, url: String, token: &str) {
        let p = json!({ "kind": "direct", "url": url, "token": token });
        let app = &self.daemon.app;
        app.call(&app.detached_caller(), None, "hosts.add", p).await.map_err(|e| e.message).unwrap();
    }

    async fn link_to(&self, other: &Host) {
        self.link(other.daemon.ws_url(), &other.daemon.token).await;
        // Its side hears of the link a moment later.
        for _ in 0..100 {
            if other.daemon.app.linked_from.lock().values().any(|h| *h == self.daemon.host_id) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the link was not noticed");
    }

    /// `other`, which it is linked to, goes down.
    async fn loses(&self, other: &Host) {
        other.daemon.shutdown().await;
        for _ in 0..250 {
            if !self.daemon.app.peer(&other.daemon.host_id).unwrap().info().online {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("the link is still there");
    }

    async fn at(&self, now: i64) {
        self.push().mornings(&self.daemon.app, now).await;
    }

    async fn poll(&self, client: &str, more: Value, now: i64) -> Value {
        let mut p = json!({ "clientId": client });
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        self.push().poll(&self.daemon.app, serde_json::from_value(p).unwrap(), now).await.unwrap()
    }

    fn event(&self, name: &str, data: Value) {
        let from = Source { host: &self.daemon.host_id, link: None, covers: &|_| false };
        self.push().on_event_data(from, name, &data, |id| format!("Agent {id}"));
    }

    fn finishes(&self, id: &str) {
        self.event("agent.updated", json!({ "id": id, "status": "running", "unread": false, "pendingRequests": 0 }));
        self.event("agent.updated", json!({ "id": id, "title": format!("Agent {id}"), "status": "idle", "unread": true, "pendingRequests": 0 }));
    }

    async fn stop(self) {
        self.daemon.shutdown().await;
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

async fn wait_for(phone: &Phone, n: usize) {
    for _ in 0..500 {
        if phone.got.lock().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// What arrives at once, `n` messages and no more: title, text and route, sorted.
async fn arrive(phone: &Phone, n: usize) -> Vec<[String; 3]> {
    wait_for(phone, n).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    let mut got: Vec<[String; 3]> = phone.take().iter().map(|p| ["title", "body", "hash"].map(|k| p[k].as_str().unwrap().to_owned())).collect();
    got.sort();
    got
}

/// The way to a host, which can be cut.
struct Way {
    url: String,
    to: Arc<Mutex<Option<std::net::SocketAddr>>>,
    cut: tokio::sync::watch::Sender<()>,
}

impl Way {
    async fn to(host: &Host) -> Way {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("ws://{}/ws", listener.local_addr().unwrap());
        let to = Arc::new(Mutex::new(Some(host.daemon.local_addr())));
        let cut = tokio::sync::watch::Sender::new(());
        let (target, cuts) = (to.clone(), cut.clone());
        tokio::spawn(async move {
            while let Ok((mut near, _)) = listener.accept().await {
                let mut cut = cuts.subscribe();
                let Some(addr) = *target.lock() else { continue };
                tokio::spawn(async move {
                    let mut far = tokio::net::TcpStream::connect(addr).await.unwrap();
                    tokio::select! {
                        _ = tokio::io::copy_bidirectional(&mut near, &mut far) => {}
                        _ = cut.changed() => {}
                    }
                });
            }
        });
        Way { url, to, cut }
    }
}

/// Titles of what arrives at once, `n` messages and no more, sorted.
async fn at_once(phone: &Phone, n: usize) -> Vec<String> {
    arrive(phone, n).await.into_iter().map(|[title, ..]| title).collect()
}

fn everything(host: &Host) {
    host.event("agent.updated", json!({ "id": "e", "status": "running", "unread": false, "pendingRequests": 0 }));
    host.event("agent.request", json!({ "id": "r", "agentId": "a" }));
    host.event("needs.updated", json!({ "need": { "id": "u", "projectName": "P" }, "alert": true }));
    host.event("agent.updated", json!({ "id": "e", "title": "E", "status": "error", "unread": true, "pendingRequests": 0 }));
    host.event("needs.updated", json!({ "need": { "id": "d", "projectName": "P" } }));
    host.finishes("f");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn urgent_things_at_once_the_rest_in_the_morning() {
    let needs = json!([
        { "title": "decide", "kind": "decision", "options": ["A", "B"], "recommended": 0, "author": { "id": "read", "title": "Agent read" } },
        { "title": "do" },
        { "title": "overdue", "due": "2027-01-02" },
        { "title": "due", "due": "2027-01-05" },
        { "title": "next week", "due": "2027-01-12" },
        { "title": "back at eight", "snoozedUntil": EIGHT },
        { "title": "put off", "snoozedUntil": EIGHT + DAY },
        { "title": "fire", "urgent": "It burns." },
    ]);
    let host = Host::new("one", &[("f", "hibernated", true), ("e", "error", true), ("read", "hibernated", false), ("gone", "stopped", true)], needs).await;
    let phone = Phone::new().await;
    phone.on(&host, None, PushPrefs::default());
    everything(&host);
    assert_eq!(at_once(&phone, 3).await, ["Agent failed", "Agent needs you", "Urgent: needs you now"]);

    host.at(EIGHT - 60_000).await;
    assert!(phone.take().is_empty(), "not before its time");
    host.at(EIGHT).await;
    let got = phone.got.lock()[0].clone();
    assert_eq!(got["title"], "8 things for you today");
    assert_eq!(phone.one(), "1 urgent, 1 agent waits for you, 2 due, 1 decision, 2 to-dos, 1 finished turn\n“Agent of fire”, “Agent e”");
    host.at(EIGHT + HOUR).await;
    // The clock was wrong and is set back.
    host.at(EIGHT - HOUR).await;
    host.at(EIGHT + 60_000).await;
    assert!(phone.take().is_empty(), "once a day");
    host.at(EIGHT + DAY).await;
    assert!(phone.one().contains("3 to-dos"), "what was put off is back the day after");
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn what_a_device_does_not_want_and_no_names() {
    let host = Host::new("one", &[("f", "hibernated", true)], json!([{ "title": "do" }])).await;
    let (quiet, private) = (Phone::new().await, Phone::new().await);
    quiet.on(&host, None, PushPrefs { finished: false, ..PushPrefs::default() });
    private.on(&host, None, PushPrefs { agent_names: false, ..PushPrefs::default() });
    host.at(EIGHT).await;
    assert_eq!(quiet.one(), "1 to-do\n“Agent of do”");
    assert_eq!(private.one(), "1 to-do, 1 finished turn");
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nothing_open_no_message() {
    let host = Host::new("one", &[("a", "hibernated", false)], json!([{ "title": "later", "due": "2027-02-01" }])).await;
    let phone = Phone::new().await;
    phone.on(&host, None, PushPrefs::default());
    host.at(EIGHT).await;
    assert!(phone.take().is_empty());
    assert_eq!(host.push().subscriptions.lock()[0].day.as_deref(), Some("2027-01-05"), "settled for the day");
    host.stop().await;
}

/// Switched off, or with a time that is none: everything at once, as before. What was held back
/// until then still comes the next morning.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_morning_message_everything_comes_at_once() {
    let host = Host::new("one", &[("f", "hibernated", true)], json!([])).await;
    for prefs in [PushPrefs { at_once: true, ..PushPrefs::default() }, PushPrefs { morning_at: String::new(), ..PushPrefs::default() }] {
        let phone = Phone::new().await;
        phone.on(&host, None, prefs);
        everything(&host);
        assert_eq!(at_once(&phone, 4).await, ["Agent failed", "Agent needs you", "Ready for review", "Urgent: needs you now"]);
        host.at(EIGHT).await;
        assert!(phone.take().is_empty());
        host.push().subscriptions.lock().clear();
    }

    let phone = Phone::new().await;
    phone.on(&host, None, PushPrefs::default());
    host.finishes("f");
    let p = json!({ "clientId": "phone", "prefs": { "atOnce": true } });
    host.push().dispatch(&host.daemon.app, "push.setPrefs", p).await.unwrap();
    assert!(at_once(&phone, 0).await.is_empty());
    host.at(EIGHT).await;
    assert_eq!(phone.one(), "1 finished turn\n“Agent f”");
    host.at(EIGHT + DAY).await;
    assert!(phone.take().is_empty(), "that was the last one");
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_restart_neither_loses_nor_repeats_the_message() {
    let mut host = Host::new("one", &[("f", "hibernated", true)], json!([])).await;
    let phone = Phone::new().await;
    phone.on(&host, None, PushPrefs::default());
    // Down at eight.
    host.restart().await;
    host.at(EIGHT + 3 * HOUR).await;
    assert_eq!(phone.one(), "1 finished turn\n“Agent f”");
    host.restart().await;
    host.at(EIGHT + 4 * HOUR).await;
    assert!(phone.take().is_empty());
    // The push service is away: again a little later.
    *phone.status.lock() = 503;
    host.at(EIGHT + DAY).await;
    *phone.status.lock() = 201;
    host.at(EIGHT + DAY + 60_000).await;
    assert!(phone.take().is_empty());
    host.at(EIGHT + DAY + RETRY_MS).await;
    phone.one();
    host.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn each_device_at_its_own_time() {
    let host = Host::new("one", &[("f", "hibernated", true)], json!([])).await;
    let (berlin, tokyo) = (Phone::new().await, Phone::new().await);
    berlin.on(&host, None, PushPrefs { morning_at: "09:30".into(), ..PushPrefs::default() });
    tokyo.on(&host, None, PushPrefs::default());
    host.push().subscriptions.lock()[1].prefs.time_zone = Some("Asia/Tokyo".into());
    host.at(EIGHT - 8 * HOUR).await;
    assert_eq!((berlin.take().len(), tokyo.take().len()), (0, 1), "08:00 in Tokyo");
    host.at(EIGHT + HOUR).await;
    host.at(EIGHT + HOUR + HOUR / 2).await;
    assert_eq!((berlin.take().len(), tokyo.take().len()), (1, 0));
    host.stop().await;
}

/// Two hosts, whoever is linked to whom: one message with both to a device that is registered
/// with both, also when only one can be recognized to see the other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_message_over_two_linked_hosts() {
    let pr = "https://github.com/o/r/pull/1";
    for both_ways in [false, true] {
        let a = Host::new("aa", &[("f", "hibernated", true)], json!([{ "title": "merge", "pr": pr }])).await;
        let b = Host::new("bb", &[("g", "hibernated", true)], json!([{ "title": "merge too", "pr": pr }])).await;
        // Without the way back `bb` sees more, else the smaller id goes first.
        b.link_to(&a).await;
        if both_ways {
            a.link_to(&b).await;
        }
        let (first, second) = if both_ways { (&a, &b) } else { (&b, &a) };
        let phone = Phone::new().await;
        phone.on(&a, Some("key"), PushPrefs::default());
        phone.on(&b, Some("key"), PushPrefs::default());
        second.at(EIGHT).await;
        assert!(phone.take().is_empty(), "it gives way");
        first.at(EIGHT).await;
        assert!(phone.one().starts_with("1 to-do, 2 finished turns\n"));
        for now in [EIGHT + 60_000, EIGHT + GRACE_MS, EIGHT + HOUR] {
            a.at(now).await;
            b.at(now).await;
        }
        assert!(phone.take().is_empty(), "both ways: {both_ways}");

        // The host that goes first is down the next day: the other one sends after a while.
        first.daemon.shutdown().await;
        second.at(EIGHT + DAY).await;
        second.at(EIGHT + DAY + GRACE_MS).await;
        assert!(phone.one().contains("1 finished turn"));
        a.stop().await;
        b.stop().await;
    }
}

/// A device registered with one host also hears at once of the hosts that one is linked to, and
/// of each thing once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn at_once_from_linked_hosts() {
    let a = Host::new("aa", &[], json!([])).await;
    let b = Host::new("bb", &[("w", "hibernated", false)], json!([])).await;
    a.link_to(&b).await;
    let phone = Phone::new().await;
    phone.on(&a, Some("key"), PushPrefs::default());
    let emit = |host: &Host, name: &str, data: Value| host.daemon.app.emitter.emit(name, &data);
    let ask = json!({ "id": "r", "agentId": "w" });
    let turn = |id: &str, status: &str, unread: bool| json!({ "id": id, "title": format!("Agent {id}"), "status": status, "unread": unread, "pendingRequests": 0 });

    emit(&b, "agent.request", ask.clone());
    // The same question in a chat of the first host, and one in a chat there about a host it is
    // not linked to.
    emit(&a, "agent.request", json!({ "id": "c", "agentId": "x", "relay": { "agentId": "w", "requestId": "r", "hostId": "bb" } }));
    emit(&b, "agent.request", json!({ "id": "d", "agentId": "w", "relay": { "agentId": "x", "requestId": "s", "hostId": "zz" } }));
    emit(&b, "needs.updated", json!({ "need": { "id": "u", "projectName": "P" }, "alert": true }));
    // Told once, however often the agent changes until somebody reads it.
    for status in ["error", "error", "hibernated"] {
        emit(&b, "agent.updated", turn("e", status, true));
    }
    emit(&b, "agent.updated", turn("f", "idle", true));
    let expected = [
        ["Agent failed", "Agent e", "#/a/bb/e"],
        ["Agent needs you", "Agent w", "#/a/bb/w"],
        ["Agent needs you", "Agent w", "#/a/bb/w"],
        ["Urgent: needs you now", "P", "#/"],
    ];
    assert_eq!(arrive(&phone, 4).await, expected);
    assert!(a.push().subscriptions.lock()[0].held.contains("bb"), "the finished turn waits for the morning");

    // Read, and failed again.
    emit(&b, "agent.updated", turn("e", "running", false));
    emit(&b, "agent.updated", turn("e", "error", true));
    assert_eq!(at_once(&phone, 1).await, ["Agent failed"]);

    // Registered there as well: that host tells it what the device wants from it.
    phone.on(&b, Some("key"), PushPrefs { finished: false, ..PushPrefs::default() });
    emit(&b, "agent.request", ask);
    emit(&b, "agent.updated", turn("g", "error", true));
    assert_eq!(at_once(&phone, 2).await, ["Agent failed", "Agent needs you"]);
    a.stop().await;
    b.stop().await;
}

/// A phone that is registered with one host only; that one and another are linked to each other,
/// a third has an older Coocoo. Everything once: at once, and in the morning over all of them.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn one_registration_for_all_hosts() {
    let a = Host::new("aa", &[("f", "hibernated", true)], json!([])).await;
    let b = Host::new("bb", &[("g", "hibernated", true), ("e", "error", true)], json!([])).await;
    let way = Way::to(&b).await;
    a.link(way.url.clone(), &b.daemon.token).await;
    b.link_to(&a).await;
    let (old, tell) = older_host().await;
    a.link(old, "t").await;
    let phone = Phone::new().await;
    phone.on(&a, Some("key"), PushPrefs::default());
    let failed = json!({ "id": "e", "title": "Agent e", "status": "error", "unread": true, "pendingRequests": 0 });
    let finished = json!({ "id": "g", "title": "Agent g", "status": "idle", "unread": true, "pendingRequests": 0 });
    let from_b = |name: &str, data: &Value| b.daemon.app.emitter.emit(name, data);

    a.daemon.app.emitter.emit("needs.updated", &json!({ "need": { "id": "u", "projectName": "P" }, "alert": true }));
    from_b("agent.updated", &failed);
    from_b("agent.updated", &finished);
    tell.send(json!({ "event": "agent.request", "host": "old", "data": { "id": "r", "agentId": "y" } }).to_string()).unwrap();
    let expected = [["Agent failed", "Agent e", "#/a/bb/e"], ["Agent needs you", "Old two", "#/a/old/y"], ["Urgent: needs you now", "P", "#/"]];
    assert_eq!(arrive(&phone, 3).await, expected);

    let all = "2 agents wait for you, 3 finished turns\n“Agent e”, “Old two”\nOnly the agents of old (older Coocoo)";
    b.at(EIGHT).await;
    assert!(phone.take().is_empty(), "the phone is not registered there");
    a.at(EIGHT).await;
    assert_eq!(phone.one(), all);
    for now in [EIGHT + 60_000, EIGHT + GRACE_MS, EIGHT + HOUR] {
        a.at(now).await;
        b.at(now).await;
    }
    assert!(phone.take().is_empty());

    // The other host is away when the message is due, and back a minute later.
    let link = a.daemon.app.peer("bb").unwrap();
    let online = async |wanted: bool| {
        for _ in 0..1500 {
            if link.info().online == wanted {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("online is not {wanted}");
    };
    let addr = way.to.lock().take();
    way.cut.send(()).unwrap();
    online(false).await;
    a.at(EIGHT + DAY).await;
    assert!(phone.take().is_empty(), "it waits for the host");
    *way.to.lock() = addr;
    online(true).await;
    a.at(EIGHT + DAY + 60_000).await;
    assert_eq!(phone.one(), all);
    // What was told before is not told again; what is new is.
    from_b("agent.updated", &failed);
    from_b("needs.updated", &json!({ "need": { "id": "v", "projectName": "Q" }, "alert": true }));
    assert_eq!(arrive(&phone, 1).await, [["Urgent: needs you now", "Q", "#/"]]);
    for now in [EIGHT + DAY + GRACE_MS, EIGHT + DAY + HOUR] {
        a.at(now).await;
        b.at(now).await;
    }
    assert!(phone.take().is_empty());
    a.stop().await;
    b.stop().await;
}

/// The test message goes to the device that asks alone, also while it is looking, and says why it
/// did not go out.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_test_message() {
    let host = Host::new("one", &[], json!([])).await;
    let (phone, other) = (Phone::new().await, Phone::new().await);
    phone.on(&host, None, PushPrefs { needs_you: false, finished: false, ..PushPrefs::default() });
    other.on(&host, None, PushPrefs::default());
    let test = async || {
        let p = json!({ "endpoint": phone.url });
        host.push().dispatch(&host.daemon.app, "push.test", p).await.map_err(|e| (e.code, e.message))
    };
    host.push().dispatch(&host.daemon.app, "push.ack", json!({ "clientId": "phone", "visible": true })).await.unwrap();
    test().await.unwrap();
    let got = phone.take();
    assert_eq!((got.len(), &got[0]["title"], &got[0]["always"]), (1, &json!("Test message"), &json!(true)));

    *phone.status.lock() = 403;
    let (code, message) = test().await.unwrap_err();
    assert_eq!(code, "unavailable");
    assert!(message.starts_with("the push service refused the message: 403"), "{message}");
    // The push service forgot the device, and then the host does.
    *phone.status.lock() = 410;
    assert!(test().await.unwrap_err().1.contains("off and on again"));
    assert_eq!(test().await.unwrap_err().0, "not_found");
    assert!(phone.take().is_empty() && other.take().is_empty());
    host.stop().await;
}

/// Apple refused that an agent needs the user: without its colon, `needs_you:` and 12 characters
/// are 21, which is no base64url.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_push_service_takes_every_kind_of_message() {
    let host = Host::new("one", &[], json!([{ "title": "do" }])).await;
    let phone = Phone::new().await;
    phone.on(&host, None, PushPrefs { at_once: true, ..PushPrefs::default() });
    let (a, b) = ("18aa5d544885", "18aa5d544886");
    let quota = |provider: &str, low: bool, over: bool| host.event("quota.updated", json!({ "provider": provider, "until": now_ms() + HOUR, "agents": ["A"], "over": over, "low": low }));
    let need = json!({
        "id": a, "hostId": "one", "kind": "todo", "title": "T", "reason": "R", "createdAt": 1, "updatedAt": 1,
        "author": { "id": "x", "title": "X" }, "dueAt": now_ms() + 600_000,
    });
    for id in [a, b] {
        host.event("agent.request", json!({ "id": "r", "agentId": id }));
    }
    host.finishes(a);
    host.event("agent.updated", json!({ "id": b, "status": "error", "unread": true, "pendingRequests": 0 }));
    host.event("needs.updated", json!({ "need": need, "alert": true }));
    host.event("needs.updated", json!({ "need": need, "remind": true }));
    let long = "a-provider-with-a-name-that-is-longer-than-a-topic";
    for provider in ["anthropic", "openai-codex", long] {
        quota(provider, false, false);
        quota(provider, true, false);
    }
    host.push().dispatch(&host.daemon.app, "push.test", json!({ "endpoint": phone.url })).await.map_err(|e| e.message).unwrap();
    let want: BTreeSet<String> = [format!("needs_you:{a}"), format!("needs_you:{b}"), format!("finished:{a}"), format!("failed:{b}"), format!("urgent:{a}"), format!("due:{a}"), "test".into()]
        .into_iter()
        .chain(["anthropic", "openai-codex", long].iter().flat_map(|p| [format!("quota:{p}"), format!("quota:{p}:low")]))
        .collect();
    wait_for(&phone, want.len()).await;
    let mut got = phone.take();
    // The morning message goes only to devices that want one.
    host.push().subscriptions.lock()[0].prefs.at_once = false;
    host.at(EIGHT).await;
    got.extend(phone.take());
    let tags: BTreeSet<String> = got.iter().map(|m| m["tag"].as_str().unwrap().to_owned()).collect();
    assert_eq!(tags, want.into_iter().chain(["morning".to_owned()]).collect());
    let topics: BTreeSet<&str> = got.iter().map(|m| m["topic"].as_str().unwrap()).collect();
    assert_eq!(topics.len(), tags.len(), "one for each tag: {got:?}");

    // The next message with the same tag replaces the one that waits.
    host.event("agent.request", json!({ "id": "r2", "agentId": a }));
    wait_for(&phone, 1).await;
    let again = phone.take().remove(0);
    let first = got.iter().find(|m| m["tag"] == again["tag"]).unwrap();
    assert_eq!(first["topic"], again["topic"]);
    host.stop().await;
}

/// Another device, or the same one that cannot be recognized, gets the message of each host.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_doubt_two_messages() {
    let a = Host::new("aa", &[("f", "hibernated", true)], json!([])).await;
    let b = Host::new("bb", &[("g", "hibernated", true)], json!([{ "title": "do" }])).await;
    a.link_to(&b).await;
    let (mine, other, picky) = (Phone::new().await, Phone::new().await, Phone::new().await);
    mine.on(&a, None, PushPrefs::default());
    other.on(&b, Some("other"), PushPrefs::default());
    // The message of `a` leaves out what this one wants from `b`.
    picky.on(&a, Some("picky"), PushPrefs { needs_you: false, ..PushPrefs::default() });
    picky.on(&b, Some("picky"), PushPrefs::default());
    a.at(EIGHT).await;
    b.at(EIGHT).await;
    b.at(EIGHT + GRACE_MS).await;
    assert!(mine.one().starts_with("1 to-do, 2 finished turns"));
    assert!(other.one().starts_with("1 to-do, 1 finished turn"));
    assert_eq!(picky.take().len(), 2);
    a.stop().await;
    b.stop().await;
}

/// A daemon of a version before `push.open`, with one agent that finished and one that waits. It
/// sends the events it is given.
async fn older_host() -> (String, tokio::sync::broadcast::Sender<String>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/ws", listener.local_addr().unwrap());
    let tell = tokio::sync::broadcast::Sender::new(8);
    let events = tell.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let mut events = events.subscribe();
            tokio::spawn(async move {
                let mut ws = tokio_tungstenite::accept_async(socket).await.unwrap();
                loop {
                    let text = tokio::select! {
                        Ok(event) = events.recv() => {
                            ws.send(Message::text(event)).await.unwrap();
                            continue;
                        }
                        message = ws.next() => match message {
                            Some(Ok(Message::Text(text))) => text,
                            Some(Ok(Message::Ping(_) | Message::Pong(_))) => continue,
                            _ => return,
                        },
                    };
                    let request: Value = serde_json::from_str(&text).unwrap();
                    let answer = match request["method"].as_str().unwrap() {
                        "system.hello" => json!({ "result": { "protocol": 1, "host": { "id": "old", "name": "old", "kind": "local", "online": true, "version": "0.26.0" }, "hosts": [] } }),
                        "system.subscribe" => json!({ "result": {} }),
                        "agents.list" => json!({ "result": [
                            { "id": "x", "title": "Old one", "status": "idle", "unread": true, "pendingRequests": 0, "lastActivityAt": 1 },
                            { "id": "y", "title": "Old two", "status": "waiting", "unread": false, "pendingRequests": 1, "lastActivityAt": 1 },
                        ] }),
                        "agents.get" => json!({ "result": { "summary": { "id": "y", "title": "Old two" } } }),
                        method => json!({ "error": { "code": "unknown_method", "message": method } }),
                    };
                    let mut answer = answer;
                    answer["id"] = request["id"].clone();
                    ws.send(Message::text(answer.to_string())).await.unwrap();
                }
            });
        }
    });
    (url, tell)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hosts_that_are_away_or_older_are_named() {
    let a = Host::new("aa", &[("f", "hibernated", true)], json!([])).await;
    let b = Host::new("bb", &[("g", "hibernated", true)], json!([])).await;
    a.link_to(&b).await;
    a.link(older_host().await.0, "t").await;
    a.loses(&b).await;
    let (phone, private) = (Phone::new().await, Phone::new().await);
    phone.on(&a, None, PushPrefs::default());
    private.on(&a, None, PushPrefs { agent_names: false, ..PushPrefs::default() });
    a.at(EIGHT).await;
    assert!(phone.take().is_empty(), "it may only be late: the link is just being made after a start");
    a.at(EIGHT + GRACE_MS).await;
    assert_eq!(phone.one(), "1 agent waits for you, 2 finished turns\n“Old two”, “Agent f”\nWithout bb (away)\nOnly the agents of old (older Coocoo)");
    assert_eq!(private.one(), "1 agent waits for you, 2 finished turns\nWithout 1 linked host (away)\nOnly the agents of 1 linked host (older Coocoo)");
    a.stop().await;
    b.stop().await;
}

/// The desktop app and tabs without Web Push show it themselves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_client_that_asks_gets_it_once() {
    let a = Host::new("aa", &[], json!([])).await;
    let b = Host::new("bb", &[("g", "hibernated", true)], json!([])).await;
    a.link_to(&b).await;
    let zone = json!({ "prefs": { "timeZone": "Europe/Berlin" } });
    let evening = EIGHT - 10 * HOUR;
    assert_eq!(a.poll("tab", zone.clone(), evening).await, json!({ "hold": true, "message": null }));
    let (one, two) = tokio::join!(a.poll("tab", zone.clone(), EIGHT), a.poll("tab", zone.clone(), EIGHT));
    let got: Vec<&Value> = [&one["message"], &two["message"]].into_iter().filter(|m| !m.is_null()).collect();
    assert_eq!(got.len(), 1, "two windows of one client: {got:?}");
    assert_eq!(got[0]["body"], "1 finished turn\n“Agent g”");
    assert_eq!(a.poll("tab", zone.clone(), EIGHT + HOUR).await["message"], Value::Null);

    // It held something of `bb` back, which is away in the morning: it hears of that at least.
    a.poll("tab", json!({ "held": ["bb", "unknown"] }), EIGHT + 2 * HOUR).await;
    a.loses(&b).await;
    assert_eq!(a.poll("tab", zone.clone(), EIGHT + DAY).await["message"], Value::Null);
    let late = a.poll("tab", zone, EIGHT + DAY + GRACE_MS).await;
    assert_eq!(late["message"]["body"], "Without bb (away)");

    let off = a.poll("tab", json!({ "prefs": { "atOnce": true } }), EIGHT + DAY + HOUR).await;
    assert_eq!(off, json!({ "hold": false, "message": null }));
    assert!(a.push().subscriptions.lock().iter().all(PushSubscription::itself));
    a.stop().await;
    b.stop().await;
}

/// omp does not start (not installed, a broken update) for a schedule or an answer in the night.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_agent_that_cannot_start_is_announced_at_once() {
    let mut host = Host::new("one", &[("a", "hibernated", false)], json!([])).await;
    let file = host.dir.join("config/config.toml");
    let config = std::fs::read_to_string(&file).unwrap().replace("[agents]", "[agents]\nompPath = \"/nonexistent/omp\"");
    assert!(config.contains("/nonexistent/omp"));
    std::fs::write(&file, config).unwrap();
    host.restart().await;
    let phone = Phone::new().await;
    phone.on(&host, None, PushPrefs::default());
    let app = &host.daemon.app;
    let _ = app.call(&app.detached_caller(), None, "agents.prompt", json!({ "id": "a", "message": "Hi" })).await;
    for _ in 0..100 {
        if !phone.got.lock().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(phone.take().first().map(|p| p["title"].clone()), Some(json!("Agent failed")));
    host.stop().await;
}

/// A new device in another time zone than this host: its own morning counts from the first day on.
#[test]
fn a_new_device_in_another_zone() {
    for (zone, hours) in [("Pacific/Kiritimati", 14), ("Pacific/Pago_Pago", -11), ("Europe/Berlin", 1), ("America/Los_Angeles", -8)] {
        for hour in 0..24 {
            let now = EIGHT + hour * HOUR;
            let mut sub = PushSubscription::new("p", now);
            sub.change(serde_json::from_value(json!({ "timeZone": zone })).unwrap(), now);
            assert_eq!(sub.due(now), None, "{zone} at {hour}: not for a time that has passed");
            // Its next 08:00 has a message, whatever day it is here.
            let there = (now / HOUR + hours).rem_euclid(24);
            let next = now - now.rem_euclid(HOUR) + (if there < 8 { 8 - there } else { 32 - there }) * HOUR;
            assert!(sub.due(next).is_some(), "{zone} at {hour}");
        }
    }
}

/// Devices of the version before: the new behaviour, and the first message the next morning.
#[test]
fn devices_from_before() {
    let old = json!([{
        "endpoint": "https://push.example/x", "keys": { "p256dh": "k", "auth": "a" }, "clientId": "c", "device": "phone",
        "prefs": { "needsYou": true, "finished": true, "agentNames": false }, "createdAt": 1, "lastSeen": 1,
    }]);
    let mut subs: Vec<PushSubscription> = serde_json::from_value(old).unwrap();
    let sub = &mut subs[0];
    assert!(sub.holds_finished() && !sub.prefs.agent_names && sub.prefs.morning_at == "08:00");
    sub.prefs.time_zone = Some("Europe/Berlin".into());
    sub.begin(EIGHT + HOUR);
    assert_eq!(sub.due(EIGHT + 2 * HOUR), None);
    assert_eq!(sub.due(EIGHT + DAY).unwrap(), ("2027-01-06".to_owned(), EIGHT + DAY + 16 * HOUR));
    // Set to a time later the same day, it comes that day.
    let at = |at: &str| serde_json::from_value::<PrefsPatch>(json!({ "morningAt": at })).unwrap();
    sub.change(at("10:00"), EIGHT + HOUR);
    assert!(sub.due(EIGHT + 2 * HOUR).is_some());
    // An older client does not know the new fields: they stay.
    sub.change(serde_json::from_value(json!({ "needsYou": false, "finished": true, "agentNames": true })).unwrap(), EIGHT);
    assert_eq!((sub.prefs.morning_at.as_str(), sub.prefs.time_zone.as_deref()), ("10:00", Some("Europe/Berlin")));
    // Clocks change on 28 March 2027 at two; an unknown zone falls back to the host's.
    sub.change(at("02:30"), EIGHT);
    let spring = 1_806_192_000_000 + HOUR;
    sub.day = Some("2027-03-27".into());
    assert_eq!(sub.due(spring).unwrap().0, "2027-03-28");
    sub.prefs = PushPrefs { time_zone: Some("Nowhere/Else".into()), morning_at: "00:00".into(), ..sub.prefs.clone() };
    assert!(sub.due(spring + DAY).is_some(), "whatever zone that is");
}

/// The time of an entry is near: once per device, whichever way this host hears of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_reminder_comes_once_also_when_it_was_missed() {
    let now = now_ms();
    let need = |id: &str, due: i64| json!({ "title": id, "projectName": "P", "due": "2027-01-05", "dueAt": due, "remindAt": now - 1000, "remindedAt": now - 1000 });
    let (soon, past) = (now + 600_000, now - 600_000);
    let mut a = Host::new("aa", &[], json!([need("own", past)])).await;
    let b = Host::new("bb", &[], json!([need("far", soon), { "title": "none" }])).await;
    a.link_to(&b).await;
    for _ in 0..250 {
        if a.daemon.app.peer("bb").unwrap().info().online {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let phone = Phone::new().await;
    // Only what is urgent comes at once there; a time of day counts as that.
    phone.on(&a, Some("key"), PushPrefs::default());
    let title = |due: i64| {
        // The phone's zone, not this host's.
        let local = |ms| Timestamp::from_millisecond(ms).unwrap().to_zoned(TimeZone::get("Europe/Berlin").unwrap());
        due_text(&local(due), &local(now_ms()))
    };
    let far = b.daemon.app.agents.reminded_since(0).remove(0);
    for _ in 0..2 {
        b.daemon.app.emitter.emit("needs.updated", &json!({ "need": far, "remind": true, "alert": true }));
    }
    assert_eq!(arrive(&phone, 1).await, [[title(soon), "P".into(), "#/".into()]]);
    a.push().missed_reminders(&a.daemon.app, &mut HashSet::new()).await;
    assert_eq!(arrive(&phone, 1).await, [[title(past), "P".into(), "#/".into()]], "the own one went out while it was down");
    a.restart().await;
    a.push().missed_reminders(&a.daemon.app, &mut HashSet::new()).await;
    assert!(arrive(&phone, 0).await.is_empty());
    assert!(title(soon).starts_with("Due at ") && title(past).starts_with("Was due at "));
    a.stop().await;
    b.stop().await;
}
