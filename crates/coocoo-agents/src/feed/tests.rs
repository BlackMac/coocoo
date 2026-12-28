use std::collections::HashMap;

use coocoo_proto::insights::{ORIGIN, Origin};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::{Emitter, Orchestrator, Paths};

use super::*;
use crate::AgentsConfig;
use crate::relay::tests::{add, temp};
use crate::state::Life;

/// Project `p` in git, `n` without. What git and GitHub say is set by the test.
#[derive(Default)]
struct Orch {
    here: parking_lot::Mutex<Value>,
    /// By commit; `target` puts the commit's name before it.
    landed: parking_lot::Mutex<HashMap<String, Value>>,
    releases: parking_lot::Mutex<Option<Value>>,
    asked: parking_lot::Mutex<Vec<String>>,
}

impl Orchestrator for Orch {
    fn call(&self, _: Option<String>, method: String, p: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move {
            self.asked.lock().push(method.clone());
            let project = |id: &str| json!({ "id": id, "hostId": "h", "name": format!("Project {id}"), "path": "/tmp", "addedAt": 0, "git": (id != "n").then(|| json!({ "ahead": 0, "behind": 0, "changed": 0, "worktrees": [] })) });
            match method.as_str() {
                "projects.get" if p["id"] == "gone" => Err(ApiError::not_found("project")),
                "projects.get" => Ok(project(p["id"].as_str().unwrap())),
                "projects.list" => Ok(json!([project("p"), project("n")])),
                "git.releases" if p["projectId"] == "n" => Ok(json!({ "git": false })),
                "git.releases" => self.releases.lock().clone().ok_or_else(|| ApiError::unavailable("gh is not logged in")),
                "git.change" => {
                    let mut here = self.here.lock().clone();
                    if p["commit"].is_string() {
                        here["commit"] = p["commit"].clone();
                    }
                    Ok(here)
                }
                "git.pin" => Ok(json!({})),
                "git.landed" => {
                    let known = self.landed.lock();
                    let target = p["target"].as_str().map(|t| format!("{t}:")).unwrap_or_default();
                    let of = |c: &Value| {
                        let mut l = known.get(&format!("{target}{}", c["commit"].as_str().unwrap())).cloned().unwrap_or_else(|| json!({}));
                        l["id"] = c["id"].clone();
                        l
                    };
                    Ok(json!(p["changes"].as_array().unwrap().iter().map(of).collect::<Vec<_>>()))
                }
                _ => Err(ApiError::unknown_method(&method)),
            }
        })
    }

    fn local_host_id(&self) -> String {
        "h".to_owned()
    }
}

impl Orch {
    fn at(&self, commit: &str, branch: &str) {
        *self.here.lock() = json!({ "commit": commit, "branch": branch, "main": branch == "main", "dirty": false });
    }

    fn lands(&self, commit: &str, landing: Value) {
        self.landed.lock().insert(commit.to_owned(), landing);
    }
}

fn host(root: &Path) -> (Arc<Agents>, Arc<Orch>) {
    let agents = Agents::new(Emitter::new("h", 4096), &Paths::under(root.to_path_buf()), AgentsConfig::default());
    let orch = Arc::new(Orch::default());
    *orch.releases.lock() = Some(json!({ "git": true, "remote": true, "github": true, "latest": null }));
    orch.at("c1", "one");
    let _ = agents.orchestrator.set(orch.clone());
    if agents.get("a").is_err() {
        for (id, project) in [("a", "p"), ("b", "p"), ("n", "n")] {
            add(&agents, id, project, Life::Hibernated, |s| s.summary.cwd = root.to_string_lossy().into_owned());
            crate::write_meta(&agents.get(id).unwrap());
        }
    }
    (agents, orch)
}

async fn by(agents: &Arc<Agents>, agent: Option<&str>, method: &str, p: Value) -> ApiResult<Value> {
    let origin = match agent {
        Some(id) => Origin::agent(id),
        None => Origin { actor: Actor::User, device: None, client_id: None, agent_id: None, fleet: false, improver: None },
    };
    ORIGIN.scope(origin, agents.feed_method(method, p)).await
}

fn post(title: &str) -> Value {
    json!({ "kind": "feature", "title": title, "text": "You see all orders of a customer on one page." })
}

fn with(mut value: Value, more: Value) -> Value {
    value.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    value
}

async fn added(agents: &Arc<Agents>, agent: &str, p: Value) -> String {
    by(agents, Some(agent), "feed.add", p).await.unwrap()["id"].as_str().unwrap().to_owned()
}

async fn page(agents: &Arc<Agents>) -> FeedPage {
    serde_json::from_value(by(agents, None, "feed.list", json!({})).await.unwrap()).unwrap()
}

async fn titles(agents: &Arc<Agents>) -> Vec<String> {
    page(agents).await.entries.into_iter().map(|e| e.title).collect()
}

fn merged(number: u64, commit: &str) -> Value {
    json!({ "commit": commit, "mergedAt": 5000, "pr": format!("https://github.com/acme/shop/pull/{number}") })
}

#[tokio::test]
async fn it_waits_for_the_merge_also_over_a_restart_and_without_its_agent() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    let id = added(&agents, "a", post("Orders on one page")).await;
    agents.check_all(true).await;
    assert!(titles(&agents).await.is_empty());
    let mine = by(&agents, Some("b"), "feed.mine", json!({})).await.unwrap();
    assert_eq!((&mine["waiting"][0]["id"], &mine["rule"]), (&json!(id), &json!("merged")));
    drop(agents);

    let (agents, orch2) = host(&dir);
    drop(orch);
    agents.agents.write().remove("a");
    orch2.lands("c1", merged(12, "m1"));
    agents.check_all(false).await;
    let e = page(&agents).await.entries.remove(0);
    assert_eq!((e.at, e.by, e.reference.as_deref(), e.url.as_deref()), (5000, FeedRule::Merged, Some("#12"), Some("https://github.com/acme/shop/pull/12")));
    assert_eq!((e.change.as_deref(), e.host_id.as_str(), e.project_name.as_str()), (Some("https://github.com/acme/shop/pull/12"), "h", "Project p"));
    // Once, however often somebody looks and Coocoo starts.
    agents.check_all(true).await;
    drop(agents);
    let (agents, _) = host(&dir);
    agents.check_all(true).await;
    assert_eq!(titles(&agents).await, ["Orders on one page"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_closed_pull_request_shows_nothing() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    added(&agents, "a", post("Orders on one page")).await;
    orch.lands("c1", json!({ "dropped": true, "pr": "https://github.com/acme/shop/pull/12" }));
    agents.check_all(false).await;
    assert!(agents.feed.lock().entries.is_empty());
    assert!(std::fs::read_dir(agents.feed.lock().dir.join("entries")).unwrap().count() == 0);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn one_matter_is_one_entry() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    let id = added(&agents, "a", post("Orders on one page")).await;
    let again = by(&agents, Some("b"), "feed.add", post("ORDERS on one page")).await.unwrap_err();
    assert!(again.code == "conflict" && again.message.contains(&id), "{again}");
    // The same branch: changed, or said to be something else. Lines may come beside a post.
    let same = by(&agents, Some("a"), "feed.add", post("All orders at a glance")).await.unwrap_err();
    assert!(same.message.contains("another"), "{same}");
    added(&agents, "a", with(post("Printing"), json!({ "another": true }))).await;
    added(&agents, "a", json!({ "kind": "small", "title": "Umlauts in names are printed" })).await;
    orch.at("c2", "one");
    let changed = by(&agents, Some("b"), "feed.add", json!({ "id": id, "title": "All orders at a glance" })).await.unwrap();
    assert_eq!(changed["id"], json!(id));
    // It waits for the commit of now, and what was not given stayed.
    orch.lands("c1", merged(1, "m1"));
    agents.check_all(false).await;
    assert_eq!(page(&agents).await.entries.len(), 2);
    orch.lands("c2", merged(2, "m2"));
    agents.check_all(false).await;
    let shown = page(&agents).await;
    let e = shown.entries.iter().find(|e| e.id == id).unwrap();
    assert_eq!((e.title.as_str(), e.text.as_deref()), ("All orders at a glance", Some("You see all orders of a customer on one page.")));
    assert_eq!(shown.unseen, 2, "lines are not counted");
    // Improved after it was shown: the same entry, where it was, and not new again.
    by(&agents, None, "feed.seen", json!({ "ids": [id] })).await.unwrap();
    let at = e.at;
    by(&agents, Some("a"), "feed.add", json!({ "id": id, "text": "Now also with prices." })).await.unwrap();
    let e = page(&agents).await.entries.into_iter().find(|e| e.id == id).unwrap();
    assert_eq!((e.at, e.text.as_deref(), e.seen_at.is_some()), (at, Some("Now also with prices."), true));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_release_counts_when_coocoo_sees_it() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    *orch.releases.lock() = Some(json!({ "git": true, "remote": true, "github": true, "latest": { "version": "1.0.0", "at": now_ms() } }));
    added(&agents, "a", post("Orders on one page")).await;
    orch.lands("c1", merged(1, "m1"));
    agents.check_all(false).await;
    assert!(titles(&agents).await.is_empty(), "merged is not released");
    let before = now_ms();
    orch.lands("c1", with(merged(1, "m1"), json!({ "release": { "version": "1.1.0", "url": "https://example.com/1.1.0" } })));
    agents.check_all(false).await;
    let e = page(&agents).await.entries.remove(0);
    assert!(e.at >= before);
    assert_eq!((e.by, e.reference.as_deref(), e.url.as_deref()), (FeedRule::Released, Some("1.1.0"), Some("https://example.com/1.1.0")));
    assert_eq!(e.change.as_deref(), Some("https://github.com/acme/shop/pull/1"));
    // Reverted in the main branch, the release still has it.
    orch.lands("c1", with(merged(1, "m1"), json!({ "reverted": true, "release": { "version": "1.1.0", "url": "x" } })));
    agents.check_all(true).await;
    assert_eq!(page(&agents).await.entries[0].taken_back_at, None);
    orch.lands("c1", with(merged(1, "m1"), json!({ "reverted": true })));
    agents.check_all(true).await;
    assert!(page(&agents).await.entries[0].taken_back_at.is_some());
    orch.lands("c1", with(merged(1, "m1"), json!({ "release": { "version": "1.1.0", "url": "x" } })));
    agents.check_all(true).await;
    assert_eq!(page(&agents).await.entries[0].taken_back_at, None, "it is back");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn nothing_appears_while_the_rule_is_unknown() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    *orch.releases.lock() = None;
    added(&agents, "a", post("Orders on one page")).await;
    orch.lands("c1", merged(1, "m1"));
    agents.check_all(false).await;
    assert!(titles(&agents).await.is_empty());
    let rules: Vec<FeedProject> = serde_json::from_value(by(&agents, None, "feed.projects", json!({})).await.unwrap()).unwrap();
    assert_eq!((rules[0].rule, rules[1].rule), (FeedRule::Done, FeedRule::Merged));
    assert!(rules[1].why.contains("wait"), "{}", rules[1].why);
    by(&agents, None, "feed.setRule", json!({ "projectId": "p", "rule": "merged" })).await.unwrap();
    agents.check_all(false).await;
    assert_eq!(titles(&agents).await.len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn live_is_what_somebody_brought_there_and_checked() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    by(&agents, None, "feed.setRule", json!({ "projectId": "p", "rule": "live" })).await.unwrap();
    added(&agents, "a", post("Orders on one page")).await;
    orch.at("c2", "two");
    added(&agents, "b", post("Printing")).await;
    orch.lands("c1", merged(1, "m1"));
    orch.lands("c2", merged(2, "m2"));
    agents.check_all(false).await;
    assert!(titles(&agents).await.is_empty(), "merged is not live");
    assert!(by(&agents, Some("b"), "feed.live", json!({ "checked": "" })).await.is_err());
    // The build that went live has the first one only.
    orch.lands("m1:c1", json!({ "commit": "m1" }));
    orch.at("m1", "main");
    let said = by(&agents, Some("b"), "feed.live", json!({ "checked": "Opened the shop and saw the orders." })).await.unwrap();
    assert_eq!((&said["shown"], &said["waiting"]), (&json!(["Orders on one page"]), &json!(["Printing"])));
    let e = page(&agents).await.entries.remove(0);
    assert_eq!((e.by, e.reference.as_deref()), (FeedRule::Live, Some("#1")));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn without_git_its_agent_says_so() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    let said = by(&agents, Some("n"), "feed.add", post("The heating plan is ready")).await.unwrap();
    assert_eq!(said["shown"], true);
    assert!(!orch.asked.lock().iter().any(|m| m == "git.change"));
    let id = said["id"].as_str().unwrap();
    by(&agents, Some("n"), "feed.withdraw", json!({ "id": id })).await.unwrap();
    assert!(page(&agents).await.entries[0].taken_back_at.is_some());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn what_is_refused() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    let try_it = |p: Value| by(&agents, Some("a"), "feed.add", p);
    for (p, why) in [
        (json!({ "title": "x" }), "kind"),
        (json!({ "kind": "feature", "title": "x" }), "text"),
        (post(&"x".repeat(81)), "80"),
        (with(json!({ "kind": "small", "title": "x" }), json!({ "text": "more" })), "one line"),
        (with(post("x"), json!({ "table": { "head": ["a", "b"], "rows": [["1"]] } })), "table"),
        (with(post("x"), json!({ "images": [{ "path": "nope.png", "alt": "Orders" }] })), "nope.png"),
        (with(post("x"), json!({ "text": "Open http://192.168.7.20:8080/ now." })), "192.168.7.20"),
        (with(post("x"), json!({ "pr": "https://example.com/1" })), "pull request"),
    ] {
        let refused = try_it(p).await.unwrap_err();
        assert!(refused.message.contains(why), "{refused}");
    }
    *orch.here.lock() = json!({ "commit": "c1", "branch": "main", "main": true, "dirty": true });
    assert!(try_it(post("x")).await.unwrap_err().message.contains("commit"));
    try_it(with(post("x"), json!({ "commit": "c9" }))).await.unwrap();
    // Agents write, the user reads; neither does the other's part.
    assert_eq!(by(&agents, None, "feed.add", post("y")).await.unwrap_err().code, "forbidden");
    for method in ["feed.list", "feed.setRule", "feed.seen"] {
        assert_eq!(by(&agents, Some("a"), method, json!({})).await.unwrap_err().code, "forbidden");
    }
    assert!(by(&agents, Some("n"), "feed.withdraw", json!({ "id": agents.feed.lock().entries.keys().next().unwrap().clone() })).await.is_err(), "another project's");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn pictures_come_from_the_entry_only_and_go_with_it() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    std::fs::write(dir.join("a.svg"), "<svg viewBox='0 0 40 20'></svg>").unwrap();
    let id = added(&agents, "a", with(post("Orders"), json!({ "images": [{ "path": "a.svg", "alt": "The page" }] }))).await;
    let name = agents.feed.lock().entries[&id].entry.images[0].name.clone();
    let get = |name: &str| by(&agents, None, "feed.image", json!({ "id": id, "name": name }));
    assert!(get(&name).await.is_err(), "it still waits");
    orch.lands("c1", merged(1, "m1"));
    agents.check_all(false).await;
    assert_eq!(get(&name).await.unwrap()["mime"], "image/svg+xml");
    assert!(get("../../settings.json").await.is_err());
    by(&agents, Some("a"), "feed.add", json!({ "id": id, "images": [] })).await.unwrap();
    assert!(get(&name).await.is_err());
    assert_eq!(std::fs::read_dir(agents.feed.lock().dir.join("images").join(&id)).unwrap().count(), 0);
    // Numbers of a path are no address, words of a drawing can be one.
    for (svg, fine) in [("<svg><path d='M10.5.3.2'/></svg>", true), ("<svg><text>See 10.5.3.2</text></svg>", false)] {
        std::fs::write(dir.join("a.svg"), svg).unwrap();
        let changed = by(&agents, Some("a"), "feed.add", json!({ "id": id, "images": [{ "path": "a.svg", "alt": "The page" }] })).await;
        assert_eq!(changed.is_ok(), fine, "{changed:?}");
    }
    let _ = std::fs::remove_dir_all(dir);
}
