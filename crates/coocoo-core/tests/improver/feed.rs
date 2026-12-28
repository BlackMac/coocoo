//! The Improver's feed as the user has it on several devices and hosts.

use super::moving::{Cut, Pair};
use super::*;

async fn feed(ui: &mut Client, host: Option<&str>) -> Value {
    ui.ok(host, "improver.feed", json!({})).await
}

async fn posted(ui: &mut Client, i: &str, title: &str) -> String {
    let post = json!([{ "action": "post", "kind": "finding", "title": title, "text": "<img src=x onerror=alert(1)>" }]);
    parsed(&ui.result(None, i, own(post)).await)["id"].as_str().unwrap().to_owned()
}

fn ids(list: &Value) -> Vec<&str> {
    list.as_array().unwrap().iter().map(|p| p.as_str().or(p["id"].as_str()).unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_is_new_is_the_same_on_every_device() {
    let home = Home::new("imp-feed");
    let mut a = home.start("127.0.0.1:0").await;
    let (mut phone, mut desk) = (Client::connect(&a).await, Client::connect(&a).await);
    assert_eq!(feed(&mut phone, None).await, json!({ "posts": [], "older": 0, "new": [], "earlier": [], "orders": [], "moreOrders": 0 }));
    let (_, i) = on(&mut phone, None, json!({})).await;
    let first = posted(&mut phone, &i, "One").await;
    let state = desk.ok(None, "improver.get", json!({})).await;
    assert_eq!((&state["posts"], &state["unseen"]), (&json!(1), &json!(1)), "{state}");
    assert_eq!(ids(&feed(&mut desk, None).await["new"]), [first.as_str()]);

    // Seen on the phone; the desk hears of it, and still marks it within this visit.
    desk.ok(None, "system.subscribe", json!({ "scope": "all" })).await;
    phone.ok(None, "improver.seen", json!({ "ids": [first] })).await;
    desk.event("improver.updated", |s| s.get("unseen").is_none() && s["posts"] == 1).await;
    assert_eq!(ids(&feed(&mut desk, None).await["new"]), [first.as_str()]);

    // An hour later that visit is over.
    a.shutdown().await;
    let file = home.0.join("data/improver/home.json");
    let mut stored: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    let last = stored["visit"]["last"].as_i64().unwrap() - 3_600_000;
    (stored["visit"]["start"], stored["visit"]["last"]) = (json!(last), json!(last));
    std::fs::write(&file, stored.to_string()).unwrap();
    a = home.start("127.0.0.1:0").await;
    (phone, desk) = (Client::connect(&a).await, Client::connect(&a).await);
    let second = posted(&mut phone, &i, "Two").await;
    let f = feed(&mut desk, None).await;
    assert_eq!((ids(&f["new"]), ids(&f["posts"]), &f["since"]), (vec![second.as_str()], vec![second.as_str(), first.as_str()], &json!(last)), "{f}");
    desk.ok(None, "improver.seen", json!({ "ids": [second, first] })).await;
    let f = feed(&mut phone, None).await;
    assert_eq!((ids(&f["new"]), &f["since"]), (vec![second.as_str()], &json!(last)), "{f}");

    // Off, everything stays readable; nobody but the user reads it that way or marks it.
    phone.ok(None, "improver.set", json!({ "enabled": false })).await;
    assert_eq!(feed(&mut phone, None).await["posts"].as_array().unwrap().len(), 2);
    phone.ok(None, "improver.react", json!({ "postId": first, "reaction": "more" })).await;
    let mut peer = Client::peer(&a, "other").await;
    for method in ["improver.feed", "improver.seen"] {
        let ask = json!({ "method": method, "params": { "ids": [] }, "origin": { "actor": "agent", "agentId": i } });
        assert_eq!(peer.request(ask).await.unwrap_err()["code"], json!("forbidden"), "{method}");
    }
    a.shutdown().await;
}

/// A rule is only proposed; the user puts it in force on every host and ends it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_rule_reaches_all_agents_once_the_user_accepts_it() {
    let mut f = Fleet::new("improver-rule").await;
    let b = f.b_id.clone();
    let b = Some(b.as_str());
    let (_, i) = on(&mut f.ui, None, json!({ "mode": ARRANGE })).await;
    const RULE: &str = "Decide the order of small steps yourself.";
    let post = json!([{ "action": "post", "kind": "question", "title": "Fewer questions?", "text": "19 of 43 were harmless.", "rule": RULE }]);
    let post = parsed(&f.ui.result(None, &i, own(post)).await);
    assert_eq!(post["rule"]["state"], json!("proposed"), "{post}");
    let text = post["rule"]["text"].as_str().unwrap().to_owned();
    assert!(text.contains(RULE) && text.contains("deletions and production data"), "{text}");

    // What an agent on the other host starts with: `.record` has the text as JSON.
    let quoted = serde_json::to_string(&text).unwrap();
    let quoted = quoted.trim_matches('"').to_owned();
    async fn starts(f: &mut Fleet, host: Option<&str>, project: &str, dir: std::path::PathBuf) -> String {
        std::fs::write(dir.join(".record"), "").unwrap();
        let w = f.ui.ok(host, "agents.create", json!({ "projectId": project, "title": "w", "prompt": "hello" })).await["id"].as_str().unwrap().to_owned();
        f.ui.idle(host, &w).await;
        std::fs::read_to_string(dir.join(".record")).unwrap()
    }
    let (p, dir) = (f.p.clone(), f.home_b.0.join("p"));
    assert!(!starts(&mut f, b, &p, dir.clone()).await.contains(RULE), "only proposed");

    // Not the Improver's to accept, whatever it may arrange, nor another agent's.
    let mut peer = Client::peer(&f.a, &f.b_id).await;
    for origin in [json!({ "actor": "agent", "agentId": i, "improver": ARRANGE }), json!({ "actor": "daemon" }), Value::Null] {
        let ask = json!({ "method": "improver.rule", "params": { "postId": post["id"], "accept": true }, "origin": origin });
        assert_eq!(peer.request(ask).await.unwrap_err()["code"], json!("forbidden"), "{origin}");
    }
    let accepted = f.ui.ok(None, "improver.rule", json!({ "postId": post["id"], "accept": true })).await;
    assert_eq!(accepted["rule"]["state"], json!("accepted"), "{accepted}");
    f.ui.until(b, "improver.get", json!({}), |s| s["role"]["rule"] == json!(text)).await;
    let told = starts(&mut f, b, &p, dir.clone()).await;
    assert!(told.contains(&quoted), "word for word: {told}");
    let overview = f.ui.result(None, &i, own(json!([{ "action": "overview" }]))).await;
    assert_eq!(parsed(&overview)["rules"][0]["rule"]["state"], json!("accepted"), "{overview}");

    // Off, nothing of it is in any prompt; on again it is back.
    f.ui.ok(None, "improver.set", json!({ "enabled": false })).await;
    f.ui.until(b, "improver.get", json!({}), |s| s.get("role").is_none()).await;
    assert!(!starts(&mut f, b, &p, dir.clone()).await.contains(RULE));
    let (state, _) = on(&mut f.ui, None, json!({})).await;
    assert_eq!(state["role"]["rule"], json!(text), "{state}");

    f.ui.ok(None, "improver.rule", json!({ "accept": false })).await;
    f.ui.until(b, "improver.get", json!({}), |s| s["role"]["agentId"] == json!(i) && s["role"].get("rule").is_none()).await;
    assert!(!starts(&mut f, b, &p, dir).await.contains(RULE), "ended");
    assert_eq!(f.ui.call(None, "improver.rule", json!({ "accept": false })).await.unwrap_err()["code"], json!("conflict"));
    f.stop().await;
}

/// Counted on both hosts, each from its own chats.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_the_user_only_nods_through_is_counted_on_all_hosts() {
    let mut f = Fleet::new("improver-nods").await;
    // A person's client says what it is; without that it counts as a program.
    f.ui.ok(None, "system.hello", json!({ "client": { "id": "c", "device": "phone" } })).await;
    let (_, i) = on(&mut f.ui, None, json!({})).await;
    let (b, hq, p) = (f.b_id.clone(), f.hq.clone(), f.p.clone());
    for (host, project) in [(None, hq), (Some(b.as_str()), p)] {
        let w = f.ui.ok(host, "agents.create", json!({ "projectId": project, "title": "w", "prompt": "SAY Shall I add a card?" })).await["id"].as_str().unwrap().to_owned();
        f.ui.idle(host, &w).await;
        f.ui.ok(host, "agents.prompt", json!({ "id": w, "message": "Ja, mach wie du sagst" })).await;
        f.ui.idle(host, &w).await;
    }
    let said = f.ui.result(None, &i, json!([{ "tool": "coocoo_insights", "args": { "section": "decisions" } }])).await;
    let said = parsed(&said);
    assert_eq!((&said["hosts"][0]["ok"], &said["hosts"][1]["ok"]), (&json!(true), &json!(true)), "{said}");
    assert_eq!(said["shares"]["now"]["onlyAgreed"], json!("2 of 2 (100 %)"), "{said}");
    assert_eq!(said["openCases"].as_array().unwrap().len(), 2, "{said}");
    f.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_order_says_what_became_of_it() {
    let mut p = Pair::new().await;
    let [a, b] = p.ids.clone();
    let (_, i) = on(&mut p.ui, None, json!({})).await;
    let post = posted(&mut p.ui, &i, "One").await;
    p.on_b.ok(None, "system.subscribe", json!({ "scope": "all" })).await;

    // Busy, it does not have the order yet; then it has, and then it is done. Given and followed on
    // the other host.
    p.ui.run(None, &i, json!([{ "until": "go-order" }])).await;
    p.ui.until(None, "agents.output", json!({ "id": i }), |o| o["status"] == "running").await;
    let order = p.on_b.ok(Some(&a), "improver.orderAdd", json!({ "text": "Look at the tests.", "postId": post })).await;
    let id = order["id"].as_str().unwrap().to_owned();
    assert!(order.get("takenAt").is_none(), "{order}");
    p.home_a.let_go("go-order");
    let taken = p.on_b.event("improver.order", |o| o["id"] == json!(id) && o["takenAt"].is_i64()).await;
    assert!(taken.get("doneAt").is_none(), "{taken}");
    p.ui.idle(None, &i).await;
    p.ui.result(None, &i, own(json!([{ "action": "order_done", "id": id, "text": "All **green**." }]))).await;
    let done = feed(&mut p.on_b, Some(&a)).await["orders"][0].clone();
    assert_eq!((&done["answer"], &done["takenAt"], &done["post"]), (&json!("All **green**."), &taken["takenAt"], &json!(post)), "{done}");
    assert!(done["doneAt"].is_i64());

    // The next round has the reactions, the latest first, also to an old post.
    let second = posted(&mut p.ui, &i, "Two").await;
    p.ui.ok(None, "improver.react", json!({ "postId": second, "reaction": "less" })).await;
    p.on_b.ok(Some(&a), "improver.react", json!({ "postId": post, "reaction": "more" })).await;
    let seen = p.ui.result(None, &i, own(json!([{ "action": "overview" }]))).await;
    let seen = parsed(&seen);
    assert_eq!((&seen["reactions"][0]["post"], &seen["reactions"][0]["reaction"], &seen["reactions"][1]["reaction"]), (&json!(post), &json!("more"), &json!("less")), "{seen}");

    // On its way to another host neither an order nor a reaction is lost silently.
    p.wire.cut("improver.start", Cut::Before);
    p.ui.ok(None, "improver.set", json!({ "host": b })).await;
    p.wire.broken().await;
    for (method, params) in [("improver.orderAdd", json!({ "text": "x" })), ("improver.react", json!({ "postId": post, "reaction": null })), ("improver.seen", json!({ "ids": [post] }))] {
        let err = p.ui.call(None, method, params).await.unwrap_err();
        assert!(err["code"] == "conflict" && err["message"].as_str().unwrap().contains("is moving to"), "{method} {err}");
    }
    assert_eq!(feed(&mut p.ui, None).await["posts"].as_array().unwrap().len(), 2, "still readable");
    p.linked().await;
    p.on_b.until(None, "improver.get", json!({}), |s| s["role"]["hostId"] == json!(b)).await;
    assert_eq!(ids(&feed(&mut p.on_b, None).await["posts"]), [second.as_str(), post.as_str()]);

    // Off: refused, not kept for nobody.
    p.on_b.ok(None, "improver.set", json!({ "enabled": false })).await;
    let err = p.on_b.call(None, "improver.orderAdd", json!({ "text": "x" })).await.unwrap_err();
    assert_eq!(err["code"], json!("conflict"));
    p.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_copy_is_read_while_its_host_is_gone() {
    let mut p = Pair::new().await;
    let [a, _] = p.ids.clone();
    p.filled(json!({})).await;
    let own_feed = feed(&mut p.ui, None).await;
    assert!(own_feed.get("copy").is_none());
    let copied = p.on_b.until(None, "improver.feed", json!({}), |f| f["orders"].as_array().unwrap().len() == 1 && f["posts"][0]["reaction"] == "more").await;
    assert_eq!((&copied["copy"]["hostId"], &copied["copy"]["hostName"]), (&json!(a), &json!("imp-host-a")), "{copied}");
    assert!(copied["copy"]["at"].is_i64());
    p.stop_a().await;
    let left = feed(&mut p.on_b, None).await;
    assert_eq!((ids(&left["posts"]), &left["posts"][0]["reaction"]), (ids(&own_feed["posts"]), &json!("more")));
    for (method, params) in [("improver.react", json!({ "postId": left["posts"][0]["id"], "reaction": null })), ("improver.seen", json!({ "ids": [] })), ("improver.orderAdd", json!({ "text": "x" }))] {
        assert!(p.on_b.call(None, method, params).await.is_err(), "{method}: a copy is not written to");
    }

    // The costs answer at once, and name the host they lack.
    let begun = std::time::Instant::now();
    let first = p.on_b.ok(None, "improver.costs", json!({})).await;
    assert!(begun.elapsed() < Duration::from_secs(1) && first["refreshing"] == true && first.get("at").is_none() && first.get("today").is_none(), "{first}");
    let costs = p.on_b.until(None, "improver.costs", json!({}), |c| c["at"].is_i64()).await;
    assert!(costs["missing"].as_array().unwrap().iter().any(|m| m == "imp-host-a: offline"), "{costs}");
    assert!(costs.get("refreshing").is_none(), "young enough: {costs}");
    p.stop().await;
}
