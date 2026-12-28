//! A mere notice brings no report back, and whoever handed out work hears of that work alone.

use super::*;

const ELSEWHERE: &str = "this was the last answer about your message";
const LEFT_OUT: &str = "coocoo_output shows it";

fn message(host: Option<&str>, agent: &str, message: &str, notice: bool) -> Value {
    let mut steps = send(host, agent, "followUp", message.into());
    if notice {
        steps[0]["args"]["notice"] = json!(true);
    }
    steps
}

/// Hands [`held`] work to an agent of its own. That one works in a directory of its
/// own below `home`: there its steps survive a restart.
fn delegated(home: &Home, n: u32) -> String {
    let dir = home.0.join(format!("worker-{n}"));
    std::fs::create_dir_all(&dir).unwrap();
    format!("Task\nRUN {}", json!([{ "tool": "coocoo_spawn", "args": { "prompt": held(n), "title": "worker", "cwd": dir } }]))
}

/// While the daemon is down: its restart cut off the workers of [`delegated`], which do their steps
/// again when they are told.
fn cut_off(home: &Home) {
    for agent in std::fs::read_dir(home.0.join("data/agents")).unwrap().flatten() {
        change_meta(home, agent.file_name().to_str().unwrap(), &|meta| {
            if meta["summary"]["title"] == "worker" {
                meta["restart"] = json!("interrupted");
            }
        });
    }
}

/// Until the worker with `NEWS-<n>` of [`delegated`] is at its steps: only then a restart cuts them off.
async fn at_work(home: &Home, n: u32) {
    let steps = home.0.join(format!("worker-{n}/.cut"));
    let deadline = tokio::time::Instant::now() + STEP;
    while std::fs::read(&steps).unwrap_or_default().is_empty() {
        assert!(tokio::time::Instant::now() < deadline, "worker {n} does not begin");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn change_meta(home: &Home, agent: &str, change: &dyn Fn(&mut Value)) {
    let path = home.0.join("data/agents").join(agent).join("meta.json");
    let mut meta: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    change(&mut meta);
    std::fs::write(&path, meta.to_string()).unwrap();
}

/// Until the agent has given the answer `NEWS-<n>`.
async fn answered(ui: &mut Client, host: Option<&str>, agent: &str, n: u32) {
    let deadline = tokio::time::Instant::now() + STEP;
    while !ui.chat(host, agent, "assistant").await.iter().any(|t| t == &format!("NEWS-{n}")) {
        assert!(tokio::time::Instant::now() < deadline, "no NEWS-{n}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    ui.idle(host, agent).await;
}

/// Everything `agent` got, at least `n` reports, once nothing is owed to it.
async fn all_reports(ui: &mut Client, agent: &str, n: usize) -> Vec<String> {
    ui.reports(agent, n).await;
    ui.until(None, "agents.get", json!({ "id": agent }), |a| a["summary"].get("awaiting").is_none() && a["summary"]["status"] == "idle").await;
    // One too many may be on its way.
    tokio::time::sleep(Duration::from_millis(500)).await;
    ui.idle(None, agent).await;
    ui.reports(agent, 0).await
}

async fn turns(ui: &mut Client, agent: &str) -> usize {
    ui.chat(None, agent, "user").await.len()
}

/// `owner` (on the first daemon) sends the coordinator `to`, for whom an agent works, a notice.
async fn a_notice_stays_one(ui: &mut Client, home: &Home, owner: &str, host: Option<&str>, to: &str) {
    ui.ok(host, "agents.prompt", json!({ "id": to, "message": delegated(home, 9) })).await;
    ui.idle(host, to).await;
    let said = ui.result(None, owner, message(host, to, "The tests moved. NEWS-1", true)).await;
    assert!(said.contains("No answer or report comes back") && !said.contains("reports to you"), "{said}");
    let before = turns(ui, owner).await;
    answered(ui, host, to, 1).await;
    go(home, 9);
    // Neither its answer nor the result of what goes on there comes back.
    answered(ui, host, to, 9).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(turns(ui, owner).await, before, "no turn");
    let me = ui.ok(None, "agents.get", json!({ "id": owner })).await;
    assert!(me["summary"].get("awaiting").is_none(), "{me}");
    let got = ui.chat(host, to, "user").await;
    let got = got.iter().find(|t| t.contains("The tests moved.")).unwrap();
    assert!(got.contains("the sender expects no answer") && !got.contains("passes your final answer"), "{got}");
    // The same without `notice` is work.
    let said = ui.result(None, owner, message(host, to, "NEWS-2", false)).await;
    assert!(said.contains("reports to you by itself"), "{said}");
    assert_eq!(news(&all_reports(ui, owner, 1).await), [["NEWS-2"]]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_notice_brings_no_report_and_no_turn() {
    let mut s = Shop::new("notice").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    a_notice_stays_one(&mut s.ui, &s.home, &c, None, &d).await;
    s.daemon.shutdown().await;
    let mut f = Fleet::new("notice").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    a_notice_stays_one(&mut f.ui, &f.home_b, &x, Some(&b), &c).await;
    f.stop().await;
}

/// `owner`'s order is at work at the coordinator `to`, with the [`held`] work 7: what that says to
/// others stays there.
async fn other_topics_stay(ui: &mut Client, home: &Home, owner: &str, host: Option<&str>, to: &str) {
    ui.result(None, owner, message(host, to, &delegated(home, 7), false)).await;
    // Its answer to the order itself.
    assert!(ui.reports(owner, 1).await[0].contains("its next answer about this is reported too"));
    ui.ok(host, "agents.prompt", json!({ "id": to, "message": "NEWS-1" })).await;
    answered(ui, host, to, 1).await;
    ui.idle(None, owner).await;
    ui.result(None, owner, message(host, to, "Thanks. NEWS-2", true)).await;
    answered(ui, host, to, 2).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(ui.reports(owner, 1).await.len(), 1);
}

/// The result, once, and nothing else.
fn result_came(got: &[String]) {
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[1].contains("finished its turn]"), "{got:?}");
    assert!(!got[1].contains("NEWS-1") && !got[1].contains("NEWS-2") && !got[1].contains("(Coocoo:"), "{got:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answers_about_other_topics_are_not_reported() {
    let mut s = Shop::new("topics").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    other_topics_stay(&mut s.ui, &s.home, &c, None, &d).await;
    go(&s.home, 7);
    let got = all_reports(&mut s.ui, &c, 2).await;
    result_came(&got);
    assert!(got[1].contains("NEWS-7"), "{got:?}");
    s.daemon.shutdown().await;
    let mut f = Fleet::new("topics").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    other_topics_stay(&mut f.ui, &f.home_b, &x, Some(&b), &c).await;
    go(&f.home_b, 7);
    let got = all_reports(&mut f.ui, &x, 2).await;
    result_came(&got);
    assert!(got[1].contains("NEWS-7"), "{got:?}");
    f.stop().await;
}

/// Two owners, each with an agent at work for it: each gets its own result and no other.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everybody_is_told_of_the_own_order() {
    let mut f = Fleet::new("own").await;
    let (_, e) = f.ui.project(None, &f.home_a, "third").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    f.ui.result(None, &x, message(Some(&b), &c, &delegated(&f.home_b, 1), false)).await;
    f.ui.reports(&x, 1).await;
    f.ui.result(None, &e, message(Some(&b), &c, &delegated(&f.home_b, 2), false)).await;
    f.ui.reports(&e, 1).await;
    go(&f.home_b, 1);
    let got = all_reports(&mut f.ui, &x, 2).await;
    assert!(got.len() == 2 && got[1].contains("NEWS-1") && got[1].contains("finished its turn]") && got[1].contains(ELSEWHERE), "{got:?}");
    assert_eq!(f.ui.reports(&e, 1).await.len(), 1, "not about its order");
    go(&f.home_b, 2);
    let got = all_reports(&mut f.ui, &e, 2).await;
    assert!(got.len() == 2 && got[1].contains("NEWS-2") && !got[1].contains("NEWS-1") && !got[1].contains("(Coocoo:"), "{got:?}");
    assert_eq!(all_reports(&mut f.ui, &x, 2).await.len(), 2);
    f.stop().await;
}

/// A restart neither reports answers about something else nor loses the result.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_changes_nothing_about_whom_an_answer_is_for() {
    let mut s = Shop::new("kept").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    other_topics_stay(&mut s.ui, &s.home, &c, None, &d).await;
    at_work(&s.home, 7).await;
    s.daemon.shutdown().await;
    cut_off(&s.home);
    s.daemon = s.home.start("127.0.0.1:0").await;
    s.ui = Client::connect(&s.daemon).await;
    go(&s.home, 7);
    result_came(&all_reports(&mut s.ui, &c, 2).await);
    s.daemon.shutdown().await;

    let mut f = Fleet::new("kept").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    other_topics_stay(&mut f.ui, &f.home_b, &x, Some(&b), &c).await;
    at_work(&f.home_b, 7).await;
    let addr = f.b.local_addr().to_string();
    f.b.shutdown().await;
    cut_off(&f.home_b);
    f.b = f.home_b.start(&addr).await;
    f.ui.online(&b).await;
    go(&f.home_b, 7);
    result_came(&all_reports(&mut f.ui, &x, 2).await);
    f.stop().await;
}

/// `to`, which has work of others under way on its own host (1) and on the one of `far` (2,
/// handed out with that step), answers `owner`: in its turn, and with `coocoo_send` on the way when
/// `sends`. After that `owner` hears nothing more.
async fn an_answered_message_is_over(ui: &mut Client, home: &Home, owner: &str, host: Option<&str>, to: &str, far: (&Home, Value), sends: bool) {
    ui.ok(host, "agents.prompt", json!({ "id": to, "message": delegated(home, 1) })).await;
    ui.idle(host, to).await;
    ui.ok(host, "agents.prompt", json!({ "id": to, "message": format!("Task\nRUN {}", far.1) })).await;
    ui.idle(host, to).await;
    let hello = ui.ok(None, "system.hello", json!({})).await;
    let reply = send(hello["host"]["id"].as_str().filter(|_| host.is_some()), owner, "followUp", "NEWS-5".into());
    let question = if sends { format!("Two questions\nRUN {reply}") } else { "Tell me when that is done. NEWS-5".to_owned() };
    ui.result(None, owner, message(host, to, &question, false)).await;
    let got = all_reports(ui, owner, 1).await;
    assert!(got.len() == 1 && got[0].contains("finished its turn]") && got[0].contains(ELSEWHERE), "{got:?}");
    assert_eq!(got[0].contains("NEWS-5"), !sends, "{got:?}");
    let busy = ui.ok(host, "agents.get", json!({ "id": to })).await;
    assert_eq!(busy["summary"]["awaiting"].as_array().map(Vec::len), Some(2), "{busy}");
    let before = turns(ui, owner).await;
    assert_eq!(before, if sends { 3 } else { 2 });
    ui.ok(host, "agents.prompt", json!({ "id": to, "message": "NEWS-6" })).await;
    answered(ui, host, to, 6).await;
    for (n, at) in [(1, home), (2, far.0)] {
        go(at, n);
        answered(ui, host, to, n).await;
    }
    ui.until(host, "agents.get", json!({ "id": to }), |a| a["summary"].get("awaiting").is_none() && a["summary"]["status"] == "idle").await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    assert_eq!(turns(ui, owner).await, before, "nothing about other topics");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_answered_message_is_over_while_others_have_work_there() {
    for sends in [true, false] {
        let mut s = Shop::new("over").await;
        let (c, d, w) = (s.c.clone(), s.d.clone(), s.w.clone());
        let far = send(None, &w, "followUp", held(2));
        an_answered_message_is_over(&mut s.ui, &s.home, &c, None, &d, (&s.home, far), sends).await;
        s.daemon.shutdown().await;
        let mut f = Fleet::new("over").await;
        // Its other work is on the owner's host.
        Client::connect(&f.b).await.link(&f.a.ws_url(), &f.a.token).await;
        let (_, e) = f.ui.project(None, &f.home_a, "third").await;
        let far = send(Some(&f.a.host_id.clone()), &e, "followUp", held(2));
        let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
        an_answered_message_is_over(&mut f.ui, &f.home_b, &x, Some(&b), &c, (&f.home_a, far), sends).await;
        f.stop().await;
    }
}

/// What 0.26 left open ends as well: once the work of that time is done, without its texts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_an_older_coocoo_left_open_ends() {
    let mut s = Shop::new("left").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    // Older than the message, so nothing of it is for that one.
    s.ui.ok(None, "agents.prompt", json!({ "id": d, "message": delegated(&s.home, 1) })).await;
    s.ui.idle(None, &d).await;
    s.ui.result(None, &c, message(None, &d, "NEWS-5", false)).await;
    s.ui.reports(&c, 1).await;
    s.ui.ok(None, "agents.prompt", json!({ "id": d, "message": delegated(&s.home, 2) })).await;
    s.ui.idle(None, &d).await;
    at_work(&s.home, 1).await;
    at_work(&s.home, 2).await;
    s.daemon.shutdown().await;
    // As 0.26.0 wrote it: still owed, and not noted what is for whom.
    cut_off(&s.home);
    let edit = |agent: &str, change: &dyn Fn(&mut Value)| change_meta(&s.home, agent, change);
    let since = std::cell::Cell::new((0, 0));
    edit(&d, &|meta| {
        let awaiting = meta["awaiting"].as_array_mut().unwrap();
        since.set((awaiting[0]["since"].as_i64().unwrap() + 1, awaiting[1]["since"].as_i64().unwrap()));
        awaiting.iter_mut().for_each(|a| drop(a.as_object_mut().unwrap().remove("orders")));
        meta["working"] = json!(["left"]);
        meta.as_object_mut().unwrap().remove("about");
    });
    edit(&c, &|meta| meta["awaiting"] = json!([{ "agentId": d, "since": since.get().0, "watch": "left", "seen": since.get().1 + 60_000 }]));
    s.daemon = s.home.start("127.0.0.1:0").await;
    s.ui = Client::connect(&s.daemon).await;
    s.ui.ok(None, "agents.prompt", json!({ "id": d, "message": "NEWS-6" })).await;
    answered(&mut s.ui, None, &d, 6).await;
    assert_eq!(s.ui.reports(&c, 1).await.len(), 1, "the later work may be for it");
    go(&s.home, 2);
    let got = all_reports(&mut s.ui, &c, 2).await;
    assert!(got.len() == 2 && got[1].contains(LEFT_OUT) && !got[1].contains("NEWS-"), "{got:?}");
    assert_eq!(s.ui.ok(None, "agents.get", json!({ "id": d })).await["summary"]["awaiting"].as_array().map(Vec::len), Some(1));
    s.daemon.shutdown().await;
}
