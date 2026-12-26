//! A mere notice brings no report back, and whoever handed out work is not told of other topics.

use super::*;

const MEANWHILE: &str = "[Meanwhile it also gave these answers";

fn message(host: Option<&str>, agent: &str, message: &str, notice: bool) -> Value {
    let mut steps = send(host, agent, "followUp", message.into());
    if notice {
        steps[0]["args"]["notice"] = json!(true);
    }
    steps
}

/// Hands `NEWS-<n>` to an agent of its own, which takes `secs`. That one works in `home`: in a
/// directory of its own its steps survive a restart.
fn delegated(home: &Home, n: u32, secs: f64) -> String {
    format!("Task\nRUN {}", json!([{ "tool": "coocoo_spawn", "args": { "prompt": work(n, secs), "title": "worker", "cwd": home.0 } }]))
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

/// Everything `agent` got, once nothing is owed to it.
async fn all_reports(ui: &mut Client, agent: &str) -> Vec<String> {
    ui.until(None, "agents.get", json!({ "id": agent }), |a| a["summary"].get("awaiting").is_none() && a["summary"]["status"] == "idle").await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    ui.reports(agent, 0).await
}

async fn turns(ui: &mut Client, agent: &str) -> usize {
    ui.chat(None, agent, "user").await.len()
}

/// `owner` (on the first daemon) sends the coordinator `to`, for whom an agent works, a notice.
async fn a_notice_stays_one(ui: &mut Client, home: &Home, owner: &str, host: Option<&str>, to: &str) {
    ui.ok(host, "agents.prompt", json!({ "id": to, "message": delegated(home, 9, 2.0) })).await;
    ui.idle(host, to).await;
    let said = ui.result(None, owner, message(host, to, "The tests moved. NEWS-1", true)).await;
    assert!(said.contains("No answer or report comes back") && !said.contains("reports to you"), "{said}");
    let before = turns(ui, owner).await;
    answered(ui, host, to, 1).await;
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
    assert_eq!(news(&all_reports(ui, owner).await), [["NEWS-2"]]);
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

/// `owner`'s order is at work at the coordinator `to`: what that says to others waits.
async fn other_topics_wait(ui: &mut Client, home: &Home, owner: &str, host: Option<&str>, to: &str, secs: f64) {
    ui.result(None, owner, message(host, to, &delegated(home, 7, secs), false)).await;
    // Its answer to the order itself.
    ui.reports(owner, 1).await;
    ui.ok(host, "agents.prompt", json!({ "id": to, "message": "NEWS-1" })).await;
    answered(ui, host, to, 1).await;
    ui.idle(None, owner).await;
    ui.result(None, owner, message(host, to, "Thanks. NEWS-2", true)).await;
    answered(ui, host, to, 2).await;
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(ui.reports(owner, 1).await.len(), 1);
}

/// The result, once, with what waited for it.
fn result_came(got: &[String]) {
    assert_eq!(got.len(), 2, "{got:?}");
    assert!(got[1].contains("finished its turn]"), "{got:?}");
    let (result, meanwhile) = got[1].split_once(MEANWHILE).expect("what was kept back");
    assert!(!result.contains("NEWS-1") && !result.contains("NEWS-2"), "{got:?}");
    assert_eq!((meanwhile.matches("NEWS-1").count(), meanwhile.matches("NEWS-2").count()), (1, 1), "{got:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn answers_about_other_topics_wait_for_the_result() {
    let mut s = Shop::new("topics").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    other_topics_wait(&mut s.ui, &s.home, &c, None, &d, 3.0).await;
    let got = all_reports(&mut s.ui, &c).await;
    result_came(&got);
    assert!(got[1].contains("NEWS-7"), "{got:?}");
    s.daemon.shutdown().await;
    let mut f = Fleet::new("topics").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    other_topics_wait(&mut f.ui, &f.home_b, &x, Some(&b), &c, 3.0).await;
    let got = all_reports(&mut f.ui, &x).await;
    result_came(&got);
    assert!(got[1].contains("NEWS-7"), "{got:?}");
    f.stop().await;
}

/// Two owners, each with an agent at work for it: each gets its own result and no other in between.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn everybody_is_told_of_the_own_order() {
    let mut f = Fleet::new("own").await;
    let (_, e) = f.ui.project(None, &f.home_a, "third").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    f.ui.result(None, &x, message(Some(&b), &c, &delegated(&f.home_b, 1, 1.5), false)).await;
    f.ui.reports(&x, 1).await;
    f.ui.result(None, &e, message(Some(&b), &c, &delegated(&f.home_b, 2, 4.0), false)).await;
    f.ui.reports(&e, 1).await;
    let got = f.ui.reports(&x, 2).await;
    assert!(got.len() == 2 && got[1].contains("NEWS-1") && got[1].contains("its next answer is reported too"), "{got:?}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(f.ui.reports(&e, 1).await.len(), 1, "not about its order");
    // The end of all work settles both; nobody is told twice.
    let got = all_reports(&mut f.ui, &e).await;
    assert!(got.len() == 2 && got[1].contains("NEWS-2") && got[1].split_once(MEANWHILE).is_some_and(|(_, m)| m.contains("NEWS-1")), "{got:?}");
    assert_eq!(all_reports(&mut f.ui, &x).await.len(), 3);
    f.stop().await;
}

/// A restart neither reports what was kept back by itself nor forgets it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_kept_back_survives_a_restart() {
    let mut s = Shop::new("kept").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    other_topics_wait(&mut s.ui, &s.home, &c, None, &d, 3.0).await;
    s.daemon.shutdown().await;
    s.daemon = s.home.start("127.0.0.1:0").await;
    s.ui = Client::connect(&s.daemon).await;
    result_came(&all_reports(&mut s.ui, &c).await);
    s.daemon.shutdown().await;

    let mut f = Fleet::new("kept").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    other_topics_wait(&mut f.ui, &f.home_b, &x, Some(&b), &c, 3.0).await;
    let addr = f.b.local_addr().to_string();
    f.b.shutdown().await;
    f.b = f.home_b.start(&addr).await;
    f.ui.online(&b).await;
    result_came(&all_reports(&mut f.ui, &x).await);
    f.stop().await;
}

/// Nothing handed out for the order is open: then it might wait for ever, so it is told.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn in_doubt_an_answer_is_reported() {
    let mut s = Shop::new("doubt").await;
    let (c, d) = (s.c.clone(), s.d.clone());
    s.ui.ok(None, "agents.prompt", json!({ "id": d, "message": delegated(&s.home, 1, 2.0) })).await;
    s.ui.idle(None, &d).await;
    // The coordinator only promises: “once that is done”.
    s.ui.result(None, &c, message(None, &d, "Tell me when that is done. NEWS-5", false)).await;
    s.ui.reports(&c, 1).await;
    s.ui.ok(None, "agents.prompt", json!({ "id": d, "message": "NEWS-6" })).await;
    assert_eq!(news(&s.ui.reports(&c, 2).await), [["NEWS-5"], ["NEWS-6"]]);
    assert_eq!(news(&all_reports(&mut s.ui, &c).await), [["NEWS-5"], ["NEWS-6"], ["NEWS-1"]]);
    s.daemon.shutdown().await;
}
