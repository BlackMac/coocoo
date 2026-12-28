//! Every answer to work that was handed out is reported, also when the agent goes on with the
//! next message at once, so that its turn never ends in between.

use super::*;

mod from;
mod goes_on;
mod notices;
mod quiet;

/// Its answer is `NEWS-<n>`, after `secs`.
fn work(n: u32, secs: f64) -> String {
    format!("NEWS-{n}\nRUN [{{\"sleep\": {secs}}}]")
}

/// The same, until it may go on ([`go`]).
fn held(n: u32) -> String {
    format!("NEWS-{n}\nRUN [{{\"until\": \"go-{n}\"}}]")
}

/// The agents of `home` with [`held`] work `n` answer.
fn go(home: &Home, n: u32) {
    home.let_go(&format!("go-{n}"));
}

pub(super) fn send(host: Option<&str>, agent: &str, mode: &str, message: String) -> Value {
    let mut args = json!({ "agentId": agent, "mode": mode, "message": message });
    if let Some(host) = host {
        args["host"] = json!(host);
    }
    json!([{ "tool": "coocoo_send", "args": args }])
}

/// The `NEWS-<n>` in each of `reports`.
pub(super) fn news(reports: &[String]) -> Vec<Vec<&str>> {
    reports.iter().map(|r| r.split_whitespace().filter(|w| w.starts_with("NEWS-")).collect()).collect()
}

struct Shop {
    home: Home,
    daemon: Arc<Daemon>,
    ui: Client,
    /// Two coordinators, and an agent that works for them.
    c: String,
    d: String,
    w: String,
}

impl Shop {
    async fn new(tag: &str) -> Shop {
        let home = Home::new(tag);
        let daemon = home.start("127.0.0.1:0").await;
        let mut ui = Client::connect(&daemon).await;
        let c = ui.project(None, &home, "one").await.1;
        let d = ui.project(None, &home, "two").await.1;
        std::fs::create_dir_all(home.0.join("work")).unwrap();
        let w = ui.ok(None, "agents.create", json!({ "cwd": home.0.join("work"), "title": "w", "prompt": "Hi" })).await;
        let w = w["id"].as_str().unwrap().to_owned();
        ui.idle(None, &w).await;
        Shop { home, daemon, ui, c, d, w }
    }

    /// `owner` hands `message` to the agent.
    async fn hand(&mut self, owner: &str, mode: &str, message: String) {
        let said = self.ui.result(None, owner, send(None, &self.w.clone(), mode, message)).await;
        assert!(said.contains("reports to you by itself"), "{said}");
    }

    async fn say(&mut self, message: String) {
        self.ui.ok(None, "agents.prompt", json!({ "id": self.w, "message": message })).await;
    }

    /// Until the agent is done and nobody waits for it; then what `owner` got.
    async fn got(&mut self, owner: &str, n: usize) -> Vec<String> {
        self.ui.reports(owner, n).await;
        self.ui.idle(None, &self.w).await;
        self.ui.until(None, "agents.get", json!({ "id": owner }), |a| a["summary"].get("awaiting").is_none() && a["summary"]["status"] == "idle").await;
        tokio::time::sleep(Duration::from_millis(300)).await;
        self.ui.reports(owner, n).await
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_is_reported_although_the_next_message_waits() {
    let mut s = Shop::new("next").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    // The user's message waits, then those of two owners, one of them for the second time.
    s.hand(&c, "followUp", held(1)).await;
    s.say(work(2, 0.1)).await;
    s.hand(&d, "followUp", work(3, 0.1)).await;
    s.hand(&c, "aside", work(4, 0.1)).await;
    s.say(work(5, 0.1)).await;
    go(&s.home, 1);
    let got = s.got(&d, 1).await;
    assert_eq!(news(&got), [["NEWS-3"]], "{got:?}");
    // Two answers may come in one message, each whole and in order.
    let got = s.got(&c, 1).await;
    assert_eq!(news(&got).concat(), ["NEWS-1", "NEWS-4"], "{got:?}");
    assert_eq!(got.concat().matches("via Coocoo: finished its turn]").count(), 2, "{got:?}");
    s.daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_from_another_host_is_reported_although_the_next_message_waits() {
    let mut f = Fleet::new("next").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    f.ui.result(None, &x, send(Some(&b), &c, "followUp", held(1))).await;
    f.ui.ok(Some(&b), "agents.prompt", json!({ "id": c, "message": work(2, 0.3) })).await;
    f.ui.result(None, &x, send(Some(&b), &c, "followUp", work(3, 0.3))).await;
    go(&f.home_b, 1);
    // In one message or two, depending on whether the owner is in a turn.
    let deadline = tokio::time::Instant::now() + STEP;
    let got = loop {
        let got = f.ui.reports(&x, 1).await;
        if news(&got).concat().len() >= 2 {
            break got;
        }
        assert!(tokio::time::Instant::now() < deadline, "{got:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    };
    assert_eq!(news(&got).concat(), ["NEWS-1", "NEWS-3"], "{got:?}");
    f.ui.until(None, "agents.get", json!({ "id": x }), |a| a["summary"].get("awaiting").is_none() && a["summary"]["status"] == "idle").await;
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_survives_a_restart_while_the_next_message_waits() {
    for drain in [true, false] {
        let mut s = Shop::new(if drain { "drain" } else { "stop" }).await;
        let (c, d) = (s.c.clone(), s.d.clone());
        s.hand(&c, "followUp", work(1, 1.0)).await;
        s.hand(&d, "followUp", work(2, 0.1)).await;
        if drain {
            s.daemon.drain().await;
        } else {
            // Its first answer is out, the owner busy, and the next turn runs.
            s.say(work(3, 30.0)).await;
            s.ui.run(None, &c, json!([{ "sleep": 30.0 }])).await;
            let w = s.w.clone();
            let deadline = tokio::time::Instant::now() + STEP;
            while !s.ui.chat(None, &w, "assistant").await.iter().any(|t| t == "NEWS-2") {
                assert!(tokio::time::Instant::now() < deadline);
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
            s.ui.reports(&d, 1).await;
        }
        s.daemon.shutdown().await;
        s.daemon = s.home.start("127.0.0.1:0").await;
        s.ui = Client::connect(&s.daemon).await;
        let (one, two) = (s.ui.reports(&c, 1).await, s.ui.reports(&d, 1).await);
        // The scripted model does the steps again when told of a restart, but not the text.
        if !drain {
            assert_eq!(news(&one), [["NEWS-1"]], "{one:?}");
        }
        assert_eq!(news(&two), [["NEWS-2"]], "{two:?}");
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!((s.ui.reports(&c, 1).await.len(), s.ui.reports(&d, 1).await.len()), (1, 1));
        s.daemon.shutdown().await;
    }
}

/// omp dies in the turn: what it had read gets an error, what waited gets its answer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_crash_is_reported_to_those_whose_message_was_read() {
    let mut s = Shop::new("crash").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    s.hand(&c, "followUp", "RUN [{\"until\": \"go-1\"}, {\"die\": true}]".into()).await;
    s.hand(&d, "followUp", work(2, 0.1)).await;
    go(&s.home, 1);
    let got = s.got(&c, 1).await;
    assert!(got.len() == 1 && got[0].contains("ended with an error]\n\nError: omp exited unexpectedly"), "{got:?}");
    assert_eq!(news(&s.got(&d, 1).await), [["NEWS-2"]]);
    s.daemon.shutdown().await;
}

/// `coocoo_wait` brings the answer to the waiting agent's own message, once.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn waiting_collects_the_answer_to_ones_own_message() {
    let mut s = Shop::new("wait").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    s.say(held(1)).await;
    let wait = json!({ "tool": "coocoo_wait", "args": { "agentId": w, "reason": "result" } });
    let mut steps = send(None, &w, "followUp", work(2, 0.5));
    steps.as_array_mut().unwrap().extend(send(None, &w, "followUp", work(3, 0.1)).as_array().unwrap().clone());
    steps.as_array_mut().unwrap().push(wait);
    s.ui.run(None, &c, steps).await;
    let outbox = s.home.0.join("data/agents").join(&w).join("outbox.json");
    let deadline = tokio::time::Instant::now() + STEP;
    while !std::fs::read_to_string(&outbox).is_ok_and(|text| text.contains("NEWS-2") && text.contains("NEWS-3")) {
        assert!(tokio::time::Instant::now() < deadline, "both wait");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    // It does not wait for this one.
    s.say(held(4)).await;
    go(&s.home, 1);
    let said = s.ui.idle(None, &c).await;
    let answer: Value = serde_json::from_str(&said[said.find("{\n").unwrap()..]).unwrap();
    assert_eq!((&answer["text"], &answer["earlierAnswers"]), (&json!("NEWS-3"), &json!(["NEWS-2"])), "{answer}");
    go(&s.home, 4);
    s.ui.idle(None, &w).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert!(!s.ui.chat(None, &c, "user").await.iter().any(|t| t.starts_with("[Report from")), "collected");
    s.daemon.shutdown().await;
}

/// The agent goes on with other messages while a job of its own runs: that answer was not the last.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answer_with_work_in_the_background_is_not_the_final_one() {
    let mut s = Shop::new("background").await;
    let c = s.c.clone();
    let flag = s.home.0.join("work/.background");
    s.hand(&c, "followUp", held(1)).await;
    std::fs::write(&flag, "").unwrap();
    s.say(held(2)).await;
    go(&s.home, 1);
    let first = s.ui.reports(&c, 1).await;
    assert!(first[0].contains("NEWS-1") && first[0].contains("its next answer about this is reported too"), "{first:?}");
    std::fs::remove_file(flag).unwrap();
    go(&s.home, 2);
    assert_eq!(news(&s.got(&c, 2).await), [["NEWS-1"], ["NEWS-2"]]);
    s.daemon.shutdown().await;
}

/// The user takes a waiting message back: its owner learns it and waits no longer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_owner_learns_that_its_message_was_never_read() {
    let mut s = Shop::new("unread").await;
    let (c, w) = (s.c.clone(), s.w.clone());
    s.say(held(1)).await;
    s.hand(&c, "followUp", work(2, 0.1)).await;
    let message = std::fs::read_to_string(s.home.0.join("data/agents").join(&w).join("outbox.json")).unwrap();
    let message: Value = serde_json::from_str(&message).unwrap();
    let text = message[0]["sent"]["text"].as_str().unwrap();
    let removed = s.ui.ok(None, "agents.removeQueued", json!({ "id": w, "queue": "followUp", "message": text })).await;
    assert_eq!(removed["removed"], true);
    go(&s.home, 1);
    let got = s.got(&c, 1).await;
    assert!(got.len() == 1 && got[0].contains("ended with an error]\n\nError: your message did not reach it"), "{got:?}");
    s.daemon.shutdown().await;
}
