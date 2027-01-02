use std::collections::HashMap;

use coocoo_proto::insights::{ORIGIN, Origin};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::{Emitter, Orchestrator, Paths};

use super::*;
use crate::AgentsConfig;
use crate::relay::tests::{add, temp};
use crate::state::Life;

/// Projects `p` and `q` in git, `n` without, each with a folder of its name below `folders`. What git and GitHub say is set by the test.
#[derive(Default)]
struct Orch {
    here: parking_lot::Mutex<Value>,
    /// By commit; `target` puts the commit's name before it.
    landed: parking_lot::Mutex<HashMap<String, Value>>,
    releases: parking_lot::Mutex<Option<Value>>,
    asked: parking_lot::Mutex<Vec<String>>,
    /// The project git and GitHub were asked about, with each method.
    about: parking_lot::Mutex<Vec<(String, String)>>,
    folders: PathBuf,
}

impl Orchestrator for Orch {
    fn call(&self, _: Option<String>, method: String, p: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move {
            self.asked.lock().push(method.clone());
            if let Some(project) = p["projectId"].as_str() {
                self.about.lock().push((method.clone(), project.to_owned()));
            }
            let project = |id: &str| json!({ "id": id, "hostId": "h", "name": format!("Project {id}"), "path": self.folders.join(id), "addedAt": 0, "git": (id != "n").then(|| json!({ "ahead": 0, "behind": 0, "changed": 0, "worktrees": [] })) });
            match method.as_str() {
                "projects.get" if p["id"] == "gone" => Err(ApiError::not_found("project")),
                "projects.get" => Ok(project(p["id"].as_str().unwrap())),
                "projects.list" => Ok(json!([project("p"), project("n"), project("q")])),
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
    let orch = Arc::new(Orch { folders: root.to_path_buf(), ..Orch::default() });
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

/// `c` leads project `p`.
fn led(agents: &Arc<Agents>) {
    agents.coordinators.lock().push(serde_json::from_value(json!({ "projectId": "p", "agentId": "c", "enabled": true, "time": "07:30", "timezone": "UTC", "maxAgents": 3, "createdAt": 0, "updatedAt": 0 })).unwrap());
    if agents.get("c").is_err() {
        add(agents, "c", "p", Life::Hibernated, |_| {});
        crate::write_meta(&agents.get("c").unwrap());
    }
}

/// An entry of `a` that is in the Feed.
async fn shown(agents: &Arc<Agents>, orch: &Orch, title: &str) -> String {
    orch.lands("c1", merged(12, "m1"));
    let id = added(agents, "a", with(post(title), json!({ "another": true }))).await;
    agents.check_all(true).await;
    id
}

/// Messages left for `id`, on disk (hibernated and without an omp, nobody reads them).
fn left(agents: &Agents, id: &str) -> Vec<String> {
    let list: Vec<Value> = read_json(&agents.get(id).unwrap().dir.join("outbox.json")).unwrap().unwrap_or_default();
    list.iter().map(|e| e["message"].as_str().unwrap().to_owned()).collect()
}

fn comment(id: &str, text: &str) -> Value {
    json!({ "id": id, "text": text })
}

#[tokio::test]
async fn a_comment_goes_to_the_coordinator_and_the_answer_is_new() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    led(&agents);
    let id = shown(&agents, &orch, "Orders on one page").await;
    assert_eq!(page(&agents).await.to[&id].id, "c");
    by(&agents, None, "feed.seen", json!({ "ids": [id] })).await.unwrap();

    let keyed = with(comment(&id, "Nice, but the \u{202e}button is too small"), json!({ "key": "device-1-1" }));
    let entry: FeedEntry = serde_json::from_value(by(&agents, None, "feed.comment", keyed.clone()).await.unwrap()).unwrap();
    assert_eq!((entry.comments[0].to.id.as_str(), entry.comments[0].text.as_str()), ("c", "Nice, but the button is too small"));
    // The client did not hear of it and sends it again.
    by(&agents, None, "feed.comment", keyed).await.unwrap();
    assert_eq!((left(&agents, "c").len(), left(&agents, "a").len(), page(&agents).await.entries[0].comments.len()), (1, 0, 1));
    let sent = left(&agents, "c").remove(0);
    for part in ["[From the user's Feed: a comment", &format!("id {id}, project Project p"), "#12, https://github.com/acme/shop/pull/12", "Orders on one page\nYou see all orders", "(comment device-1-1): Nice, but"] {
        assert!(sent.contains(part), "{part}: {sent}");
    }

    let reply = |comment: &str, text: &str| json!({ "id": id, "comment": comment, "text": text });
    assert_eq!(by(&agents, Some("a"), "feed.reply", reply("device-1-1", "Me!")).await.unwrap_err().code, "forbidden");
    assert_eq!(by(&agents, Some("c"), "feed.reply", reply("other", "What?")).await.unwrap_err().code, "not_found");
    assert!(by(&agents, Some("c"), "feed.reply", reply("device-1-1", "See 192.168.1.5")).await.is_err());
    by(&agents, Some("c"), "feed.reply", reply("device-1-1", "It gets larger.")).await.unwrap();
    let seen = page(&agents).await;
    let answer = &seen.entries[0].comments[0].replies[0];
    assert_eq!((seen.replies, seen.unseen, answer.by.id.as_str()), (1, 0, "c"));
    assert!(seen.new.contains(&answer.id));
    // Also when it is not among the latest.
    assert_eq!(serde_json::from_value::<FeedPage>(by(&agents, None, "feed.list", json!({ "limit": 0 })).await.unwrap()).unwrap().entries.len(), 1);
    by(&agents, None, "feed.seen", json!({ "ids": [id] })).await.unwrap();
    assert_eq!(page(&agents).await.replies, 0);

    // The next one brings along what was said, also about something that was taken back or changed.
    by(&agents, Some("a"), "feed.add", json!({ "id": id, "title": "All orders on one page" })).await.unwrap();
    by(&agents, Some("a"), "feed.withdraw", json!({ "id": id })).await.unwrap();
    by(&agents, None, "feed.comment", comment(&id, "When?")).await.unwrap();
    let sent = left(&agents, "c").remove(1);
    for part in ["All orders on one page", "It was taken back", "- The user, ", "button is too small", "answered, ", "It gets larger."] {
        assert!(sent.contains(part), "{part}: {sent}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn only_the_user_comments_and_only_on_what_is_there() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    led(&agents);
    let waiting = added(&agents, "b", post("Not yet")).await;
    assert_eq!(by(&agents, None, "feed.comment", comment(&waiting, "Hm")).await.unwrap_err().code, "not_found");
    let id = shown(&agents, &orch, "Orders").await;
    for agent in ["a", "c"] {
        assert_eq!(by(&agents, Some(agent), "feed.comment", comment(&id, "Great work")).await.unwrap_err().code, "forbidden");
    }
    // Nobody says who they are.
    assert_eq!(agents.feed_method("feed.comment", comment(&id, "Great work")).await.unwrap_err().code, "forbidden");
    for bad in [comment(&id, " \n "), comment(&id, &"x".repeat(4001)), with(comment(&id, "x"), json!({ "key": "../../evil" }))] {
        assert!(by(&agents, None, "feed.comment", bad).await.is_err());
    }
    assert!(left(&agents, "c").is_empty() && page(&agents).await.entries.iter().all(|e| e.comments.is_empty()));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn without_a_coordinator_the_author_gets_it_and_with_nobody_it_is_refused() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    let id = shown(&agents, &orch, "Orders").await;
    assert_eq!(page(&agents).await.to[&id].id, "a");
    by(&agents, None, "feed.comment", comment(&id, "Like it")).await.unwrap();
    assert!(left(&agents, "a")[0].contains("because you wrote the entry"));
    agents.handle_method("agents.archive", json!({ "id": "a" })).await.unwrap();
    assert!(page(&agents).await.to.is_empty());
    assert_eq!(by(&agents, None, "feed.comment", comment(&id, "Hello?")).await.unwrap_err().code, "conflict");
    assert_eq!(page(&agents).await.entries[0].comments.len(), 1, "it stays with whoever wrote it");
    // Switched off is as none.
    led(&agents);
    assert_eq!(page(&agents).await.to[&id].id, "c");
    agents.coordinators.lock()[0].enabled = false;
    assert!(page(&agents).await.to.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_comment_survives_a_crash_and_arrives_once() {
    let dir = temp();
    let id = {
        let (agents, orch) = host(&dir);
        led(&agents);
        let id = shown(&agents, &orch, "Orders").await;
        by(&agents, None, "feed.comment", with(comment(&id, "One"), json!({ "key": "device-1-1" }))).await.unwrap();
        // It dies before it could note that the message was left, and with another one just stored.
        let mut feed = agents.feed.lock();
        let mut stored = feed.entries[&id].clone();
        stored.entry.comments.push(FeedComment { id: "device-1-2".into(), text: "Two".into(), ..stored.entry.comments[0].clone() });
        stored.handing = vec!["device-1-1".into(), "device-1-2".into()];
        feed.put(stored).unwrap();
        drop(feed);
        id
    };
    let (agents, _) = host(&dir);
    led(&agents);
    agents.comments_after_restart();
    agents.comments_after_restart();
    let sent = left(&agents, "c");
    assert_eq!((sent.len(), agents.feed.lock().entries[&id].handing.len()), (2, 0), "{sent:?}");
    assert!(sent[1].contains("(comment device-1-2): Two"));

    // Nobody is left when it is to go out: it says so, and goes out when it is sent again.
    agents.handle_method("agents.archive", json!({ "id": "a" })).await.unwrap();
    agents.coordinators.lock()[0].enabled = false;
    {
        let mut feed = agents.feed.lock();
        let mut stored = feed.entries[&id].clone();
        stored.entry.comments[1].to = AgentRef { id: "a".into(), title: "A".into(), host_id: None };
        stored.handing = vec!["device-1-2".into()];
        feed.put(stored).unwrap();
    }
    agents.comments_after_restart();
    assert!(page(&agents).await.entries[0].comments[1].undelivered);
    agents.coordinators.lock()[0].enabled = true;
    agents.get("c").unwrap().state.lock().outbox = Default::default();
    by(&agents, None, "feed.comment", with(comment(&id, "Two"), json!({ "key": "device-1-2" }))).await.unwrap();
    let there = page(&agents).await.entries.remove(0).comments.remove(1);
    assert_eq!((there.undelivered, there.to.id.as_str(), left(&agents, "c").len()), (false, "c", 1));
    let _ = std::fs::remove_dir_all(dir);
}

/// `a` is listed under `p` and works in the folder of `q`.
fn elsewhere(agents: &Agents, root: &Path) {
    std::fs::create_dir_all(root.join("q/src")).unwrap();
    agents.get("a").unwrap().state.lock().summary.cwd = root.join("q/src").to_string_lossy().into_owned();
}

fn project_of(agents: &Agents, id: &str) -> (String, String) {
    let entry = agents.feed.lock().entries[id].entry.clone();
    (entry.project_id, entry.project_name)
}

fn to(id: &str, project: &str) -> Value {
    json!({ "id": id, "projectId": project })
}

#[tokio::test]
async fn work_in_the_folder_of_another_project_belongs_there() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    elsewhere(&agents, &dir);
    by(&agents, None, "feed.setRule", json!({ "projectId": "p", "rule": "done" })).await.unwrap();
    orch.about.lock().clear();
    let id = added(&agents, "a", post("A model of the boiler")).await;
    assert_eq!(project_of(&agents, &id), ("q".into(), "Project q".into()));
    // Commit, pin and rule are of that project: `p` would have shown it at once.
    assert!(titles(&agents).await.is_empty());
    assert!(orch.about.lock().iter().all(|(_, project)| project == "q"), "{:?}", orch.about.lock());
    // Its agent finds it, changes it and takes it back; the others of `p` have nothing to do with it.
    let mine = by(&agents, Some("a"), "feed.mine", json!({})).await.unwrap();
    assert_eq!(mine["waiting"][0]["id"], json!(id));
    by(&agents, Some("a"), "feed.add", json!({ "id": id, "title": "The boiler as a model" })).await.unwrap();
    assert_eq!(by(&agents, Some("b"), "feed.withdraw", json!({ "id": id })).await.unwrap_err().code, "not_found");
    orch.lands("c1", merged(1, "m1"));
    agents.check_all(false).await;
    assert_eq!(titles(&agents).await, ["The boiler as a model"]);
    by(&agents, Some("a"), "feed.withdraw", json!({ "id": id })).await.unwrap();
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn what_the_user_moves_stays_as_it_is_under_the_other_project() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    led(&agents);
    agents.coordinators.lock()[0].project_id = "q".into();
    agents.get("c").unwrap().state.lock().summary.project_id = Some("q".into());
    std::fs::write(dir.join("a.svg"), "<svg viewBox='0 0 40 20'></svg>").unwrap();
    // Lately: older ones are not looked at for a revert.
    orch.lands("c1", with(merged(12, "m1"), json!({ "mergedAt": now_ms() })));
    let id = added(&agents, "a", with(post("A model of the boiler"), json!({ "images": [{ "path": "a.svg", "alt": "The model" }] }))).await;
    agents.check_all(true).await;
    by(&agents, None, "feed.seen", json!({ "ids": [id] })).await.unwrap();
    by(&agents, None, "feed.comment", with(comment(&id, "Nice"), json!({ "key": "device-1-1" }))).await.unwrap();
    // Nothing of it waits for the rule of the new project.
    by(&agents, None, "feed.setRule", json!({ "projectId": "q", "rule": "live" })).await.unwrap();
    let before = page(&agents).await.entries.remove(0);
    let moved: FeedEntry = serde_json::from_value(by(&agents, None, "feed.move", to(&id, "q")).await.unwrap()).unwrap();
    assert_eq!(moved, FeedEntry { project_id: "q".into(), project_name: "Project q".into(), ..before });
    drop((agents, orch));

    let (agents, orch) = host(&dir);
    led(&agents);
    agents.coordinators.lock()[0].project_id = "q".into();
    agents.get("c").unwrap().state.lock().summary.project_id = Some("q".into());
    let seen = page(&agents).await;
    assert_eq!((&seen.entries[0], seen.unseen, seen.moves, seen.to[&id].id.as_str()), (&moved, 0, true, "c"), "also after a restart");
    // A comment goes to who leads it now, and that one answers.
    by(&agents, None, "feed.comment", with(comment(&id, "Can it turn?"), json!({ "key": "device-1-2" }))).await.unwrap();
    let sent = left(&agents, "c").remove(0);
    assert!(sent.contains("project Project q") && sent.contains("by “Agent a” in another project"), "{sent}");
    let reply = |comment: &str| json!({ "id": id, "comment": comment, "text": "Soon." });
    by(&agents, Some("c"), "feed.reply", reply("device-1-2")).await.unwrap();
    // The first comment went to its author, who still answers it, but not the other one.
    by(&agents, Some("a"), "feed.reply", reply("device-1-1")).await.unwrap();
    assert_eq!(by(&agents, Some("a"), "feed.reply", reply("device-1-2")).await.unwrap_err().code, "forbidden");

    // Who leads the project gets no hand on the entry itself; its author and those of `p` keep theirs.
    let change = |title: &str| json!({ "id": id, "title": title });
    for p in [("feed.add", change("Mine now")), ("feed.withdraw", json!({ "id": id }))] {
        assert_eq!(by(&agents, Some("c"), p.0, p.1).await.unwrap_err().code, "forbidden");
    }
    by(&agents, Some("a"), "feed.add", change("The boiler as a model")).await.unwrap();
    assert_eq!(project_of(&agents, &id).0, "q", "changing it does not take it back");
    assert_eq!(by(&agents, Some("a"), "feed.mine", json!({})).await.unwrap()["shown"][0]["project"], "Project q");
    assert_eq!(by(&agents, Some("b"), "feed.add", post("The boiler as a model")).await.unwrap_err().code, "conflict", "told already");

    // Whether it was reverted is asked where it was made.
    orch.lands("c1", with(merged(12, "m1"), json!({ "reverted": true })));
    orch.about.lock().clear();
    agents.check_all(true).await;
    assert!(page(&agents).await.entries[0].taken_back_at.is_some());
    assert!(orch.about.lock().iter().all(|(_, project)| project == "p"), "{:?}", orch.about.lock());
    by(&agents, None, "feed.move", to(&id, "p")).await.unwrap();
    assert!(agents.feed.lock().entries[&id].source.project.is_none(), "back where it was made");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn only_the_user_moves_and_only_what_is_there() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    let id = added(&agents, "a", post("Orders")).await;
    assert_eq!(by(&agents, None, "feed.move", to(&id, "q")).await.unwrap_err().code, "not_found", "it still waits");
    orch.lands("c1", merged(1, "m1"));
    agents.check_all(false).await;
    assert_eq!(by(&agents, Some("a"), "feed.move", to(&id, "q")).await.unwrap_err().code, "forbidden");
    assert_eq!(agents.feed_method("feed.move", to(&id, "q")).await.unwrap_err().code, "forbidden");
    assert_eq!(by(&agents, None, "feed.move", to(&id, "gone")).await.unwrap_err().code, "not_found");
    assert_eq!(project_of(&agents, &id).0, "p");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_value_of_the_new_project_is_hidden() {
    let dir = temp();
    let (agents, orch) = host(&dir);
    for (project, name, value) in [("q", "API_KEY", "hunter2-hunter2"), ("p", "OLD_KEY", "swordfish-123")] {
        agents.handle_method("secrets.set", json!({ "projectId": project, "name": name, "value": value })).await.unwrap();
    }
    elsewhere(&agents, &dir);
    // Written in `q` by an agent of `p`: nothing of either.
    let id = added(&agents, "a", with(post("Orders"), json!({ "text": "hunter2-hunter2 and swordfish-123" }))).await;
    let text = agents.feed.lock().entries[&id].entry.text.clone().unwrap();
    assert!(!text.contains("hunter2") && !text.contains("swordfish"), "{text}");
    // Written before, for `p` alone.
    let of_p = added(&agents, "b", with(post("Invoices"), json!({ "text": "hunter2-hunter2", "another": true }))).await;
    orch.lands("c1", merged(1, "m1"));
    agents.check_all(false).await;
    let entry: FeedEntry = serde_json::from_value(by(&agents, None, "feed.move", to(&of_p, "q")).await.unwrap()).unwrap();
    assert!(!entry.text.unwrap().contains("hunter2"));
    let _ = std::fs::remove_dir_all(dir);
}
