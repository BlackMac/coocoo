//! A model refuses to answer, on real daemons: the agent stands still, nothing but the user's
//! messages reaches it, and another model goes on. The refusals are made up by the scripted omp.

use super::reports::{news, send};
use super::*;

/// A coordinator `c` and an agent `w`. `p/small` refuses while the file `limit` says so.
struct Shop {
    home: Home,
    daemon: Arc<Daemon>,
    ui: Client,
    project: String,
    c: String,
    w: String,
}

fn refuse(category: &str) -> Value {
    json!({ "refuse": category, "models": ["p/small"] })
}

impl Shop {
    async fn new(tag: &str) -> Shop {
        let home = Home::new(tag);
        let daemon = home.start("127.0.0.1:0").await;
        let mut ui = Client::connect(&daemon).await;
        let (project, c) = ui.project(None, &home, "one").await;
        let w = ui.ok(None, "agents.create", json!({ "projectId": project, "title": "w", "model": "p/small", "prompt": "Hi" })).await;
        let w = w["id"].as_str().unwrap().to_owned();
        ui.idle(None, &w).await;
        ui.ok(None, "agents.setModel", json!({ "id": c, "model": "p/big" })).await;
        ui.ok(None, "agents.prompt", json!({ "id": c, "message": "Hi" })).await;
        ui.idle(None, &c).await;
        Shop { home, daemon, ui, project, c, w }
    }

    /// The coordinator hands `w` work that is refused after its first half.
    async fn refused_work(&mut self, refusal: Value) -> Value {
        let steps = json!([{ "mark": "first" }, { "limit": refusal }, { "think": 1 }, { "mark": "second" }]);
        let (c, w) = (self.c.clone(), self.w.clone());
        self.ui.result(None, &c, send(None, &w, "followUp", format!("NEWS-1\nRUN {steps}"))).await;
        self.stands(&w).await
    }

    /// Until `agent` stands still at a refusal and the model to go on with is known.
    async fn stands(&mut self, agent: &str) -> Value {
        self.ui.until(None, "agents.get", json!({ "id": agent }), |a| a["summary"]["status"] == "error" && a["summary"]["refused"].is_object()).await["summary"].clone()
    }

    async fn set(&mut self, params: Value) -> Value {
        self.ui.ok(None, "refusals.settings", params).await
    }

    fn file(&self, name: &str) -> String {
        std::fs::read_to_string(self.home.0.join(name)).unwrap_or_default()
    }

    fn write(&self, name: &str, content: Value) {
        std::fs::write(self.home.0.join(name), content.to_string()).unwrap();
    }

    fn hits(&self) -> usize {
        self.file("hits").lines().count()
    }

    async fn restart(&mut self) {
        self.daemon.shutdown().await;
        self.daemon = self.home.start("127.0.0.1:0").await;
        self.ui = Client::connect(&self.daemon).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_agent_stands_still_and_another_model_goes_on() {
    let mut s = Shop::new("refusal").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    s.set(json!({ "choice": { "auto": false, "model": "p/big" } })).await;
    s.refused_work(refuse("cyber")).await;
    let offered = s.ui.until(None, "agents.get", json!({ "id": w }), |a| a["summary"]["refused"]["next"].is_object()).await;
    let refused = &offered["summary"]["refused"];
    assert_eq!((&refused["model"], &refused["category"], &refused["next"]["model"]), (&json!("p/small"), &json!("cyber"), &json!("p/big")));
    assert!(offered["summary"]["error"].as_str().unwrap().contains("safety filter for cybersecurity"), "{offered}");
    // Words for people, once, and no raw error.
    assert!(s.ui.chat(None, &w, "error").await.is_empty());
    let said = |notices: Vec<String>| notices.into_iter().filter(|n| n.contains("refused to answer")).count();
    assert_eq!(said(s.ui.chat(None, &w, "notice").await), 1);

    // Whoever waits learns that it needs a decision, and still waits.
    let got = s.ui.reports(&c, 1).await;
    assert!(got[0].contains("was refused by its model and needs a decision]") && got[0].contains("Refused, needs a decision: "), "{got:?}");
    assert_eq!(s.ui.ok(None, "agents.get", json!({ "id": c })).await["summary"]["awaiting"], json!([w]));

    // Nothing reaches it by itself: neither a message nor a newcomer nor a scheduled run.
    let answer = s.ui.result(None, &c, send(None, &w, "followUp", "NEWS-2".to_owned())).await;
    assert!(answer.contains("stands still until the user decides"), "{answer}");
    s.ui.ok(None, "agents.create", json!({ "projectId": s.project, "title": "new", "model": "p/big", "prompt": "Hi" })).await;
    let run = json!({ "projectId": s.project, "name": "n", "prompt": "NEWS-3", "cron": "0 4 1 1 *", "agentId": w, "freshContext": false });
    let schedule = s.ui.ok(None, "schedules.add", run).await["id"].clone();
    s.ui.ok(None, "schedules.run", json!({ "projectId": s.project, "scheduleId": schedule })).await;
    let ran = s.ui.until(None, "schedules.list", json!({}), |l| l[0]["lastRun"].is_object()).await;
    assert_eq!(ran[0]["lastRun"]["outcome"], "skipped", "{ran}");
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(s.hits(), 1);
    let detail = s.ui.ok(None, "agents.get", json!({ "id": w })).await;
    assert!(detail["queuedFollowUp"][0].as_str().is_some_and(|t| t.contains("NEWS-2")), "{detail}");

    // With another model the same turn goes on, then what waited.
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/big" })).await;
    let got = s.ui.reports(&c, 3).await;
    assert_eq!(news(&got[1..]), [["NEWS-1"], ["NEWS-2"]], "{got:?}");
    assert_eq!((s.file("first").as_str(), s.file("second").as_str(), s.hits()), ("x", "x", 1));
    let after = s.ui.ok(None, "agents.get", json!({ "id": w })).await["summary"].clone();
    assert_eq!((&after["refused"], &after["standIn"]["insteadOf"], &after["error"]), (&Value::Null, &json!("p/small"), &Value::Null), "{after}");
    let notices = s.ui.chat(None, &w, "notice").await;
    assert!(notices.iter().any(|n| n.starts_with("big goes on. The agent is back on small with its next fresh context")), "{notices:?}");

    // With a fresh context it is back on the first model.
    std::fs::remove_file(s.home.0.join("limit")).unwrap();
    let mut meta: Value = serde_json::from_str(&s.file(&format!("data/agents/{w}/meta.json"))).unwrap();
    s.daemon.shutdown().await;
    // The scripted omp has no session files.
    let session = s.home.0.join("session.jsonl");
    std::fs::write(&session, "").unwrap();
    meta["summary"]["sessionFile"] = json!(session);
    s.write(&format!("data/agents/{w}/meta.json"), meta);
    s.restart().await;
    s.ui.ok(None, "agents.prompt", json!({ "id": w, "message": "NEWS-4", "context": "fresh" })).await;
    s.ui.until(None, "agents.output", json!({ "id": w }), |o| o["text"].as_str().is_some_and(|t| t.ends_with("NEWS-4")) && o["status"] == "idle").await;
    let after = s.ui.ok(None, "agents.get", json!({ "id": w })).await["summary"].clone();
    assert_eq!((&after["model"], &after["standIn"]), (&json!("p/small"), &Value::Null), "{after}");
    assert!(s.ui.chat(None, &w, "notice").await.contains(&"Back on small: the context is fresh.".to_owned()));
    s.daemon.shutdown().await;
}

/// Refused twice by the first model, then by the one that took over: each time it says so and stops.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_second_refusal_is_said_and_nothing_goes_on_by_itself() {
    let mut s = Shop::new("refusal-twice").await;
    let w = s.w.clone();
    s.set(json!({ "projectId": s.project, "choice": { "auto": true, "model": "p/big" } })).await;
    s.set(json!({ "projectId": s.project, "choice": { "auto": false } })).await;
    s.write("limit", refuse("bio"));
    s.ui.ok(None, "agents.prompt", json!({ "id": w, "message": "NEWS-1" })).await;
    let first = s.stands(&w).await["refused"]["at"].as_i64().unwrap();
    // The user tries again with the same model.
    s.ui.ok(None, "agents.prompt", json!({ "id": w, "message": "NEWS-2" })).await;
    s.ui.until(None, "agents.get", json!({ "id": w }), |a| a["summary"]["status"] == "error" && a["summary"]["refused"]["at"].as_i64() > Some(first)).await;
    assert_eq!(s.hits(), 2);
    s.write("limit", json!({ "refuse": "bio" }));
    s.set(json!({ "projectId": s.project, "choice": { "auto": true, "model": "p/big" } })).await;
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/big" })).await;
    let stands = s.ui.until(None, "agents.get", json!({ "id": w }), |a| a["summary"]["status"] == "error" && a["summary"]["refused"]["again"] == true).await;
    assert_eq!((&stands["summary"]["refused"]["model"], &stands["summary"]["standIn"]["insteadOf"]), (&json!("p/big"), &json!("p/small")));
    tokio::time::sleep(Duration::from_millis(400)).await;
    let stands = s.stands(&w).await;
    assert_eq!((s.hits(), &stands["refused"]["next"]), (3, &Value::Null), "{stands}");
    assert!(stands["error"].as_str().unwrap().starts_with("big refused to answer as well:"), "{stands}");
    // Back to the first one, which answers now.
    std::fs::remove_file(s.home.0.join("limit")).unwrap();
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/small" })).await;
    assert_eq!(s.ui.idle(None, &w).await, "NEWS-2");
    assert!(s.ui.ok(None, "agents.get", json!({ "id": w })).await["summary"]["standIn"].is_null());
    s.daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_goes_on_by_itself_only_where_the_user_said_so() {
    let mut s = Shop::new("refusal-auto").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    assert_eq!(s.set(Value::Null).await, json!({ "host": { "auto": false }, "projects": {} }), "off at first");
    assert!(s.ui.call(None, "refusals.settings", json!({ "choice": { "auto": true, "model": "p/none" } })).await.is_err());
    s.set(json!({ "choice": { "auto": true, "model": "p/big" } })).await;
    // Nobody has to decide: only the answer is reported.
    s.ui.result(None, &c, send(None, &w, "followUp", format!("NEWS-1\nRUN {}", json!([{ "mark": "first" }, { "limit": refuse("cyber") }, { "think": 1 }, { "mark": "second" }])))).await;
    let got = s.ui.reports(&c, 1).await;
    assert_eq!(news(&got), [["NEWS-1"]], "{got:?}");
    assert!(got[0].contains("finished its turn]"), "{got:?}");
    assert_eq!((s.file("first").as_str(), s.file("second").as_str(), s.hits()), ("x", "x", 1));
    let now = s.ui.ok(None, "agents.get", json!({ "id": w })).await["summary"].clone();
    assert_eq!((&now["model"], &now["standIn"]["auto"], &now["refused"]), (&json!("p/big"), &json!(true), &Value::Null), "{now}");
    let notices = s.ui.chat(None, &w, "notice").await;
    assert!(notices.iter().any(|n| n.starts_with("big goes on by itself, as you set it up.")), "{notices:?}");

    // In the middle of an answer, and where the project says no, it is the user's decision.
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/small" })).await;
    let mut partial = refuse("cyber");
    partial["partial"] = json!("Half an answ");
    s.write("limit", partial);
    s.ui.ok(None, "agents.prompt", json!({ "id": w, "message": "NEWS-5" })).await;
    s.stands(&w).await;
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/big" })).await;
    assert_eq!(s.ui.idle(None, &w).await, "NEWS-5");
    s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/small" })).await;
    s.write("limit", refuse("cyber"));
    s.set(json!({ "projectId": s.project, "choice": { "auto": false } })).await;
    s.ui.ok(None, "agents.prompt", json!({ "id": w, "message": "NEWS-6" })).await;
    s.stands(&w).await;
    assert_eq!(s.hits(), 3);
    assert_eq!(s.set(json!({ "projectId": s.project, "inherit": true })).await["projects"], json!({}));
    s.daemon.shutdown().await;
}

/// What waits and the refusal itself outlive the daemon; the retry works in the next process.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refusal_outlives_a_restart() {
    for asleep in [false, true] {
        let mut s = Shop::new("refusal-restart").await;
        let (c, w) = (s.c.clone(), s.w.clone());
        s.refused_work(refuse("cyber")).await;
        s.ui.reports(&c, 1).await;
        s.ui.result(None, &c, send(None, &w, "followUp", "NEWS-2".to_owned())).await;
        if asleep {
            s.ui.ok(None, "agents.hibernate", json!({ "id": w })).await;
            s.stands(&w).await;
        }
        s.restart().await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        let stands = s.stands(&w).await;
        assert!(stands["error"].as_str().is_some_and(|e| e.contains("refused to answer")), "{stands}");
        assert_eq!(s.hits(), 1);
        s.ui.ok(None, "agents.setModel", json!({ "id": w, "model": "p/big" })).await;
        let got = s.ui.reports(&c, 3).await;
        assert_eq!(news(&got[1..]), [["NEWS-1"], ["NEWS-2"]], "{got:?}");
        assert_eq!((s.file("first").as_str(), s.file("second").as_str()), ("x", "x"));
        s.daemon.shutdown().await;
    }
}

/// The Fleet Coordinator of another host learns it, and gets the answer in the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn work_for_another_host_needs_a_decision_too() {
    let mut f = Fleet::new("refusal-fleet").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    f.ui.ok(Some(&b), "agents.setModel", json!({ "id": c, "model": "p/small" })).await;
    let steps = json!([{ "limit": refuse("cyber") }, { "think": 1 }, { "mark": "done" }]);
    f.ui.result(None, &x, send(Some(&b), &c, "followUp", format!("NEWS-1\nRUN {steps}"))).await;
    let got = f.ui.reports(&x, 1).await;
    assert!(got[0].contains("was refused by its model and needs a decision]"), "{got:?}");
    f.ui.until(Some(&b), "agents.get", json!({ "id": c }), |a| a["summary"]["refused"].is_object()).await;
    f.ui.ok(Some(&b), "agents.setModel", json!({ "id": c, "model": "p/big" })).await;
    let got = f.ui.reports(&x, 2).await;
    assert_eq!(news(&got[1..]), [["NEWS-1"]], "{got:?}");
    f.stop().await;
}
