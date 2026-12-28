//! Coordinators that wait for each other in a circle, on real daemons: their reports come to rest.

use super::*;

/// Coordinators on the hosts of `places` in turn: each hands work to the next, the last to the
/// first, and the last also to an agent of its own, whose result is `NEWS-7`. Everybody gets it,
/// and then it is quiet. `disturbed`: meanwhile all get a notice and one a message of the user.
async fn goes_round_once(ui: &mut Client, places: &[(Option<&str>, &Home)], tag: &str, disturbed: bool) {
    let mut circle: Vec<(Option<&str>, String)> = Vec::new();
    for (i, (host, home)) in places.iter().enumerate() {
        circle.push((*host, ui.project(*host, home, &format!("{tag}{i}")).await.1));
    }
    let hello = ui.ok(None, "system.hello", json!({})).await;
    let here = hello["host"]["id"].as_str().unwrap().to_owned();
    let send = |to: usize, message: String| {
        let (host, agent) = &circle[to];
        json!({ "tool": "coocoo_send", "args": { "host": host.unwrap_or(&here), "agentId": agent, "message": message } })
    };
    let worker = json!({ "tool": "coocoo_spawn", "args": { "prompt": "NEWS-7\nRUN [{\"sleep\": 2.5}]", "title": "worker" } });
    let mut steps = json!([worker, send(0, "Hi".into())]);
    for next in (1..circle.len()).rev() {
        steps = json!([send(next, format!("Task\nRUN {steps}"))]);
    }
    let (first_host, first) = &circle[0];
    ui.run(*first_host, first, steps).await;
    if disturbed {
        tokio::time::sleep(Duration::from_millis(1200)).await;
        for (host, id) in &circle {
            ui.ok(*host, "agents.prompt", json!({ "id": id, "message": "By the way", "notice": true })).await;
        }
        ui.ok(*first_host, "agents.prompt", json!({ "id": first, "message": "And this" })).await;
    }
    for (host, id) in &circle {
        let deadline = tokio::time::Instant::now() + STEP;
        loop {
            let reports = reports(ui, *host, id).await;
            if reports.iter().any(|r| r.contains("NEWS-7")) {
                break;
            }
            assert!(tokio::time::Instant::now() < deadline, "{tag}: {id} did not get the result: {reports:?}");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    for (host, id) in &circle {
        ui.until(*host, "agents.get", json!({ "id": id }), |a| a["summary"].get("awaiting").is_none() && a["summary"]["status"] == "idle").await;
    }
    // The last ones may be on their way: until none came for a while.
    let deadline = tokio::time::Instant::now() + STEP;
    let (mut before, mut since) = (0, tokio::time::Instant::now());
    while since.elapsed() < Duration::from_millis(1500) {
        let n = count(ui, &circle).await;
        assert!(n <= (if disturbed { 8 } else { 6 }) * circle.len(), "{tag}: {n} reports");
        assert!(tokio::time::Instant::now() < deadline, "{tag}: the reports go on");
        if n != before {
            (before, since) = (n, tokio::time::Instant::now());
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

async fn reports(ui: &mut Client, host: Option<&str>, id: &str) -> Vec<String> {
    ui.chat(host, id, "user").await.into_iter().filter(|t| t.starts_with("[Report from")).collect()
}

async fn count(ui: &mut Client, circle: &[(Option<&str>, String)]) -> usize {
    let mut n = 0;
    for (host, id) in circle {
        n += reports(ui, *host, id).await.len();
    }
    n
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reports_in_a_circle_come_to_rest() {
    let (home_a, home_b) = (Home::new("circle-a"), Home::new("circle-b"));
    let (a, b) = (home_a.start("127.0.0.1:0").await, home_b.start("127.0.0.1:0").await);
    let mut ui = Client::connect(&a).await;
    ui.link(&b.ws_url(), &b.token).await;
    Client::connect(&b).await.link(&a.ws_url(), &a.token).await;
    ui.online(&b.host_id).await;
    let (here, there) = ((None, &home_a), (Some(b.host_id.as_str()), &home_b));
    for n in 2..=4 {
        goes_round_once(&mut ui, &vec![here; n], &format!("one{n}-"), false).await;
        let two: Vec<_> = [here, there].into_iter().cycle().take(n).collect();
        goes_round_once(&mut ui, &two, &format!("two{n}-"), false).await;
        if n == 3 {
            goes_round_once(&mut ui, &vec![here; n], "one-disturbed-", true).await;
            goes_round_once(&mut ui, &two, "two-disturbed-", true).await;
        }
    }
    a.shutdown().await;
    b.shutdown().await;
}
