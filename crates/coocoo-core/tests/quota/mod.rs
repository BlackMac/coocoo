//! A provider's limit pauses agents and lets them go on, on real daemons. The clock of the limits is
//! moved, the rest runs in real time.

use super::reports::{news, send};
use super::*;

const HOUR: i64 = 3_600_000;
const LIMIT: &str = r#"429 {"type":"error","error":{"type":"rate_limit_error","message":"This request would exceed your account's rate limit."}}"#;

fn limit(hours: i64) -> Value {
    json!({ "error": LIMIT, "wait": hours * HOUR })
}

/// A coordinator `c` and an agent `w`, both on the model `p/small`.
struct Shop {
    home: Home,
    daemon: Arc<Daemon>,
    ui: Client,
    project: String,
    c: String,
    w: String,
}

impl Shop {
    async fn new(tag: &str) -> Shop {
        let home = Home::new(tag);
        on_small(&home);
        let daemon = home.start("127.0.0.1:0").await;
        let mut ui = Client::connect(&daemon).await;
        let (project, c) = ui.project(None, &home, "one").await;
        let w = ui.ok(None, "agents.create", json!({ "projectId": project, "title": "w", "prompt": "Hi" })).await;
        let w = w["id"].as_str().unwrap().to_owned();
        ui.idle(None, &w).await;
        ui.ok(None, "agents.prompt", json!({ "id": c, "message": "Hi" })).await;
        ui.idle(None, &c).await;
        Shop { home, daemon, ui, project, c, w }
    }

    /// The coordinator hands `w` work whose second half runs into a limit of `hours`. That half takes
    /// so long that others which go on later answer before it. It begins once the coordinator's turn
    /// is over, which else ran into the limit, too.
    async fn interrupted(&mut self, hours: i64) {
        let steps = json!([{ "sleep": 1.5 }, { "mark": "first" }, { "limit": limit(hours) }, { "think": 1 }, { "sleep": 1 }, { "mark": "second" }]);
        let (c, w) = (self.c.clone(), self.w.clone());
        self.ui.result(None, &c, send(None, &w, "followUp", format!("NEWS-1\nRUN {steps}"))).await;
        self.paused(&w).await;
    }

    async fn paused(&mut self, agent: &str) -> Value {
        self.ui.until(None, "agents.get", json!({ "id": agent }), |a| a["summary"]["paused"].is_object()).await
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.home.0.join(name)).unwrap_or_default()
    }

    fn write(&self, name: &str, content: Value) {
        std::fs::write(self.home.0.join(name), content.to_string()).unwrap();
    }

    fn over(&self) {
        std::fs::remove_file(self.home.0.join("limit")).unwrap();
    }

    /// Requests that ran into the limit.
    fn hits(&self) -> usize {
        self.file("hits").lines().count()
    }

    /// Until nobody is paused and all are done, however far apart they go on.
    async fn all_go_on(&mut self) {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let list = self.ui.ok(None, "agents.list", json!({})).await;
            if list.as_array().unwrap().iter().all(|a| a["paused"].is_null() && matches!(a["status"].as_str(), Some("idle" | "hibernated")) && a["awaiting"].is_null()) {
                return;
            }
            assert!(tokio::time::Instant::now() < deadline, "{list}");
            self.daemon.quota_clock_forward(5_000);
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    async fn restart(&mut self) {
        self.daemon.shutdown().await;
        self.daemon = self.home.start("127.0.0.1:0").await;
        self.ui = Client::connect(&self.daemon).await;
    }
}

/// Agents of `home` run on `p/small` unless told otherwise.
fn on_small(home: &Home) {
    let file = home.0.join("config/config.toml");
    let config = std::fs::read_to_string(&file).unwrap() + "defaultModel = \"p/small\"\n";
    std::fs::write(file, config).unwrap();
}

/// The agent and its coordinator both pause; messages sent meanwhile arrive, nothing runs twice, the
/// report comes once, and the user hears of it twice in all.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_interrupted_turn_goes_on_after_the_limit() {
    let mut s = Shop::new("quota").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    let mut events = Client::connect(&s.daemon).await;
    events.ok(None, "system.subscribe", json!({ "scope": "all" })).await;
    s.ui.ok(None, "agents.markRead", json!({ "id": w })).await;
    s.interrupted(2).await;
    let detail = s.paused(&w).await;
    let paused = &detail["summary"]["paused"];
    let left = paused["until"].as_i64().unwrap() - util::now_ms();
    assert!((HOUR..=2 * HOUR).contains(&left) && paused["provider"] == "p" && paused["turn"] == true, "{paused}");
    // For whoever does not know `paused` it is at work.
    assert_eq!((&detail["summary"]["status"], &detail["summary"]["error"], &detail["summary"]["unread"]), (&json!("running"), &Value::Null, &json!(false)));
    assert_eq!(s.ui.ok(None, "agents.output", json!({ "id": w })).await["paused"]["provider"], "p");
    assert!(s.ui.chat(None, &w, "error").await.is_empty());
    assert!(s.ui.chat(None, &w, "notice").await.iter().any(|n| n.starts_with("Paused until ")));

    // Nothing else is started on that model.
    s.ui.ok(None, "agents.prompt", json!({ "id": c, "message": "NEWS-5" })).await;
    s.ui.ok(None, "agents.prompt", json!({ "id": w, "message": "NEWS-2" })).await;
    let fresh = s.ui.ok(None, "agents.create", json!({ "projectId": s.project, "title": "new", "prompt": "NEWS-6" })).await["id"].as_str().unwrap().to_owned();
    for (agent, text) in [(&c, "NEWS-5"), (&w, "NEWS-2"), (&fresh, "NEWS-6")] {
        let detail = s.paused(agent).await;
        assert!(detail["queuedFollowUp"][0].as_str().is_some_and(|t| t.contains(text)), "{detail}");
    }
    // Another model goes on.
    let big = s.ui.ok(None, "agents.create", json!({ "projectId": s.project, "title": "big", "model": "p/big", "prompt": "NEWS-7" })).await;
    s.write("limit", json!({ "error": LIMIT, "wait": 2 * HOUR, "models": ["p/small"] }));
    s.ui.until(None, "agents.output", json!({ "id": big["id"] }), |o| o["text"] == "NEWS-7").await;
    s.daemon.quota_clock_forward(21_000);
    let told = events.event("quota.updated", |_| true).await;
    assert_eq!((&told["over"], &told["agents"][0]), (&json!(false), &json!("w")), "{told}");
    assert_eq!(told["agents"].as_array().unwrap().len(), 3, "{told}");
    s.daemon.quota_clock_forward(HOUR);
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!((s.hits(), s.file("second").len()), (1, 0), "nobody tries before the end");

    s.over();
    s.daemon.quota_clock_forward(HOUR);
    s.all_go_on().await;
    assert_eq!((s.file("first").as_str(), s.file("second").as_str(), s.hits()), ("x", "x", 1));
    let got = s.ui.reports(&c, 1).await;
    assert_eq!(news(&got), [["NEWS-1"]], "{got:?}");
    assert!(got[0].contains("finished its turn]"), "{got:?}");
    // It also answers Coocoo's word that others began to work beside it.
    let mut said = s.ui.chat(None, &w, "assistant").await;
    said.retain(|text| text != "ok");
    assert_eq!(said, ["NEWS-1", "NEWS-2"]);
    assert!(s.ui.chat(None, &c, "assistant").await.contains(&"NEWS-5".to_owned()));
    assert_eq!(s.ui.chat(None, &fresh, "assistant").await, ["NEWS-6"]);
    let told = events.event("quota.updated", |_| true).await;
    assert!(told["over"] == true && told["agents"].as_array().unwrap().contains(&json!("w")), "who goes on without an answer so far counts: {told}");
    s.daemon.shutdown().await;
}

/// The pause outlives the daemon, hibernation and what waits; of the runs of a schedule in the
/// meantime one is made up for, after the turn the limit interrupted.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_outlives_a_restart_and_keeps_scheduled_runs() {
    for (asleep, drain) in [(false, true), (true, false)] {
        let mut s = Shop::new("quota-restart").await;
        let (c, w) = (s.c.clone(), s.w.clone());
        s.interrupted(2).await;
        s.ui.ok(None, "agents.prompt", json!({ "id": w, "message": "NEWS-2" })).await;
        let run = json!({ "projectId": s.project, "name": "yearly", "prompt": "NEWS-3", "cron": "0 4 1 1 *", "agentId": w, "freshContext": false });
        s.ui.ok(None, "schedules.add", run).await;
        if asleep {
            s.ui.ok(None, "agents.hibernate", json!({ "id": w })).await;
            assert_eq!(s.paused(&w).await["summary"]["status"], "starting");
        }
        if drain {
            tokio::time::timeout(Duration::from_secs(5), s.daemon.drain()).await.expect("nobody is at work");
        }
        s.daemon.shutdown().await;
        let file = s.home.0.join("data/schedules.json");
        let mut schedules: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        schedules[0]["nextRunAt"] = json!(util::now_ms() - 5 * HOUR);
        std::fs::write(&file, schedules.to_string()).unwrap();
        s.restart().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let detail = s.paused(&w).await;
        assert_eq!((&detail["summary"]["status"], &detail["summary"]["paused"]["turn"]), (&json!("starting"), &json!(true)), "{detail}");
        assert_eq!(s.hits(), 1);
        assert!(s.ui.ok(None, "schedules.list", json!({})).await[0]["lastRun"].is_null());

        s.over();
        s.daemon.quota_clock_forward(2 * HOUR);
        s.all_go_on().await;
        s.ui.until(None, "schedules.list", json!({}), |l| l[0]["lastRun"]["outcome"] == "started" && l[0]["nextRunAt"].as_i64() > Some(util::now_ms())).await;
        s.ui.until(None, "agents.output", json!({ "id": w }), |o| o["text"] == "NEWS-3" && o["status"] == "idle").await;
        let said = s.ui.chat(None, &w, "assistant").await;
        assert_eq!(said[said.len() - 3..], ["NEWS-1", "NEWS-2", "NEWS-3"]);
        assert_eq!((s.file("first").as_str(), s.file("second").as_str()), ("x", "x"));
        assert_eq!(news(&s.ui.reports(&c, 1).await), [["NEWS-1"]]);
        s.daemon.shutdown().await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_limit_that_is_not_over_is_one_more_pause_for_all() {
    let mut s = Shop::new("quota-again").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    s.interrupted(2).await;
    s.ui.ok(None, "agents.prompt", json!({ "id": c, "message": "NEWS-5" })).await;
    let first = s.paused(&c).await["summary"]["paused"]["until"].as_i64().unwrap();
    s.write("limit", limit(3));
    s.daemon.quota_clock_forward(2 * HOUR + 3_000);
    s.ui.until(None, "agents.get", json!({ "id": w }), |a| a["summary"]["paused"]["until"].as_i64() > Some(first + HOUR)).await;
    s.ui.until(None, "agents.get", json!({ "id": c }), |a| a["summary"]["paused"]["until"].as_i64() > Some(first + HOUR)).await;
    s.daemon.quota_clock_forward(HOUR);
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(s.hits(), 2, "one agent tried, once");
    s.over();
    s.daemon.quota_clock_forward(2 * HOUR);
    s.all_go_on().await;
    assert_eq!((s.file("first").as_str(), s.file("second").as_str(), s.hits()), ("x", "x", 2));
    assert_eq!(news(&s.ui.reports(&c, 1).await), [["NEWS-1"]]);
    s.daemon.shutdown().await;
}

/// A login that comes along ends the pause before its time, one that only looks free does not.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_login_ends_the_pause_early() {
    let mut s = Shop::new("quota-login").await;
    let w = s.w.clone();
    let login = |who: &str, used: f64| {
        json!({ "limits": [{ "id": "p:5h", "label": "5 Hour", "window": { "label": "5 Hour", "durationMs": 18_000_000 }, "amount": { "usedFraction": used, "unit": "percent" } }],
                "metadata": { "accountId": who } })
    };
    // The numbers lag behind the limit.
    s.write("usage.json", json!({ "reports": [login("one", 0.8)] }));
    s.interrupted(3).await;
    let seen = |s: &Shop| serde_json::from_str::<Value>(&s.file("data/quota.json")).is_ok_and(|q| q["locks"][0]["logins"].as_object().is_some_and(|l| !l.is_empty()));
    // The first look may have been under way, without numbers.
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(300)).await;
        if seen(&s) {
            break;
        }
        s.daemon.quota_clock_forward(301_000);
    }
    assert!(seen(&s));
    s.daemon.quota_clock_forward(301_000);
    tokio::time::sleep(Duration::from_millis(600)).await;
    assert_eq!(s.hits(), 1);
    s.over();
    s.write("usage.json", json!({ "reports": [login("one", 1.0), login("two", 0.0)] }));
    s.daemon.quota_clock_forward(301_000);
    s.all_go_on().await;
    assert_eq!((s.ui.idle(None, &w).await.as_str(), s.file("first").as_str(), s.file("second").as_str()), ("NEWS-1", "x", "x"));
    s.daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_user_lets_an_agent_go_on_stops_it_or_gives_it_another_model() {
    let mut s = Shop::new("quota-user").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    s.interrupted(2).await;
    // Too early: still paused, and nothing is reported.
    s.ui.ok(None, "agents.resume", json!({ "id": w })).await;
    s.ui.until(None, "agents.get", json!({ "id": w }), |a| a["summary"]["paused"].is_object() && a["summary"]["status"] == "running").await;
    while s.hits() < 2 {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    s.paused(&w).await;
    // Another model.
    s.write("limit", json!({ "error": LIMIT, "wait": 2 * HOUR, "models": ["p/small"] }));
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/big" })).await;
    assert_eq!(s.ui.idle(None, &w).await, "NEWS-1");
    assert_eq!((s.file("first").as_str(), s.file("second").as_str()), ("x", "x"));
    s.paused(&c).await;
    assert!(s.ui.call(None, "agents.resume", json!({ "id": w })).await.is_err(), "not paused");
    // The limit is over earlier than said: one agent shows it, the others follow.
    s.over();
    s.ui.ok(None, "agents.resume", json!({ "id": c })).await;
    s.all_go_on().await;
    assert_eq!(news(&s.ui.reports(&c, 1).await), [["NEWS-1"]]);

    // Stopped: its turn ends as aborted, and that is reported.
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/small" })).await;
    s.ui.ok(None, "agents.setModel", json!({ "id": c, "model": "p/big" })).await;
    let steps = json!([{ "limit": { "error": LIMIT, "wait": 2 * HOUR, "models": ["p/small"] } }, { "think": 1 }, { "mark": "third" }]);
    s.ui.result(None, &c, send(None, &w, "followUp", format!("NEWS-9\nRUN {steps}"))).await;
    s.paused(&w).await;
    s.ui.ok(None, "agents.abort", json!({ "id": w })).await;
    let got = s.ui.reports(&c, 2).await;
    assert!(got[1].contains("its turn was aborted]"), "{got:?}");
    s.over();
    s.daemon.quota_clock_forward(3 * HOUR);
    s.all_go_on().await;
    assert_eq!(s.file("third"), "");
    s.daemon.shutdown().await;
}

/// No pause without a known end: a rejected login, missing credit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rejected_login_is_an_error_at_once() {
    let mut s = Shop::new("quota-login-rejected").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    for (n, error) in [
        (1, json!({ "error": r#"401 {"error":{"type":"authentication_error","message":"invalid x-api-key"}}"# })),
        (2, json!({ "error": r#"400 {"error":{"message":"Your credit balance is too low."}}"#, "wait": HOUR })),
        (3, json!({ "error": LIMIT })),
    ] {
        s.write("limit", json!({ "error": "", "models": [] }));
        let steps = json!([{ "limit": error }, { "think": 1 }]);
        s.ui.ok(None, "agents.setModel", json!({ "id": c, "model": "p/big" })).await;
        let mut limited = error.clone();
        limited["models"] = json!(["p/small"]);
        let steps = steps.to_string().replace(&error.to_string(), &limited.to_string());
        s.ui.result(None, &c, send(None, &w, "followUp", format!("RUN {steps}"))).await;
        let got = s.ui.reports(&c, n).await;
        assert!(got[n - 1].contains("ended with an error]"), "{got:?}");
        assert_eq!(s.ui.ok(None, "agents.get", json!({ "id": w })).await["summary"]["status"], "error");
    }
    s.daemon.shutdown().await;
}

/// A host that sees the paused agent through a link gets the report when the work is done, not before.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn work_for_another_host_is_reported_after_the_pause() {
    let mut f = Fleet::new("quota-fleet").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    f.ui.ok(Some(&b), "agents.setModel", json!({ "id": c, "model": "p/small" })).await;
    let steps = json!([{ "limit": limit(1) }, { "think": 1 }, { "mark": "done" }]);
    f.ui.result(None, &x, send(Some(&b), &c, "followUp", format!("NEWS-1\nRUN {steps}"))).await;
    let seen = f.ui.until(Some(&b), "agents.get", json!({ "id": c }), |a| a["summary"]["paused"].is_object()).await;
    assert!(matches!(seen["summary"]["status"].as_str(), Some("running")), "{seen}");
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert!(f.ui.reports(&x, 0).await.is_empty());
    std::fs::remove_file(f.home_b.0.join("limit")).unwrap();
    f.b.quota_clock_forward(HOUR + 3_000);
    let got = f.ui.reports(&x, 1).await;
    assert_eq!(news(&got), [["NEWS-1"]], "{got:?}");
    assert_eq!(std::fs::read_to_string(f.home_b.0.join("done")).unwrap(), "x");
    f.stop().await;
}

/// Both are interrupted in the middle of a turn: the coordinator gets the report after its own turn,
/// whoever goes on first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_coordinator_and_its_agent_are_interrupted_together() {
    let mut s = Shop::new("quota-both").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    let work = format!("NEWS-1\nRUN {}", json!([{ "sleep": 0.5 }, { "limit": limit(2) }, { "think": 1 }, { "mark": "agent" }]));
    let mut steps = send(None, &w, "followUp", work);
    steps.as_array_mut().unwrap().extend([json!({ "mark": "before" }), json!({ "sleep": 1.5 }), json!({ "think": 1 }), json!({ "mark": "after" })]);
    s.ui.run(None, &c, steps).await;
    for agent in [&w, &c] {
        assert_eq!(s.paused(agent).await["summary"]["paused"]["turn"], true);
    }
    s.restart().await;
    s.over();
    s.daemon.quota_clock_forward(2 * HOUR + 3_000);
    s.all_go_on().await;
    for mark in ["before", "after", "agent"] {
        assert_eq!(s.file(mark), "x", "{mark}");
    }
    let got = s.ui.reports(&c, 1).await;
    assert_eq!(news(&got), [["NEWS-1"]], "{got:?}");
    let said = s.ui.chat(None, &c, "assistant").await;
    assert!(said[said.len() - 2].contains("reports to you by itself") && said[said.len() - 1] == "NEWS-1", "{said:?}");
    s.daemon.shutdown().await;
}

/// A login as `omp usage` shows it: used share and end of each window (hours long).
fn login(who: &str, windows: &[(i64, f64, i64)]) -> Value {
    let limits: Vec<Value> = windows
        .iter()
        .map(|(hours, used, ends)| {
            json!({ "id": format!("p:{hours}h"), "label": "x", "window": { "label": "x", "durationMs": hours * HOUR, "resetsAt": ends }, "amount": { "usedFraction": used, "unit": "percent" } })
        })
        .collect();
    json!({ "limits": limits, "metadata": { "accountId": who, "email": format!("{who}@example.com") } })
}

/// Until `agent` said `text`; it may have answered Coocoo's word about others beside it since.
async fn says(ui: &mut Client, agent: &str, text: &str) {
    ui.until(None, "agents.timeline", json!({ "id": agent, "limit": 200 }), |t| t["items"].as_array().unwrap().iter().any(|i| i["kind"] == "assistant" && i["text"] == text)).await;
}

/// Another host with the same login does not even try, and goes on as soon as the first one shows
/// that the limit is over; with a login of its own it is not held back. It may have been away.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_limit_counts_on_every_host_with_the_same_login() {
    for (own_login, away) in [(false, false), (true, false), (false, true)] {
        let mut f = Fleet::new("quota-shared").await;
        let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
        let one = || login("one", &[(5, 0.8, util::now_ms() + 2 * HOUR)]);
        let here = if own_login { vec![one(), login("two", &[])] } else { vec![one()] };
        std::fs::write(f.home_a.0.join("usage.json"), json!({ "reports": here }).to_string()).unwrap();
        std::fs::write(f.home_b.0.join("usage.json"), json!({ "reports": [one()] }).to_string()).unwrap();
        for (host, agent) in [(None, &x), (Some(b.as_str()), &c)] {
            f.ui.ok(host, "agents.setModel", json!({ "id": agent, "model": "p/small" })).await;
        }
        let steps = json!([{ "sleep": if away { 1.5 } else { 0.0 } }, { "limit": limit(2) }, { "think": 1 }, { "mark": "done" }]);
        f.ui.result(None, &x, send(Some(&b), &c, "followUp", format!("NEWS-1\nRUN {steps}"))).await;
        if away {
            f.link.send(false).unwrap();
            while !f.home_b.0.join("hits").exists() {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            f.ui.ok(None, "agents.prompt", json!({ "id": x, "message": "NEWS-2" })).await;
            says(&mut f.ui, &x, "NEWS-2").await;
            f.link.send(true).unwrap();
        }
        f.ui.online(&b).await;
        f.ui.until(Some(&b), "agents.get", json!({ "id": c }), |a| a["summary"]["paused"].is_object()).await;
        if own_login {
            let deadline = tokio::time::Instant::now() + STEP;
            while !std::fs::read_to_string(f.home_a.0.join("data/quota.json")).unwrap().contains(&b) {
                assert!(tokio::time::Instant::now() < deadline, "it hears of the limit");
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
            f.ui.ok(None, "agents.prompt", json!({ "id": x, "message": "NEWS-5" })).await;
            says(&mut f.ui, &x, "NEWS-5").await;
        } else {
            let known = f.ui.until(None, "quota.usage", json!({}), |q| q[0]["held"].is_object()).await;
            assert!(known[0]["held"]["reserve"].is_null() && known[0]["windows"][0]["window"] == "5h", "{known}");
            f.ui.ok(None, "agents.prompt", json!({ "id": x, "message": "NEWS-5" })).await;
            let detail = f.ui.until(None, "agents.get", json!({ "id": x }), |a| a["summary"]["paused"].is_object()).await;
            assert!(detail["summary"]["paused"]["until"].as_i64() > Some(util::now_ms() + HOUR), "{detail}");
        }
        // What the hosts keep of each other names no account.
        let kept = std::fs::read_to_string(f.home_a.0.join("data/quota.json")).unwrap();
        assert_eq!(std::os::unix::fs::PermissionsExt::mode(&std::fs::metadata(f.home_a.0.join("data/quota.json")).unwrap().permissions()) & 0o777, 0o600);
        assert!(kept.contains(&b) && !kept.contains("example.com") && !kept.contains("\"one"), "{kept}");
        std::fs::remove_file(f.home_b.0.join("limit")).unwrap();
        f.b.quota_clock_forward(2 * HOUR + 3_000);
        let got = f.ui.reports(&x, 1).await;
        assert_eq!(news(&got), [["NEWS-1"]], "{got:?}");
        says(&mut f.ui, &x, "NEWS-5").await;
        assert!(!f.home_a.0.join("hits").exists());
        f.stop().await;
    }
}

/// With little left of the short window only what starts by itself waits; the week holds nothing back
/// and is told once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_rest_of_the_window_is_kept_for_the_user() {
    let mut s = Shop::new("quota-reserve").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    let mut events = Client::connect(&s.daemon).await;
    events.ok(None, "system.subscribe", json!({ "scope": "all" })).await;
    let (ends, week) = (util::now_ms() + 3 * HOUR, util::now_ms() + 90 * HOUR);
    let spawn = |title: &str, prompt: &str| json!([{ "tool": "coocoo_spawn", "args": { "title": title, "prompt": prompt } }]);
    let id = |answer: &str| parsed(answer)["agentId"].as_str().unwrap().to_owned();
    s.write("usage.json", json!({ "reports": [login("one", &[(5, 0.6, ends), (168, 0.5, week)])] }));
    s.daemon.quota_clock_forward(31 * 60_000);
    let ran = s.ui.result(None, &c, spawn("early", "NEWS-1")).await;
    assert!(parsed(&ran)["paused"].is_null(), "{ran}");
    assert_eq!(news(&s.ui.reports(&c, 1).await), [["NEWS-1"]]);

    // The numbers are some minutes old and were high.
    s.write("usage.json", json!({ "reports": [login("one", &[(5, 0.93, ends), (168, 0.95, week)])] }));
    s.daemon.quota_clock_forward(4 * 60_000);
    let held = s.ui.result(None, &c, spawn("held", "NEWS-2")).await;
    assert!(parsed(&held)["paused"]["next"].as_str().is_some_and(|t| t.starts_with("It has not started")), "{held}");
    let wanted = s.ui.result(None, &c, spawn("wanted", "NEWS-3")).await;
    let (held, wanted) = (id(&held), id(&wanted));
    let low = events.event("quota.updated", |_| true).await;
    assert_eq!((&low["low"], &low["until"], &low["over"]), (&json!(true), &json!(week), &json!(false)), "{low}");
    let run = json!({ "projectId": s.project, "name": "once", "prompt": "NEWS-4", "at": util::now_ms() + 1_000 });
    s.ui.ok(None, "schedules.add", run).await;
    // The user's own, and what runs already, goes on.
    let own = s.ui.ok(None, "agents.create", json!({ "projectId": s.project, "title": "own", "prompt": "NEWS-5" })).await["id"].as_str().unwrap().to_owned();
    says(&mut s.ui, &own, "NEWS-5").await;
    s.ui.result(None, &c, send(None, &w, "followUp", "NEWS-6".into())).await;
    s.ui.ok(None, "agents.prompt", json!({ "id": wanted, "message": "NEWS-7" })).await;
    let got = s.ui.reports(&c, 3).await;
    assert!(news(&got).iter().flatten().any(|n| *n == "NEWS-6"), "{got:?}");
    says(&mut s.ui, &wanted, "NEWS-7").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    assert_eq!(s.paused(&held).await["summary"]["paused"]["reserve"], true);
    assert!(s.ui.ok(None, "schedules.list", json!({})).await[0]["lastRun"].is_null());

    // It outlives a restart, and ends with the window.
    s.restart().await;
    s.daemon.quota_clock_forward(HOUR);
    tokio::time::sleep(Duration::from_millis(800)).await;
    assert_eq!(s.paused(&held).await["summary"]["paused"]["until"], json!(ends));
    s.write("usage.json", json!({ "reports": [login("one", &[(5, 0.0, ends + 5 * HOUR)])] }));
    s.daemon.quota_clock_forward(2 * HOUR);
    says(&mut s.ui, &held, "NEWS-2").await;
    s.ui.until(None, "schedules.list", json!({}), |l| l[0]["lastRun"]["outcome"] == "started").await;

    // Switched off.
    s.write("usage.json", json!({ "reports": [login("one", &[(5, 0.99, ends + 5 * HOUR)])] }));
    s.daemon.quota_clock_forward(HOUR);
    assert_eq!(s.ui.ok(None, "quota.settings", json!({ "reservePercent": 0 })).await["reservePercent"], 0);
    let ran = s.ui.result(None, &c, spawn("off", "NEWS-8")).await;
    assert!(parsed(&ran)["paused"].is_null(), "{ran}");
    assert_eq!(s.ui.ok(None, "quota.settings", json!({ "reservePercent": 20 })).await["reservePercent"], 20);
    let ran = s.ui.result(None, &c, spawn("on", "NEWS-9")).await;
    assert!(parsed(&ran)["paused"].is_object(), "{ran}");
    s.daemon.shutdown().await;
}
