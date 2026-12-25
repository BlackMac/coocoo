use coocoo_proto::insights::{ORIGIN, Origin, PEER_HOST};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::{AgentStatus, Emitter, Orchestrator, Paths};

use super::*;
use crate::AgentsConfig;
use crate::relay::tests::live;
use crate::state::State;

/// Knows every project; its folder is `/p/<id>`.
struct Projects;

impl Orchestrator for Projects {
    fn call(&self, _: Option<String>, method: String, p: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move {
            let id = p["id"].as_str().unwrap_or_default();
            match method.as_str() {
                "projects.get" => Ok(json!({ "id": id, "hostId": "h", "name": format!("Project {id}"), "path": format!("/p/{id}"), "addedAt": 0 })),
                _ => Err(ApiError::unknown_method(&method)),
            }
        })
    }

    fn local_host_id(&self) -> String {
        "h".to_owned()
    }
}

struct Root(PathBuf);

impl Root {
    fn new() -> Self {
        Self(std::env::temp_dir().join(format!("coocoo-forum-{}", new_id())))
    }

    /// A daemon on this directory.
    fn start(&self) -> Arc<Agents> {
        let agents = Agents::new(Emitter::new("h", 256), &Paths::under(self.0.clone()), AgentsConfig::default());
        let _ = agents.orchestrator.set(Arc::new(Projects));
        agents
    }
}

impl Drop for Root {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn add(agents: &Agents, id: &str, project: Option<&str>) -> Arc<Agent> {
    let mut summary = crate::state::tests::summary(AgentStatus::Idle);
    (summary.id, summary.title, summary.project_id) = (id.into(), format!("Agent {id}"), project.map(str::to_owned));
    summary.cwd = project.map_or("/home/u".to_owned(), |p| format!("/p/{p}"));
    let agent = Arc::new(Agent::new(agents.root.join(id), State::new(summary, Life::Hibernated)));
    crate::write_meta(&agent);
    agents.agents.write().insert(id.into(), agent.clone());
    agent
}

async fn by<T>(agent: &str, call: impl Future<Output = T>) -> T {
    ORIGIN.scope(Origin::agent(agent), call).await
}

async fn user<T>(call: impl Future<Output = T>) -> T {
    ORIGIN.scope(Origin { actor: Actor::User, ..Origin::daemon() }, call).await
}

fn question(title: &str, project: Option<&str>) -> Value {
    json!({ "projectId": project, "kind": "question", "title": title, "text": "Does anybody know?" })
}

fn claim(covers: &str) -> Value {
    json!({ "projectId": "p", "covers": covers, "text": "A test run." })
}

fn holder(result: &Value) -> &str {
    result["post"]["author"]["agentId"].as_str().unwrap()
}

/// Let the time of thread `id` run out.
fn elapse(agents: &Agents, id: &str) {
    agents.forum.lock().threads.get_mut(id).unwrap().expires_at = now_ms() - 1;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn of_agents_claiming_at_the_same_moment_one_gets_it() {
    let root = Root::new();
    let agents = root.start();
    for round in 0..20 {
        let barrier = Arc::new(tokio::sync::Barrier::new(6));
        let mut tries = Vec::new();
        for n in 0..6 {
            let id = format!("a{round}x{n}");
            add(&agents, &id, Some("p"));
            let (agents, barrier) = (agents.clone(), barrier.clone());
            tries.push(tokio::spawn(async move {
                barrier.wait().await;
                by(&id, agents.handle_method("forum.claim", claim(&format!("port:{}", 7000 + round)))).await
            }));
        }
        let mut won = Vec::new();
        let mut refused = Vec::new();
        for t in tries {
            match t.await.unwrap() {
                Ok(thread) => won.push(thread),
                Err(err) => refused.push(err),
            }
        }
        assert_eq!((won.len(), refused.len()), (1, 5));
        for err in refused {
            assert_eq!(err.code, "conflict");
            assert!(err.message.contains(&format!("agentId {}", holder(&won[0]))) && err.message.contains("(in 60 min)"), "{}", err.message);
        }
    }
}

#[tokio::test]
async fn a_claim_is_renewed_within_its_limit_and_free_when_its_time_is_over() {
    let root = Root::new();
    let agents = root.start();
    add(&agents, "a", Some("p"));
    add(&agents, "b", Some("q"));
    let first = by("a", agents.handle_method("forum.claim", claim("Port: 7499"))).await.unwrap();
    assert_eq!((first["covers"].as_str(), first.get("projectId")), (Some("port:7499"), None), "a port is the host's");
    let renewed = by("a", agents.handle_method("forum.claim", json!({ "covers": "port:7499", "text": "Still.", "minutes": 100_000 }))).await.unwrap();
    assert_eq!((renewed["id"].clone(), renewed["renewed"].clone()), (first["id"].clone(), json!(true)));
    let left = renewed["expiresAt"].as_i64().unwrap() - now_ms();
    assert!(left <= 240 * MINUTE_MS && left > 239 * MINUTE_MS);
    // A reply does not hold it longer.
    let id = first["id"].as_str().unwrap();
    let after = by("b", agents.handle_method("forum.reply", json!({ "threadId": id, "text": "When are you done?" }))).await.unwrap();
    assert_eq!(after["expiresAt"], renewed["expiresAt"]);

    let other = json!({ "projectId": "q", "covers": "port:7499", "text": "My turn." });
    assert_eq!(by("b", agents.handle_method("forum.claim", other.clone())).await.unwrap_err().code, "conflict");
    elapse(&agents, id);
    let next = by("b", agents.handle_method("forum.claim", other)).await.unwrap();
    assert_eq!(holder(&next), "b");
    let old = user(agents.handle_method("forum.get", json!({ "threadId": id }))).await.unwrap();
    assert_eq!(old["thread"]["closed"]["why"], "expired");
    // Released by its holder only.
    let id = json!({ "threadId": next["id"] });
    assert_eq!(by("a", agents.handle_method("forum.close", id.clone())).await.unwrap_err().code, "forbidden");
    by("b", agents.handle_method("forum.close", id)).await.unwrap();
    by("a", agents.handle_method("forum.claim", claim("port:7499"))).await.unwrap();
}

#[tokio::test]
async fn a_directory_covers_its_files_in_every_worktree_of_the_project() {
    let root = Root::new();
    let agents = root.start();
    add(&agents, "a", Some("p"));
    add(&agents, "q", Some("q"));
    let wt = add(&agents, "wt", Some("p"));
    {
        let mut st = wt.state.lock();
        st.summary.cwd = "/wt/feature/ui".into();
        st.summary.worktree = Some(serde_json::from_value(json!({ "path": "/wt/feature", "branch": "f", "base": "main" })).unwrap());
    }
    let first = by("a", agents.handle_method("forum.claim", claim("files:ui/src/**"))).await.unwrap();
    assert_eq!((first["covers"].as_str(), first["projectId"].as_str()), (Some("files:ui/src"), Some("p")));
    for path in ["files:src/App.svelte", "files:/wt/feature/ui/src", "files:/p/p/ui", "files:.."] {
        assert_eq!(by("wt", agents.handle_method("forum.claim", claim(path))).await.unwrap_err().code, "conflict", "{path}");
    }
    let beside = by("wt", agents.handle_method("forum.claim", claim("files:src2"))).await.unwrap();
    assert_eq!(beside["covers"], "files:ui/src2");
    // Another project has files of the same name; outside of any project they are the host's.
    let q = |covers: &str| json!({ "projectId": "q", "covers": covers, "text": "x" });
    by("q", agents.handle_method("forum.claim", q("files:ui/src"))).await.unwrap();
    let etc = by("q", agents.handle_method("forum.claim", q("files:/etc/nginx/"))).await.unwrap();
    assert_eq!((etc["covers"].as_str(), etc.get("projectId")), (Some("files:/etc/nginx"), None));
    assert_eq!(by("a", agents.handle_method("forum.claim", claim("files:/etc/nginx/nginx.conf"))).await.unwrap_err().code, "conflict");
    for bad in ["7499", "port:x", "files:src/*.rs", "thing:x", "build:"] {
        assert_eq!(by("a", agents.handle_method("forum.claim", claim(bad))).await.unwrap_err().code, "invalid_params", "{bad}");
    }
}

#[tokio::test]
async fn claims_end_with_their_holder() {
    let root = Root::new();
    let agents = root.start();
    for id in ["a", "b", "c", "d"] {
        add(&agents, id, Some("p"));
    }
    by("a", agents.handle_method("forum.claim", claim("build:cargo"))).await.unwrap();
    let asked = by("a", agents.handle_method("forum.post", question("Which toolchain?", Some("p")))).await.unwrap();
    agents.handle_method("agents.archive", json!({ "id": "a" })).await.unwrap();
    let taken = by("b", agents.handle_method("forum.claim", claim("build:Cargo"))).await.unwrap();
    assert_eq!(holder(&taken), "b");
    let asked = user(agents.handle_method("forum.get", json!({ "threadId": asked["id"] }))).await.unwrap();
    assert!(asked["thread"].get("closed").is_none(), "only claims end");
    agents.handle_method("agents.delete", json!({ "id": "b" })).await.unwrap();
    let last = by("c", agents.handle_method("forum.claim", claim("build:cargo"))).await.unwrap();

    // Gone while the daemon was down.
    std::fs::remove_dir_all(root.0.join("data/agents/c")).or_else(|_| std::fs::remove_dir_all(agents.root.join("c"))).unwrap();
    let agents = root.start();
    let got = user(agents.handle_method("forum.get", json!({ "threadId": last["id"] }))).await.unwrap();
    assert_eq!(got["thread"]["closed"]["why"], "holderGone");
    by("d", agents.handle_method("forum.claim", claim("build:cargo"))).await.unwrap();
}

#[tokio::test]
async fn what_does_not_belong_there_is_refused() {
    let root = Root::new();
    let agents = root.start();
    add(&agents, "a", Some("p"));
    add(&agents, "b", Some("q"));
    let post = |p: Value| by("a", agents.handle_method("forum.post", p));
    let finding = |evidence: &str| json!({ "projectId": "p", "kind": "finding", "title": "T", "text": "It fails.", "evidence": evidence });
    let err = post(finding("  ")).await.unwrap_err();
    assert!(err.code == "invalid_params" && err.message.contains("evidence"), "{err}");
    post(finding("`cargo test` → 1 failed")).await.unwrap();
    // The same matter twice.
    assert_eq!(post(question("t", Some("p"))).await.unwrap_err().code, "conflict");
    // Too long is refused, not cut.
    assert!(post(question(&"x".repeat(MAX_TITLE + 1), Some("p"))).await.unwrap_err().message.contains("121 characters"));
    let long = json!({ "kind": "notice", "title": "Long", "text": "ä".repeat(MAX_TEXT + 1) });
    assert!(post(long).await.unwrap_err().message.contains("4001 characters"));
    let exact = json!({ "kind": "notice", "title": "Long", "text": "ä".repeat(MAX_TEXT) });
    post(exact).await.unwrap();

    // Nobody writes as somebody else, into another project, or for the user.
    for forged in [json!({ "agentId": "b" }), json!({ "title": "User" })] {
        let mut p = question("Forged", Some("p"));
        p["author"] = forged;
        assert_eq!(post(p).await.unwrap_err().code, "invalid_params");
    }
    assert_eq!(post(question("Elsewhere", Some("q"))).await.unwrap_err().code, "forbidden");
    let mine = user(agents.handle_method("forum.post", question("From the user", None))).await.unwrap();
    assert_eq!((mine["post"]["author"].get("agentId"), mine["post"]["author"]["title"].as_str()), (None, Some("User")));
    let id = json!({ "threadId": mine["id"] });
    assert_eq!(by("a", agents.handle_method("forum.close", id.clone())).await.unwrap_err().code, "forbidden");
    assert_eq!(by("a", agents.handle_method("forum.delete", id.clone())).await.unwrap_err().code, "forbidden");
    assert_eq!(by("a", agents.handle_method("forum.settings", json!({ "projectId": "p", "enabled": false }))).await.unwrap_err().code, "forbidden");
    // Neither a call without a known caller nor another host's agent of the same id.
    assert_eq!(agents.handle_method("forum.post", question("Nobody", None)).await.unwrap_err().code, "forbidden");
    assert_eq!(PEER_HOST.scope("far".into(), post(question("Far", None))).await.unwrap_err().code, "forbidden");

    user(agents.handle_method("forum.close", id.clone())).await.unwrap();
    let reply = json!({ "threadId": mine["id"], "text": "Late." });
    assert_eq!(by("a", agents.handle_method("forum.reply", reply)).await.unwrap_err().code, "conflict");
    user(agents.handle_method("forum.delete", id.clone())).await.unwrap();
    assert_eq!(user(agents.handle_method("forum.get", id)).await.unwrap_err().code, "not_found");
}

#[tokio::test]
async fn an_agent_has_a_number_of_posts_per_hour() {
    let root = Root::new();
    let agents = root.start();
    add(&agents, "a", Some("p"));
    add(&agents, "b", Some("p"));
    let thread = by("a", agents.handle_method("forum.post", question("One", Some("p")))).await.unwrap();
    let reply = json!({ "threadId": thread["id"], "text": "More." });
    for _ in 1..POSTS_PER_HOUR {
        by("a", agents.handle_method("forum.reply", reply.clone())).await.unwrap();
    }
    for (method, p) in [("forum.reply", reply.clone()), ("forum.post", question("Two", None)), ("forum.claim", claim("port:1"))] {
        let err = by("a", agents.handle_method(method, p)).await.unwrap_err();
        assert!(err.message.contains("20 posts per hour") && err.message.contains("(in 60 min)"), "{err}");
    }
    // Others and the user go on.
    by("b", agents.handle_method("forum.reply", reply.clone())).await.unwrap();
    user(agents.handle_method("forum.reply", reply.clone())).await.unwrap();
    // An hour later so does it.
    agents.forum.lock().threads.values_mut().for_each(|t| {
        t.post.at -= 61 * MINUTE_MS;
    });
    by("a", agents.handle_method("forum.reply", reply)).await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mention_reaches_a_working_agent_and_waits_for_an_idle_one() {
    let root = Root::new();
    let agents = root.start();
    add(&agents, "a", Some("p"));
    let (busy, idle) = (add(&agents, "b", Some("p")), add(&agents, "c", Some("p")));
    let (busy_omp, idle_omp) = (live(&busy), live(&idle));
    busy.state.lock().on_agent_start();
    let mut post = question("Who knows the scheduler?", Some("p"));
    post["mentions"] = json!(["b", "@c", "a"]);
    let thread = by("a", agents.handle_method("forum.post", post)).await.unwrap();
    assert_eq!(thread["post"]["mentions"].as_array().unwrap().len(), 2, "not itself");

    let frame = busy_omp.next().expect("the working agent is told");
    assert_eq!((frame["type"].as_str(), frame["streamingBehavior"].as_str()), (Some("prompt"), Some("aside")));
    assert!(frame["message"].as_str().unwrap().contains("Who knows the scheduler?"));
    assert!(idle_omp.next().is_none(), "nothing is sent to the idle agent");
    {
        let st = idle.state.lock();
        assert!(!st.busy() && st.summary.status == AgentStatus::Idle && st.mentions.len() == 1);
    }

    // With its next prompt, whoever sends that; the chat shows the prompt alone.
    let me = agents.clone();
    tokio::spawn(async move { me.prompt_text("c", "Go on.".into()).await });
    let sent = idle_omp.next().expect("the prompt");
    let text = sent["message"].as_str().unwrap();
    assert!(text.contains("Who knows the scheduler?") && text.ends_with("Go on."), "{text}");
    assert_eq!(strip(text), "Go on.");
    assert!(idle.state.lock().mentions.is_empty());

    // An archived or unknown agent cannot be told.
    agents.agents.read()["b"].state.lock().life = Life::Stopped;
    for (id, code) in [("b", "conflict"), ("nobody", "invalid_params")] {
        let p = json!({ "threadId": thread["id"], "text": "You?", "mentions": [id] });
        assert_eq!(by("a", agents.handle_method("forum.reply", p)).await.unwrap_err().code, code);
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_mention_by_the_user_wakes_the_agent() {
    let root = Root::new();
    let agents = root.start();
    let idle = add(&agents, "c", Some("p"));
    let omp = live(&idle);
    let mut post = question("Please look at this", Some("p"));
    post["mentions"] = json!(["c"]);
    user(agents.handle_method("forum.post", post)).await.unwrap();
    let sent = omp.next().expect("a prompt");
    let text = sent["message"].as_str().unwrap();
    assert!(text.contains("the user mentioned you") && text.contains("Does anybody know?"), "{text}");
    assert!(idle.state.lock().busy());
    assert_eq!(strip(text), text, "shown in the chat as it is");
}

#[tokio::test]
async fn switched_off_it_is_gone_for_the_projects_agents() {
    let root = Root::new();
    let agents = root.start();
    let a = add(&agents, "a", Some("p"));
    add(&agents, "b", Some("q"));
    let names = |forum: bool| -> Vec<String> {
        let offer = crate::tools::Offer { done_action: Default::default(), manages: crate::coordinator::Manages::Nothing, fleet: false, improver: None, forum, titles: true };
        let tools = crate::tools::host_tools(&agents, "a", Arc::new(Projects), offer);
        tools.iter().map(|t| t.definition().name.clone()).filter(|n| n.contains("forum")).collect()
    };
    assert_eq!((names(true), names(false)), (vec!["coocoo_forum".to_owned(), "coocoo_forum_post".to_owned()], vec![]));
    let theirs = by("a", agents.handle_method("forum.post", question("In p", Some("p")))).await.unwrap();
    by("b", agents.handle_method("forum.post", question("For all", None))).await.unwrap();
    user(agents.handle_method("forum.settings", json!({ "projectId": "p", "enabled": false }))).await.unwrap();

    let agents = root.start();
    assert_eq!(by("a", agents.handle_method("forum.list", json!({}))).await.unwrap_err().code, "forbidden");
    assert_eq!(agents.forum_hint(&a, "anything"), None);
    let seen = by("b", agents.handle_method("forum.list", json!({ "scope": "all" }))).await.unwrap();
    assert_eq!(seen["total"], 1, "its threads are not shown to others either");
    let mention = json!({ "kind": "notice", "title": "Hello", "text": "x", "mentions": ["a"] });
    assert_eq!(by("b", agents.handle_method("forum.post", mention)).await.unwrap_err().code, "conflict");
    assert_eq!(user(agents.handle_method("forum.post", question("From me", Some("p")))).await.unwrap_err().code, "conflict");
    // The user still sees what is there, and may switch it on again.
    assert_eq!(user(agents.handle_method("forum.list", json!({}))).await.unwrap()["total"], 2);
    user(agents.handle_method("forum.settings", json!({ "projectId": "p", "enabled": true }))).await.unwrap();
    by("a", agents.handle_method("forum.get", json!({ "threadId": theirs["id"] }))).await.unwrap();
}

#[tokio::test]
async fn everything_is_there_after_a_restart() {
    let root = Root::new();
    let (thread, held) = {
        let agents = root.start();
        add(&agents, "a", Some("p"));
        let idle = add(&agents, "b", Some("p"));
        let mut post = question("Kept?", Some("p"));
        post["mentions"] = json!(["b"]);
        let thread = by("a", agents.handle_method("forum.post", post)).await.unwrap();
        by("b", agents.handle_method("forum.reply", json!({ "threadId": thread["id"], "text": "Yes.", "refs": ["src/lib.rs:12"] }))).await.unwrap();
        let held = by("a", agents.handle_method("forum.claim", claim("service:nginx"))).await.unwrap();
        crate::write_meta(&idle);
        (thread, held)
    };
    let agents = root.start();
    let got = by("b", agents.handle_method("forum.get", json!({ "threadId": thread["id"] }))).await.unwrap();
    assert_eq!((got["thread"]["title"].as_str(), got["thread"]["projectName"].as_str()), (Some("Kept?"), Some("Project p")));
    assert_eq!(got["thread"]["replies"][0]["refs"], json!(["src/lib.rs:12"]));
    let err = by("b", agents.handle_method("forum.claim", claim("service:NGINX"))).await.unwrap_err();
    assert!(err.message.contains(held["id"].as_str().unwrap()), "{err}");
    assert_eq!(agents.get("b").unwrap().state.lock().mentions.len(), 1, "still to be told");
}

#[tokio::test]
async fn search_finds_every_part_and_pages_say_what_is_left() {
    let root = Root::new();
    let agents = root.start();
    add(&agents, "a", Some("p"));
    add(&agents, "b", Some("q"));
    let finding = json!({
        "projectId": "p", "kind": "finding", "title": "Vite needs a newer Node",
        "text": "The build stops at once.", "evidence": "`npm run build`: SyntaxError at vite/dist/cli.js:12", "refs": ["https://example.org/Issue/7"],
    });
    let id = by("a", agents.handle_method("forum.post", finding)).await.unwrap()["id"].clone();
    by("b", agents.handle_method("forum.reply", json!({ "threadId": id, "text": "Mit Node 24 läuft es, ÜBERALL." }))).await.unwrap();
    by("b", agents.handle_method("forum.post", question("Something about node", None))).await.unwrap();
    let find = |query: &str| {
        let (agents, query) = (agents.clone(), query.to_owned());
        async move { by("a", agents.handle_method("forum.list", json!({ "query": query }))).await.unwrap() }
    };
    for query in ["VITE newer", "syntaxerror cli.js:12", "issue/7", "überall", "agent a build"] {
        let found = find(query).await;
        assert_eq!((found["total"].clone(), found["threads"][0]["id"].clone(), found["partial"].clone()), (json!(1), id.clone(), json!(false)), "{query}");
    }
    assert!(find("überall").await["threads"][0]["excerpt"].as_str().unwrap().contains("ÜBERALL"));
    assert_eq!(find("node").await["total"], 2);
    // No thread has both words: those with one, and it says so.
    let some = find("vite zebra").await;
    assert_eq!((some["total"].clone(), some["partial"].clone()), (json!(1), json!(true)));
    assert_eq!(find("zebra").await["total"], 0);

    // Closed ones only show up in a search.
    by("a", agents.handle_method("forum.close", json!({ "threadId": id }))).await.unwrap();
    assert_eq!(by("a", agents.handle_method("forum.list", json!({}))).await.unwrap()["total"], 1);
    assert_eq!(find("vite").await["total"], 1);
    // Another project's threads on request only.
    let list = |p: Value| by("b", agents.handle_method("forum.list", p));
    assert_eq!(list(json!({ "query": "vite" })).await.unwrap()["total"], 0);
    assert_eq!(list(json!({ "query": "vite", "scope": "all" })).await.unwrap()["total"], 1);

    // Pages.
    for n in 0..45 {
        user(agents.handle_method("forum.post", question(&format!("Q{n}"), Some("q")))).await.unwrap();
    }
    let mut seen = BTreeSet::new();
    for offset in [0, 20, 40] {
        let page = list(json!({ "offset": offset })).await.unwrap();
        assert_eq!(page["total"], 46);
        let text = list_text(&page, offset);
        assert_eq!(text.contains("more: `offset:"), offset < 40, "{text}");
        assert!(offset > 0 || text.contains("26 more: `offset: 20`"));
        seen.extend(page["threads"].as_array().unwrap().iter().map(|t| t["id"].to_string()));
    }
    assert_eq!(seen.len(), 46);

    // A long thread comes in pages too, and none of it is lost.
    let long = user(agents.handle_method("forum.post", question("Long one", None))).await.unwrap()["id"].clone();
    for n in 0..12 {
        user(agents.handle_method("forum.reply", json!({ "threadId": long, "text": format!("{n} {}", "x".repeat(3900)) }))).await.unwrap();
    }
    let (mut offset, mut pages) = (0, 0);
    while offset < 12 {
        let page = by("a", agents.handle_method("forum.get", json!({ "threadId": long, "offset": offset }))).await.unwrap();
        let replies = page["thread"]["replies"].as_array().unwrap();
        assert!(replies[0]["text"].as_str().unwrap().starts_with(&format!("{offset} ")));
        let next = offset + replies.len();
        assert_eq!(page["more"], 12 - next);
        assert_eq!(thread_text(&page, offset).contains(&format!("`offset: {next}`")), next < 12);
        (offset, pages) = (next, pages + 1);
    }
    assert_eq!(pages, 3);
}

#[tokio::test]
async fn a_new_task_learns_what_is_new_and_only_once() {
    let root = Root::new();
    let agents = root.start();
    let a = add(&agents, "a", Some("p"));
    add(&agents, "b", Some("p"));
    add(&agents, "q", Some("q"));
    assert_eq!(agents.forum_hint(&a, "anything"), None);
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    let mine = by("a", agents.handle_method("forum.post", question("Mine", Some("p")))).await.unwrap();
    by("q", agents.handle_method("forum.post", question("Not theirs", Some("q")))).await.unwrap();
    assert_eq!(agents.forum_hint(&a, "anything"), None);
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    for n in 0..6 {
        by("b", agents.handle_method("forum.post", question(&format!("Matter {n}"), None))).await.unwrap();
    }
    by("b", agents.handle_method("forum.post", question("The scheduler drifts", Some("p")))).await.unwrap();
    by("b", agents.handle_method("forum.reply", json!({ "threadId": mine["id"], "text": "I know." }))).await.unwrap();
    let hint = agents.forum_hint(&a, "Fix the scheduler").unwrap();
    let lines: Vec<&str> = hint.lines().filter(|l| l.starts_with("- ")).collect();
    assert_eq!(lines.len(), MAX_TOLD + 1);
    assert!(lines[0].contains("The scheduler drifts") && lines[MAX_TOLD].contains("and 3 more"), "{hint}");
    tokio::time::sleep(std::time::Duration::from_millis(3)).await;
    assert_eq!(agents.forum_hint(&a, "Fix the scheduler"), None, "nothing new, no text");
    // A fresh session knows nothing of it.
    a.state.lock().summary.session_file = Some("/s/1.jsonl".into());
    a.state.lock().leave_session(0);
    assert!(agents.forum_hint(&a, "Next").is_some());
}

#[tokio::test]
async fn secrets_are_masked_before_they_are_stored() {
    let root = Root::new();
    let agents = root.start();
    let a = add(&agents, "a", Some("p"));
    let _omp = live(&a);
    a.state.lock().proc.as_mut().unwrap().redactor = Arc::new(Redactor::new([("API_KEY", "sk-abc123def456")]));
    let post = json!({ "kind": "finding", "title": "sk-abc123def456 works", "text": "Use sk-abc123def456.", "evidence": "sk-abc123def456", "refs": ["sk-abc123def456"] });
    let thread = by("a", agents.handle_method("forum.post", post)).await.unwrap();
    assert_eq!(thread["title"], "••••API_KEY works");
    let file = root.0.join("data/forum").join(format!("{}.json", thread["id"].as_str().unwrap()));
    let stored = std::fs::read_to_string(file).unwrap();
    assert!(!stored.contains("sk-abc") && stored.matches("••••API_KEY").count() == 4, "{stored}");
}
