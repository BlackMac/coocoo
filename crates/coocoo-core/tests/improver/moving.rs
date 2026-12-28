//! The Improver's host: chosen, moved to, forced, and what is left when the way there breaks at
//! any point. Two daemons linked with each other, over a link that breaks on demand.

use std::sync::Mutex;

use super::*;

const B: &str = "imp-host-b";

/// What happens to the next `method` that A sends: the link breaks before B gets it, or once B has
/// done it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Cut {
    Before,
    AfterDone,
    /// B says no instead; the link holds.
    Refused,
}

pub(super) struct Wire {
    open: watch::Sender<bool>,
    cut: Mutex<Option<(&'static str, Cut)>>,
}

impl Wire {
    pub(super) fn set(&self, open: bool) {
        self.open.send_replace(open);
    }
    pub(super) fn cut(&self, method: &'static str, when: Cut) {
        *self.cut.lock().unwrap() = Some((method, when));
    }
    pub(super) async fn broken(&self) {
        let mut open = self.open.subscribe();
        tokio::time::timeout(STEP, open.wait_for(|open| !*open)).await.expect("the link breaks").unwrap();
    }
}

/// A way to `target` that `wire` can break.
async fn way(target: std::net::SocketAddr, wire: Arc<Wire>) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let wire = wire.clone();
            let mut open = wire.open.subscribe();
            if !*open.borrow() {
                continue;
            }
            tokio::spawn(async move {
                let mut path = String::new();
                #[expect(clippy::result_large_err, reason = "the signature is tungstenite's")]
                let see = |req: &tokio_tungstenite::tungstenite::handshake::server::Request, res| {
                    path = req.uri().to_string();
                    Ok(res)
                };
                let Ok(mut from) = tokio_tungstenite::accept_hdr_async(stream, see).await else { return };
                let Ok((mut to, _)) = tokio_tungstenite::connect_async(format!("ws://{target}{path}")).await else { return };
                let mut awaited = None;
                loop {
                    tokio::select! {
                        got = from.next() => {
                            let Some(Ok(got)) = got else { return };
                            if let Message::Text(text) = &got {
                                let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                                let hit = wire.cut.lock().unwrap().take_if(|(m, _)| frame["method"] == *m);
                                if let Some((_, when)) = hit {
                                    if when == Cut::Refused {
                                        let no = json!({ "id": frame["id"], "error": { "code": "conflict", "message": "no room" } });
                                        if from.send(Message::Text(no.to_string().into())).await.is_err() { return }
                                        continue;
                                    }
                                    if when == Cut::Before {
                                        wire.set(false);
                                        return;
                                    }
                                    awaited = Some(frame["id"].clone());
                                }
                            }
                            if to.send(got).await.is_err() { return }
                        }
                        got = to.next() => {
                            let Some(Ok(got)) = got else { return };
                            if let (Message::Text(text), Some(id)) = (&got, &awaited) {
                                let frame: Value = serde_json::from_str(text.as_str()).unwrap();
                                if frame["id"] == *id {
                                    wire.set(false);
                                    return;
                                }
                            }
                            if from.send(got).await.is_err() { return }
                        }
                        _ = async { drop(open.wait_for(|open| !*open).await) } => return,
                    }
                }
            });
        }
    });
    url
}

/// `cores` of them busy and so much memory free, in every one of the last `hours` hours.
fn history(home: &Home, hours: i64, load: f64, free_gb: u64) {
    let now = util::now_ms() / 3_600_000;
    let hours: Vec<Value> = (now - hours..now).map(|h| json!({ "hour": h, "samples": 12, "load": load, "memFree": free_gb << 30 })).collect();
    std::fs::create_dir_all(home.0.join("data")).unwrap();
    std::fs::write(home.0.join("data/load.json"), json!({ "cpuCount": 4, "memTotal": 512u64 << 30, "hours": hours }).to_string()).unwrap();
}

pub(super) struct Pair {
    pub(super) a: Option<Arc<Daemon>>,
    pub(super) b: Option<Arc<Daemon>>,
    at: [String; 2],
    pub(super) ids: [String; 2],
    pub(super) ui: Client,
    pub(super) on_b: Client,
    pub(super) wire: Arc<Wire>,
    pub(super) home_a: Home,
    pub(super) home_b: Home,
}

impl Pair {
    pub(super) async fn new() -> Pair {
        Self::with(Home::new("imp-host-a"), Home::new(B)).await
    }

    async fn with(home_a: Home, home_b: Home) -> Pair {
        let (a, b) = (home_a.start("127.0.0.1:0").await, home_b.start("127.0.0.1:0").await);
        let wire = Arc::new(Wire { open: watch::Sender::new(true), cut: Mutex::new(None) });
        let (mut ui, mut on_b) = (Client::connect(&a).await, Client::connect(&b).await);
        ui.link(&way(b.local_addr(), wire.clone()).await, &b.token).await;
        on_b.link(&way(a.local_addr(), wire.clone()).await, &a.token).await;
        let at = [&a, &b].map(|d| d.local_addr().to_string());
        let ids = [&a, &b].map(|d| d.host_id.clone());
        Pair { a: Some(a), b: Some(b), at, ids, ui, on_b, wire, home_a, home_b }
    }

    pub(super) async fn stop_a(&mut self) {
        self.a.take().unwrap().shutdown().await;
    }

    pub(super) async fn stop_b(&mut self) {
        self.b.take().unwrap().shutdown().await;
    }

    pub(super) async fn start_a(&mut self) {
        self.a = Some(self.home_a.start(&self.at[0]).await);
        self.ui = Client::connect(self.a.as_ref().unwrap()).await;
    }

    pub(super) async fn start_b(&mut self) {
        self.b = Some(self.home_b.start(&self.at[1]).await);
        self.on_b = Client::connect(self.b.as_ref().unwrap()).await;
    }

    pub(super) async fn linked(&mut self) {
        self.wire.set(true);
        let [a, b] = self.ids.clone();
        self.ui.online(&b).await;
        self.on_b.online(&a).await;
    }

    pub(super) async fn stop(mut self) {
        for daemon in [self.a.take(), self.b.take()].into_iter().flatten() {
            daemon.shutdown().await;
        }
    }

    /// Switched on on A with a finding under way, a post the user reacted to, an open order, rules
    /// and a name: its agent.
    pub(super) async fn filled(&mut self, extra: Value) -> String {
        let (state, i) = on(&mut self.ui, None, extra).await;
        running(&mut self.ui, &i, "edit fails often").await;
        let host = self.ids[0].clone();
        self.ui
            .result(None, &i, own(json!([
                { "action": "finding_add", "text": "later", "host": "all", "before": measured("3") },
                { "action": "post", "kind": "finding", "title": "Edits fail", "text": "One in five.", "metric": { "value": "20 %", "label": "failed" }, "host": host },
            ])))
            .await;
        self.ui.ok(None, "agents.rename", json!({ "id": i, "title": "Mila" })).await;
        let post = self.ui.ok(None, "improver.posts", json!({})).await["posts"][0]["id"].clone();
        self.ui.ok(None, "improver.react", json!({ "postId": post, "reaction": "more" })).await;
        self.ui.ok(None, "improver.orderAdd", json!({ "text": "Look at the tests." })).await;
        self.ui.until(None, "agents.output", json!({ "id": i }), |o| o["status"] == "idle" && o["text"] == "ok").await;
        self.ui.ok(None, "coordinators.rulesSave", json!({ "projectId": state["home"]["projectId"], "text": "- Write in German\n" })).await;
        i
    }
}

/// Everything it wrote and was told.
async fn entries(ui: &mut Client) -> Value {
    let mut all = json!({});
    for kind in ["findings", "posts", "orders"] {
        let mut list = ui.ok(None, &format!("improver.{kind}"), json!({})).await[kind].as_array().unwrap().clone();
        list.sort_by_key(|e| e["id"].as_str().unwrap().to_owned());
        all[kind] = Value::Array(list);
    }
    all
}

fn counts(all: &Value) -> [usize; 3] {
    ["findings", "posts", "orders"].map(|kind| all[kind].as_array().unwrap().len())
}

/// Whether the Improver runs on `ui`'s host.
async fn runs(ui: &mut Client, host: &str) -> bool {
    ui.ok(None, "improver.get", json!({})).await["role"]["hostId"] == host
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_moves_with_all_it_has() {
    let mut p = Pair::new().await;
    let [a, b] = p.ids.clone();
    let i = p.filled(json!({ "mode": ARRANGE, "times": ["07:15", "19:45"], "timezone": "Europe/Berlin", "model": "p/big" })).await;
    let before = entries(&mut p.ui).await;
    assert_eq!(counts(&before), [2, 1, 1], "{before}");

    // Chosen on B's side, while it works: it goes once it is done.
    p.ui.run(None, &i, json!([{ "sleep": 8 }])).await;
    p.ui.until(None, "agents.output", json!({ "id": i }), |o| o["status"] == "running").await;
    let state = p.on_b.ok(Some(&a), "improver.set", json!({ "host": b })).await;
    assert_eq!((&state["moving"]["state"], &state["role"]["hostId"]), (&json!("waiting"), &json!(a)), "{state}");
    std::fs::create_dir_all(p.home_b.0.join("data/improver/project")).unwrap();
    std::fs::write(p.home_b.0.join("data/improver/project/.record"), "").unwrap();
    let there = p.on_b.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(b)).await;
    let here = p.ui.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(b) && s.get("moving").is_none()).await;
    assert!(here.get("home").is_none() && here["role"] == there["role"], "{here} {there}");

    // Nothing is lost, nothing is twice, and its settings came along.
    assert_eq!(entries(&mut p.on_b).await, before);
    assert_eq!(counts(&entries(&mut p.ui).await), [0, 0, 0]);
    let j = there["role"]["agentId"].as_str().unwrap().to_owned();
    assert_eq!((&there["role"]["mode"], &there["home"]["agentIds"], &there["home"]["host"]), (&json!(ARRANGE), &json!([i, j]), &json!(b)), "{there}");
    let own_project = there["home"]["projectId"].clone();
    let rounds = p.on_b.ok(None, "coordinators.list", json!({ "projectId": own_project })).await[0].clone();
    assert_eq!((&rounds["time"], &rounds["moreTimes"], &rounds["timezone"]), (&json!("07:15"), &json!(["19:45"]), &json!("Europe/Berlin")), "{rounds}");
    assert_eq!(p.on_b.ok(None, "coordinators.rules", json!({ "projectId": own_project })).await["text"], json!("- Write in German\n"));
    let me = p.on_b.ok(None, "agents.get", json!({ "id": j })).await["summary"].clone();
    assert_eq!((&me["title"], &me["model"], &me["improver"]), (&json!("Mila"), &json!("p/big"), &json!(true)), "{me}");
    let came = p.on_b.chat(None, &j, "notice").await.join("\n");
    assert!(came.contains("Came from imp-host-a, with 2 findings, 1 post and 1 order."), "{came}");

    // The host it left can take over from now on.
    p.ui.until(None, "improver.get", json!({}), |s| s["copyAt"].is_i64()).await;

    // The old chat stays, and starts nothing; the new agent knows where it comes from.
    assert!(p.ui.chat(None, &i, "assistant").await.len() >= 3);
    assert!(p.ui.chat(None, &i, "notice").await.join("\n").contains("Moved to imp-host-b"));
    assert_eq!(p.ui.call(None, "agents.prompt", json!({ "id": i, "message": "hi" })).await.unwrap_err()["code"], json!("conflict"));
    p.on_b.result(None, &j, json!([])).await;
    let told = std::fs::read_to_string(p.home_b.0.join("data/improver/project/.record")).unwrap();
    assert!(told.contains("which ran on imp-host-a until now") && told.contains(&format!("Its agent id there is {i}")), "{told}");

    // And back, from the other side, over the project it left there.
    let state = p.ui.ok(Some(&b), "improver.set", json!({ "host": a })).await;
    assert!(state.get("home").is_none(), "{state}");
    let home = p.ui.ok(None, "improver.get", json!({})).await;
    assert_eq!((&home["role"]["hostId"], home["home"]["agentIds"].as_array().unwrap().len()), (&json!(a), 3), "{home}");
    assert_eq!(entries(&mut p.ui).await, before);
    // Off here and on there in one step, with everything.
    p.ui.ok(None, "improver.set", json!({ "enabled": false })).await;
    p.on_b.ok(Some(&a), "improver.set", json!({ "enabled": true, "host": b, "mode": "suggest" })).await;
    assert!(runs(&mut p.on_b, &b).await);
    assert_eq!(entries(&mut p.on_b).await, before);
    p.stop().await;
}

/// The link breaks before or after each step, with both daemons starting anew in between: one
/// Improver or one that pauses, never two, and every entry in the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_that_breaks_leaves_one() {
    for (when, restart) in [(Cut::Before, false), (Cut::Before, true), (Cut::AfterDone, false), (Cut::AfterDone, true)] {
        let mut p = Pair::new().await;
        let [a, b] = p.ids.clone();
        let i = p.filled(json!({})).await;
        let before = entries(&mut p.ui).await;

        // Asking whether it may go there changes nothing.
        p.wire.cut("improver.candidate", when);
        assert!(p.ui.call(None, "improver.set", json!({ "host": b })).await.is_err());
        assert!(runs(&mut p.ui, &a).await && !runs(&mut p.on_b, &b).await);
        p.linked().await;

        p.wire.cut("improver.start", when);
        let state = p.ui.ok(None, "improver.set", json!({ "host": b })).await;
        p.wire.broken().await;
        assert!(state["role"]["hostId"] != json!(a) && state["moving"]["state"] == "paused", "{when:?} {state}");
        let started = when == Cut::AfterDone;
        assert_eq!(runs(&mut p.on_b, &b).await, started, "{when:?}");
        // Here nothing starts any more, and nothing is lost yet.
        assert!(p.ui.call(None, "agents.prompt", json!({ "id": i, "message": "hi" })).await.is_err());
        assert_eq!(p.ui.call(None, "improver.orderAdd", json!({ "text": "x" })).await.unwrap_err()["code"], json!("conflict"));
        assert_eq!(p.ui.call(None, "improver.set", json!({ "enabled": true })).await.unwrap_err()["code"], json!("conflict"));
        if restart {
            p.stop_a().await;
            p.stop_b().await;
            p.start_b().await;
            p.start_a().await;
            assert!(!runs(&mut p.ui, &a).await, "{when:?}");
            assert_eq!(runs(&mut p.on_b, &b).await, started, "{when:?}");
        }
        assert_eq!(entries(&mut p.ui).await, before, "{when:?}");

        p.linked().await;
        let here = p.ui.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(b) && s.get("moving").is_none()).await;
        assert!(here.get("home").is_none(), "{here}");
        let there = p.on_b.ok(None, "improver.get", json!({})).await;
        assert_eq!(there["home"]["agentIds"].as_array().unwrap().len(), 2, "started once: {there}");
        assert_eq!(entries(&mut p.on_b).await, before, "{when:?} {restart}");
        assert_eq!(counts(&entries(&mut p.ui).await), [0, 0, 0]);
        p.stop().await;
    }
}

/// Its host is out of reach: nothing starts elsewhere until the user says so. When it is back it
/// steps down before it does anything, and what only it had is not lost.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_user_has_another_host_take_over() {
    let mut p = Pair::new().await;
    let [a, b] = p.ids.clone();
    let i = p.filled(json!({ "host": "auto" })).await;
    let own_project = p.ui.ok(None, "improver.get", json!({})).await["home"]["projectId"].clone();
    let before = entries(&mut p.ui).await;
    p.on_b.until(None, "improver.get", json!({}), |s| s["copyAt"].is_i64()).await;
    // The copy follows every change.
    let copy = p.home_b.0.join("data/improver-copy.json");
    let deadline = tokio::time::Instant::now() + STEP;
    while !std::fs::read_to_string(&copy).unwrap().contains("Write in German") || !std::fs::read_to_string(&copy).unwrap().contains("Look at the tests.") {
        assert!(tokio::time::Instant::now() < deadline);
        p.ui.ok(None, "improver.react", json!({ "postId": before["posts"][0]["id"], "reaction": "more" })).await;
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let err = p.on_b.call(None, "improver.take", json!({})).await.unwrap_err();
    assert!(err["code"] == "conflict" && err["message"].as_str().unwrap().contains("can be reached"), "{err}");
    let mut peer = Client::peer(p.b.as_ref().unwrap(), &a).await;
    assert_eq!(peer.request(json!({ "method": "improver.take", "params": {} })).await.unwrap_err()["code"], json!("forbidden"));

    p.stop_a().await;
    p.on_b.until(None, "hosts.list", json!({}), |l| l.as_array().unwrap().iter().any(|h| h["id"] == json!(a) && h["online"] == false)).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    let state = p.on_b.ok(None, "improver.get", json!({})).await;
    assert!(state["role"]["hostId"] == json!(a) && state.get("home").is_none(), "it pauses: {state}");
    let state = p.on_b.ok(None, "improver.take", json!({})).await;
    assert_eq!((&state["role"]["hostId"], &state["home"]["host"]), (&json!(b), &json!("auto")), "{state}");
    let j = state["role"]["agentId"].as_str().unwrap().to_owned();
    assert_eq!(counts(&entries(&mut p.on_b).await), counts(&before));
    assert!(p.on_b.chat(None, &j, "notice").await.join("\n").contains("Taken over from imp-host-a by the user"));
    // Both go on writing: B in the finding they share, A (before it went) one that no copy has.
    let shared = before["findings"].as_array().unwrap().iter().find(|f| f["state"] == "running").unwrap()["id"].clone();
    p.on_b.result(None, &j, own(json!([{ "action": "finding_note", "id": shared, "text": "from B" }]))).await;
    let dir = p.home_a.0.join("data/improver/findings");
    let file = dir.join(format!("{}.json", shared.as_str().unwrap()));
    let mut late: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    late["notes"] = json!([{ "at": 5, "text": "from A" }]);
    std::fs::write(&file, late.to_string()).unwrap();
    (late["id"], late["text"]) = (json!("onlya"), json!("only A had it"));
    std::fs::write(dir.join("onlya.json"), late.to_string()).unwrap();

    // Back, but still alone: a round, an order and a message wait or are refused, and nothing runs.
    p.wire.set(false);
    p.start_a().await;
    let turns = p.ui.chat(None, &i, "assistant").await.len();
    let round = p.ui.ok(None, "coordinators.run", json!({ "projectId": own_project })).await;
    assert!(round["lastRound"]["outcome"] == "failed" && round["lastRound"]["message"].as_str().unwrap().contains("may have gone on on "), "{round}");
    assert_eq!(p.ui.call(None, "agents.prompt", json!({ "id": i, "message": "hi" })).await.unwrap_err()["code"], json!("unavailable"));
    p.ui.ok(None, "improver.orderAdd", json!({ "text": "An order for the old one." })).await;
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(p.ui.chat(None, &i, "assistant").await.len(), turns);

    p.linked().await;
    let here = p.ui.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(b) && s.get("moving").is_none()).await;
    assert!(here.get("home").is_none(), "{here}");
    assert_eq!(p.ui.chat(None, &i, "assistant").await.len(), turns, "it did nothing before it stepped down");
    let me = p.ui.ok(None, "agents.get", json!({ "id": i })).await["summary"].clone();
    assert_eq!((&me["status"], me.get("improver")), (&json!("stopped"), None), "{me}");
    let after = entries(&mut p.on_b).await;
    assert_eq!(counts(&after), [3, 1, 2], "{after}");
    let notes = after["findings"].as_array().unwrap().iter().find(|f| f["id"] == shared).unwrap()["notes"].clone();
    assert!(notes.to_string().contains("from A") && notes.to_string().contains("from B"), "{notes}");
    assert!(p.on_b.chat(None, &j, "notice").await.join("\n").contains("imp-host-a is back and stepped down"));
    p.stop().await;
}

/// The new host dies for good in the middle of a move: the old one can have it back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_move_to_a_host_that_dies_is_taken_back() {
    let mut p = Pair::new().await;
    let [a, b] = p.ids.clone();
    p.filled(json!({})).await;
    let before = entries(&mut p.ui).await;
    p.wire.cut("improver.start", Cut::AfterDone);
    p.ui.ok(None, "improver.set", json!({ "host": b })).await;
    p.wire.broken().await;
    let state = p.ui.ok(None, "improver.take", json!({})).await;
    assert_eq!((&state["role"]["hostId"], state.get("moving"), &state["home"]["host"]), (&json!(a), None, &json!(a)), "{state}");
    assert_eq!(entries(&mut p.ui).await, before);
    // It had started there after all: that one steps down.
    p.linked().await;
    p.on_b.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(a) && s.get("moving").is_none() && s.get("home").is_none()).await;
    assert!(runs(&mut p.ui, &a).await);
    assert_eq!(entries(&mut p.ui).await, before);
    p.stop().await;
}

/// A host that says no after all: it goes on where it was, or stays off.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_move_changes_nothing() {
    let mut p = Pair::new().await;
    let [a, b] = p.ids.clone();
    let i = p.filled(json!({})).await;
    let before = entries(&mut p.ui).await;
    p.wire.cut("improver.start", Cut::Refused);
    let err = p.ui.call(None, "improver.set", json!({ "host": b })).await.unwrap_err();
    assert!(err["message"].as_str().unwrap().contains("imp-host-b refused it: no room"), "{err}");
    let state = p.ui.ok(None, "improver.get", json!({})).await;
    assert_eq!((&state["role"]["agentId"], state.get("moving"), &state["home"]["agentIds"]), (&json!(i), None, &json!([i])), "{state}");
    assert_eq!(entries(&mut p.ui).await, before);
    p.ui.result(None, &i, own(json!([{ "action": "overview" }]))).await;
    p.on_b.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(a)).await;

    p.ui.ok(None, "improver.set", json!({ "enabled": false })).await;
    p.wire.cut("improver.start", Cut::Refused);
    assert!(p.ui.call(None, "improver.set", json!({ "enabled": true, "host": b })).await.is_err());
    let state = p.ui.ok(None, "improver.get", json!({})).await;
    assert!(state.get("role").is_none() && state.get("moving").is_none(), "{state}");
    assert_eq!(entries(&mut p.ui).await, before);
    p.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_picks_the_host_with_room() {
    // The case from the card: one short of room, one with plenty, both off for six hours in a night.
    let (home_a, home_b) = (Home::new("imp-host-a"), Home::new(B));
    history(&home_a, 72, 60.0, 1);
    history(&home_b, 72, 0.1, 400);
    for home in [&home_a, &home_b] {
        let file = home.0.join("data/load.json");
        let mut h: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        h["hours"].as_array_mut().unwrap().drain(40..46);
        std::fs::write(&file, h.to_string()).unwrap();
    }
    let mut p = Pair::with(home_a, home_b).await;
    let [a, b] = p.ids.clone();
    let hosts = p.ui.ok(None, "improver.hosts", json!({})).await;
    assert_eq!(hosts["automatic"]["hostId"], json!(b), "{hosts}");
    let why = hosts["automatic"]["why"].as_str().unwrap();
    assert!(why.starts_with("imp-host-b has the most room: load 0.1 on") && why.contains("imp-host-a: load 60.0") && !why.contains("away"), "{why}");
    // Switched on at A, it starts at B at once, for the first time.
    let state = p.ui.ok(None, "improver.set", json!({ "enabled": true, "host": "auto", "mode": ARRANGE })).await;
    assert!(state["role"]["hostId"] == json!(b) && state.get("home").is_none(), "{state}");
    let there = p.on_b.ok(None, "improver.get", json!({})).await;
    assert_eq!((&there["home"]["host"], &there["role"]["mode"]), (&json!("auto"), &json!(ARRANGE)), "{there}");
    assert!(!p.home_a.0.join("data/improver").exists(), "nothing is set up on the way");
    // And stays, whatever is asked again.
    p.ui.ok(Some(&b), "improver.set", json!({ "host": "auto" })).await;
    assert!(runs(&mut p.on_b, &b).await);
    // Put on the wrong one by the user, who then leaves it to Coocoo.
    p.ui.ok(Some(&b), "improver.set", json!({ "host": a })).await;
    assert!(runs(&mut p.ui, &a).await);
    p.ui.ok(None, "improver.set", json!({ "host": "auto" })).await;
    assert!(runs(&mut p.on_b, &b).await);
    // By itself it moves again only after a week.
    p.ui.ok(Some(&b), "improver.set", json!({ "host": a })).await;
    for days in [6, 8] {
        p.stop_a().await;
        let file = p.home_a.0.join("data/improver/home.json");
        let mut home: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        (home["host"], home["movedAt"]) = (json!("auto"), json!(util::now_ms() - days * 86_400_000));
        std::fs::write(&file, home.to_string()).unwrap();
        p.start_a().await;
        p.linked().await;
        if days == 6 {
            tokio::time::sleep(Duration::from_secs(3)).await;
            assert!(runs(&mut p.ui, &a).await, "too soon");
        }
    }
    p.on_b.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(b)).await;
    let i = p.on_b.ok(None, "improver.get", json!({})).await["role"]["agentId"].as_str().unwrap().to_owned();
    // Notices are written in the background.
    let came = |page: &Value| page["items"].as_array().unwrap().iter().any(|i| i["kind"] == "notice" && i["text"].as_str().unwrap().contains("Came from imp-host-a"));
    p.on_b.until(None, "agents.timeline", json!({ "id": i, "limit": 2000 }), came).await;
    p.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn hosts_that_do_not_fit_are_named_with_the_reason() {
    let (home_a, home_b) = (Home::new("imp-host-a"), Home::new(B));
    std::fs::write(home_b.0.join("omp"), SCRIPTED_OMP.replace(r#", {"provider": "p", "id": "big"}"#, "")).unwrap();
    let mut p = Pair::with(home_a, home_b).await;
    let b = p.ids[1].clone();
    p.ui.link(&old_daemon().await, "token").await;
    let hosts = p.ui.ok(None, "improver.hosts", json!({ "model": "p/big" })).await;
    let why = |id: &str| hosts["hosts"].as_array().unwrap().iter().find(|h| h["hostId"] == id).unwrap()["unavailable"].as_str().unwrap_or_default().to_owned();
    assert_eq!(why("old"), "its Coocoo (0.19.0) is too old for the Improver, update it there");
    assert_eq!(why(&b), "the model p/big is not available there");
    assert_eq!(hosts["automatic"]["hostId"], json!(p.ids[0]), "{hosts}");
    for (host, said) in [("old", "too old"), (b.as_str(), "p/big is not available"), ("nobody", "no host `nobody`")] {
        let err = p.ui.call(None, "improver.set", json!({ "enabled": true, "host": host, "model": "p/big" })).await.unwrap_err();
        assert!(err["message"].as_str().unwrap().contains(said), "{err}");
    }
    assert_eq!(p.ui.ok(None, "improver.get", json!({})).await, json!({}), "nothing was switched on");
    // The other one is fine; out of reach it is not.
    p.ui.ok(None, "improver.set", json!({ "enabled": true, "host": b, "model": "p/small" })).await;
    assert!(runs(&mut p.on_b, &b).await);
    p.wire.set(false);
    p.ui.until(None, "hosts.list", json!({}), |l| l.as_array().unwrap().iter().any(|h| h["id"] == json!(b) && h["online"] == false)).await;
    let hosts = p.ui.ok(None, "improver.hosts", json!({})).await;
    assert!(hosts["hosts"].as_array().unwrap().iter().any(|h| h["hostId"] == json!(b) && h["unavailable"] == "offline"), "{hosts}");
    p.stop().await;

    // One host alone, and one whose link goes one way only.
    let home = Home::new("imp-host-one");
    let one = home.start("127.0.0.1:0").await;
    let mut ui = Client::connect(&one).await;
    assert_eq!(ui.ok(None, "improver.hosts", json!({})).await["hosts"].as_array().unwrap().len(), 1);
    ui.ok(None, "improver.set", json!({ "enabled": true, "host": "auto" })).await;
    assert!(runs(&mut ui, &one.host_id).await);
    let other = Home::new("imp-host-two");
    let two = other.start("127.0.0.1:0").await;
    ui.link(&two.ws_url(), &two.token).await;
    let hosts = ui.ok(None, "improver.hosts", json!({})).await;
    assert!(hosts["hosts"][1]["unavailable"].as_str().unwrap().contains("imp-host-one is not linked there"), "{hosts}");
    one.shutdown().await;
    two.shutdown().await;
}
