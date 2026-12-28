//! An agent whose turn goes on by itself, as jobs of its own run or Coocoo restarts its session, has
//! not given its answer yet.

use super::*;

/// The reports to `owner`, at least `n`, once nothing is owed to it.
async fn all(ui: &mut Client, owner: &str, n: usize) -> Vec<String> {
    ui.reports(owner, n).await;
    ui.until(None, "agents.get", json!({ "id": owner }), |a| a["summary"].get("awaiting").is_none() && a["summary"]["status"] == "idle").await;
    // One too many may be on its way.
    tokio::time::sleep(Duration::from_millis(500)).await;
    ui.idle(None, owner).await;
    ui.reports(owner, 0).await
}

/// `to` says NEWS-1 while a job of its own runs, whose result is NEWS-2. `asked`: meanwhile the user
/// asks it something else. `home` has its script.
async fn a_job_ends_later(ui: &mut Client, home: &Home, owner: &str, host: Option<&str>, to: &str, asked: bool) {
    let gate = format!("go-{}", util::new_id());
    let order = format!("SAY NEWS-1\nRUN {}", json!([{ "later": [gate, "NEWS-2"] }]));
    ui.result(None, owner, send(host, to, "followUp", order)).await;
    ui.until(host, "agents.output", json!({ "id": to }), |o| o["text"] == "NEWS-1").await;
    if asked {
        ui.ok(host, "agents.prompt", json!({ "id": to, "message": "NEWS-3" })).await;
        ui.until(host, "agents.output", json!({ "id": to }), |o| o["text"] == "NEWS-3").await;
    }
    assert_eq!(ui.ok(host, "agents.output", json!({ "id": to })).await["status"], "running");
    home.let_go(&gate);
    let got = all(ui, owner, if asked { 2 } else { 1 }).await;
    // What it said first is told when it goes on with another message.
    let expected: &[&[&str]] = if asked { &[&["NEWS-1"], &["NEWS-2"]] } else { &[&["NEWS-2"]] };
    assert_eq!(news(&got), expected, "{got:?}");
    assert!(got.last().unwrap().contains("finished its turn]"), "{got:?}");
    assert!(!asked || got[0].contains("its next answer about this is reported too"), "{got:?}");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_result_of_a_job_of_its_own_is_reported() {
    for asked in [false, true] {
        let mut s = Shop::new("job").await;
        let (c, d, w) = (s.c.clone(), s.d.clone(), s.w.clone());
        a_job_ends_later(&mut s.ui, &s.home, &c, None, &w, asked).await;
        // The same for a coordinator.
        a_job_ends_later(&mut s.ui, &s.home, &d, None, &c, asked).await;
        s.daemon.shutdown().await;
        let mut f = Fleet::new("job").await;
        let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
        a_job_ends_later(&mut f.ui, &f.home_b, &x, Some(&b), &c, asked).await;
        f.stop().await;
    }
}

/// `agent` works in `dir`, and its process does not have the secret that its project has: the steps
/// after which Coocoo restarts its session, where it says NEWS-7.
async fn needs_a_secret(ui: &mut Client, host: Option<&str>, project: &str, dir: std::path::PathBuf) -> String {
    ui.ok(host, "secrets.set", json!({ "projectId": project, "name": "DUMMY_TOKEN", "value": "dummy-value-0815" })).await;
    std::fs::write(dir.join(".after"), "NEWS-7").unwrap();
    let ask = json!([{ "tool": "coocoo_secret_request", "args": { "name": "DUMMY_TOKEN", "description": "test" } }]);
    format!("Task\nRUN {ask}")
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_restart_for_a_secret_does_not_end_the_order() {
    let mut f = Fleet::new("secret").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    f.ui.ok(Some(&b), "agents.prompt", json!({ "id": c, "message": "Hi" })).await;
    f.ui.idle(Some(&b), &c).await;
    let order = needs_a_secret(&mut f.ui, Some(&b), &f.p.clone(), f.home_b.0.join("p")).await;
    f.ui.result(None, &x, send(Some(&b), &c, "followUp", order)).await;
    let got = all(&mut f.ui, &x, 1).await;
    assert_eq!(news(&got), [["NEWS-7"]], "{got:?}");
    assert!(f.ui.chat(Some(&b), &c, "notice").await.iter().any(|n| n.starts_with("Restarting the session")));

    // An agent of its own project, whose answer is waited for in the same turn.
    let w = f.ui.ok(None, "agents.create", json!({ "projectId": f.hq, "title": "w", "prompt": "Hi" })).await["id"].as_str().unwrap().to_owned();
    f.ui.idle(None, &w).await;
    let order = needs_a_secret(&mut f.ui, None, &f.hq.clone(), f.home_a.0.join("hq")).await;
    let mut steps = send(None, &w, "followUp", order);
    steps.as_array_mut().unwrap().push(json!({ "tool": "coocoo_wait", "args": { "agentId": w, "reason": "result" } }));
    let said = f.ui.result(None, &x, steps).await;
    assert!(said.contains("NEWS-7"), "{said}");
    assert_eq!(all(&mut f.ui, &x, 1).await.len(), 1, "collected");
    f.stop().await;
}

/// Coocoo itself restarts before it could restart the session.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_of_coocoo_does_not_end_it_either() {
    let mut s = Shop::new("both").await;
    let project = s.ui.ok(None, "agents.get", json!({ "id": s.c })).await["summary"]["projectId"].as_str().unwrap().to_owned();
    let w = s.ui.ok(None, "agents.create", json!({ "projectId": project, "title": "v", "prompt": "Hi" })).await["id"].as_str().unwrap().to_owned();
    s.ui.idle(None, &w).await;
    let mut order = needs_a_secret(&mut s.ui, None, &project, s.home.0.join("one")).await;
    order = order.replace("}]", "}, {\"sleep\": 1.0}]");
    let c = s.c.clone();
    s.ui.result(None, &c, send(None, &w, "followUp", order)).await;
    s.daemon.drain().await;
    s.daemon.shutdown().await;
    s.daemon = s.home.start("127.0.0.1:0").await;
    s.ui = Client::connect(&s.daemon).await;
    let got = all(&mut s.ui, &c, 1).await;
    // Asked to pause, it had said something already.
    assert!(got.len() == 1 || (got.len() == 2 && got[0].contains("its next answer about this is reported too")), "{got:?}");
    let last = got.last().unwrap();
    assert!(last.contains("NEWS-7") && last.contains("finished its turn]"), "{got:?}");
    s.daemon.shutdown().await;
}
