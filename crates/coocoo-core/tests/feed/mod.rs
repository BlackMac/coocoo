//! The Feed over whole daemons: the tools of agents, real git, a restart, two hosts.

use super::*;

fn commit(dir: &std::path::Path, file: &str) {
    std::fs::write(dir.join(file), "x\n").unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", file]);
}

/// Makes the project's folder a repository with a branch `work` checked out.
async fn repository(ui: &mut Client, host: Option<&str>, project: &str, dir: &std::path::Path) {
    git(dir, &["init", "-q", "-b", "main"]);
    for (key, value) in [("user.name", "T"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", "/dev/null")] {
        git(dir, &["config", key, value]);
    }
    // What the scripted omp and the coordinator leave in their folder.
    std::fs::write(dir.join(".git/info/exclude"), ".*\n").unwrap();
    commit(dir, "base");
    git(dir, &["switch", "-q", "-c", "work"]);
    commit(dir, "new-page");
    ui.ok(host, "projects.refresh", json!({ "id": project })).await;
}

fn post(title: &str) -> Value {
    json!({ "tool": "coocoo_feed", "args": { "kind": "feature", "title": title, "text": "You see all orders on one page." } })
}

fn titles(page: &Value) -> Vec<&str> {
    page["entries"].as_array().unwrap().iter().map(|e| e["title"].as_str().unwrap()).collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn it_appears_after_the_squash_although_coocoo_restarted_and_the_branch_is_gone() {
    let home = Home::new("feed");
    let mut daemon = home.start("127.0.0.1:0").await;
    let mut ui = Client::connect(&daemon).await;
    let (project, agent) = ui.project(None, &home, "one").await;
    let dir = home.0.join("one");
    repository(&mut ui, None, &project, &dir).await;
    let said = ui.result(None, &agent, json!([post("All orders on one page")])).await;
    assert!(said.contains("Nobody sees it until it is in the main branch"), "{said}");
    let again = ui.result(None, &agent, json!([post("All orders on one page")])).await;
    assert!(again.contains("says the same"), "{again}");
    // A card brings a line along, tied to the commit it makes.
    let card = ui.ok(None, "boards.cardAdd", json!({ "projectId": project, "title": "Umlauts" })).await["id"].as_str().unwrap().to_owned();
    std::fs::write(dir.join("fix"), "x\n").unwrap();
    let done = json!([{ "tool": "kanban_done", "args": { "cardId": card, "feed": { "kind": "small", "title": "Umlauts are printed" } } }]);
    let said = ui.result(None, &agent, done).await;
    assert!(said.contains("\"column\": \"done\"") && said.contains("Nobody sees it"), "{said}");
    assert_eq!(ui.ok(None, "feed.list", json!({})).await["entries"], json!([]));

    daemon.shutdown().await;
    git(&dir, &["switch", "-q", "main"]);
    git(&dir, &["merge", "-q", "--squash", "work"]);
    git(&dir, &["commit", "-q", "-m", "All of it"]);
    git(&dir, &["branch", "-q", "-D", "work"]);
    daemon = home.start("127.0.0.1:0").await;
    ui = Client::connect(&daemon).await;
    ui.ok(None, "agents.delete", json!({ "id": agent })).await;
    ui.ok(None, "feed.check", json!({})).await;
    let page = ui.ok(None, "feed.list", json!({})).await;
    assert_eq!((titles(&page).len(), &page["unseen"]), (2, &json!(1)), "{page}");
    let ids: Vec<&Value> = page["entries"].as_array().unwrap().iter().map(|e| &e["id"]).collect();
    ui.ok(None, "feed.seen", json!({ "ids": ids })).await;
    let seen = ui.event("feed.changed", |e| e["unseen"] == 0).await;
    assert_eq!(seen["unseen"], 0);
    assert_eq!(ui.ok(None, "feed.list", json!({})).await["new"].as_array().unwrap().len(), 2, "in this visit");
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_host_has_the_entries_of_its_projects() {
    let mut f = Fleet::new("feed-two").await;
    let b = f.b_id.clone();
    let (project, x, dir) = (f.p.clone(), f.c.clone(), f.home_b.0.join("p"));
    f.ui.ok(Some(&b), "feed.setRule", json!({ "projectId": project, "rule": "live" })).await;
    repository(&mut f.ui, Some(&b), &project, &dir).await;
    let said = f.ui.result(Some(&b), &x, json!([post("Orders")])).await;
    assert!(said.contains("action `live`"), "{said}");
    let live = json!([{ "tool": "coocoo_feed", "args": { "action": "live", "checked": "Opened the shop and saw them." } }]);
    let said = f.ui.result(Some(&b), &x, live).await;
    assert!(said.contains("Orders"), "{said}");
    let there = f.ui.ok(Some(&b), "feed.list", json!({})).await;
    assert_eq!((titles(&there), &there["entries"][0]["by"], &there["entries"][0]["hostId"]), (vec!["Orders"], &json!("live"), &json!(b)));
    assert_eq!(f.ui.ok(None, "feed.list", json!({})).await["entries"], json!([]));
    // An older one says that it does not know the Feed, which clients show.
    let old = old_daemon().await;
    let mut older = Client::open(&old).await;
    assert_eq!(older.call(None, "feed.list", json!({})).await.unwrap_err()["code"], "unknown_method");
    f.stop().await;
}
