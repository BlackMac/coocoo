use std::sync::atomic::{AtomicU16, Ordering};

use coocoo_proto::insights::{ORIGIN, Origin};
use coocoo_proto::{Emitter, Orchestrator, Paths};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::AgentsConfig;
use crate::relay::tests::{add, temp};
use crate::state::Life;

/// Project `p` in a folder nothing runs in, with these `devUrls`.
#[derive(Default)]
struct Orch {
    urls: parking_lot::Mutex<Vec<String>>,
    pictures: AtomicU16,
}

impl Orchestrator for Orch {
    fn call(&self, _: Option<String>, method: String, _: Value) -> BoxFuture<'_, ApiResult<Value>> {
        let project = json!({ "id": "p", "hostId": "h", "name": "Shop", "path": "/nowhere/shop", "addedAt": 0, "devUrls": *self.urls.lock() });
        Box::pin(async move {
            match method.as_str() {
                "projects.get" => Ok(project),
                "projects.list" => Ok(json!([project])),
                "browser.picture" => {
                    self.pictures.fetch_add(1, Ordering::Relaxed);
                    Ok(json!({ "data": "aGk=" }))
                }
                _ => Err(ApiError::unknown_method(&method)),
            }
        })
    }

    fn local_host_id(&self) -> String {
        "h".to_owned()
    }
}

/// A server on 127.0.0.1 that answers everything with this; it ends with the handle.
struct Server(u16, tokio::task::JoinHandle<()>);

impl Server {
    async fn new(answer: &'static str) -> Self {
        Self::on(0, answer).await
    }

    async fn on(port: u16, answer: &'static str) -> Self {
        let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let port = listener.local_addr().unwrap().port();
        Self(port, tokio::spawn(async move {
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let _ = socket.read(&mut [0; 4096]).await;
                let _ = socket.write_all(answer.as_bytes()).await;
            }
        }))
    }

    fn url(&self, rest: &str) -> String {
        format!("http://127.0.0.1:{}{rest}", self.0)
    }

    async fn stop(self) {
        self.1.abort();
        let _ = self.1.await;
    }
}

const PAGE: &str = "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<title>Orders</title>";
const JSON: &str = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}";
const LOGIN: &str = "HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n";

fn setup() -> (Arc<Agents>, Arc<Orch>, PathBuf) {
    let root = temp();
    let agents = start(&root);
    let orch = Arc::new(Orch::default());
    let _ = agents.orchestrator.set(orch.clone());
    add(&agents, "a", "p", Life::Hibernated, |_| {});
    (agents, orch, root)
}

fn start(root: &Path) -> Arc<Agents> {
    Agents::new(Emitter::new("h", 4096), &Paths::under(root.to_path_buf()), AgentsConfig::default())
}

async fn agent(agents: &Arc<Agents>, method: &str, p: Value) -> ApiResult<Value> {
    ORIGIN.scope(Origin::agent("a"), agents.dispatch(method, p)).await
}

async fn list(agents: &Arc<Agents>) -> Vec<RunningPage> {
    agents.check_pages().await;
    agents.pages_now()
}

#[tokio::test]
async fn an_agent_shows_a_page_until_it_ends() {
    let (agents, orch, root) = setup();
    let server = Server::new(PAGE).await;
    let port = server.0;
    let done = agent(&agents, "pages.show", json!({ "name": " New\nshop ", "url": server.url("/a") })).await.unwrap();
    assert!(tool_text(&done).contains("only on this computer"), "{done}");
    let pages = list(&agents).await;
    assert_eq!((pages.len(), pages[0].name.as_str(), pages[0].reach, pages[0].kind), (1, "New shop", PageReach::Host, PageKind::Preview));
    assert_eq!(pages[0].agent.as_ref().unwrap().id, "a");
    // The same address again is the same page.
    let again = agent(&agents, "pages.show", json!({ "name": "Shop, second try", "url": server.url("/a") })).await.unwrap();
    assert_eq!(again["id"], done["id"]);
    let pages = list(&agents).await;
    assert_eq!((pages.len(), pages[0].name.as_str()), (1, "Shop, second try"));
    while agents.pages_now()[0].picture.is_none() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    let id = json!({ "id": done["id"] });
    assert_eq!(agents.dispatch("pages.image", id.clone()).await.unwrap()["data"], "aGk=");
    assert!(orch.pictures.load(Ordering::Relaxed) >= 1);

    server.stop().await;
    assert!(list(&agents).await.is_empty());
    assert_eq!(agent(&agents, "pages.mine", json!({})).await.unwrap()[0]["answers"], false);
    // It comes back, also after a restart of Coocoo.
    let server = Server::on(port, PAGE).await;
    let after = start(&root);
    let _ = after.orchestrator.set(orch);
    assert_eq!(list(&after).await[0].name, "Shop, second try");
    add(&after, "a", "p", Life::Hibernated, |_| {});
    agent(&after, "pages.withdraw", id).await.unwrap();
    assert!(list(&after).await.is_empty() && std::fs::read_dir(root.join("data/pages")).unwrap().next().is_none());
    server.stop().await;
}

#[tokio::test]
async fn only_pages_of_this_computer_without_secrets_are_taken() {
    let (agents, orch, _root) = setup();
    let (page, data, login) = (Server::new(PAGE).await, Server::new(JSON).await, Server::new(LOGIN).await);
    let show = |url: String| agent(&agents, "pages.show", json!({ "name": "x", "url": url }));
    for (url, why) in [
        (page.url("/#token=abc"), "token"),
        ("http://me:pw@127.0.0.1:1/".to_owned(), "login"),
        ("http://192.0.2.1/".to_owned(), "no address of this computer"),
        ("http://127.0.0.1:1/".to_owned(), "nobody listens"),
        (data.url("/"), "does not answer with a page"),
    ] {
        let err = show(url.clone()).await.unwrap_err().message;
        assert!(err.contains(why), "{url}: {err}");
    }
    assert!(agents.pages.lock().stored.shown.is_empty());
    // A page behind a login is one when its agent says so, not when Coocoo finds it.
    show(login.url("/")).await.unwrap();
    *orch.urls.lock() = vec![page.url("/"), data.url("/"), page.url("/?token=abc"), login.url("/")];
    let pages = list(&agents).await;
    let names: Vec<_> = pages.iter().map(|p| (p.name.as_str(), p.kind)).collect();
    assert!(names.len() == 2 && names.contains(&("x", PageKind::Preview)) && names.contains(&("Orders", PageKind::App)), "{names:?}");
    // The list is the user's.
    assert_eq!(agent(&agents, "pages.list", json!({})).await.unwrap_err().code, "forbidden");
}

#[tokio::test]
async fn servers_are_told_apart_by_their_folder() {
    let (agents, _, _root) = setup();
    let worktree = json!({ "path": "/nowhere/wt", "branch": "b", "head": "c", "isMain": false });
    let project = |id: &str, path: &str| {
        let git = json!({ "ahead": 0, "behind": 0, "changed": 0, "worktrees": [worktree] });
        serde_json::from_value::<Project>(json!({ "id": id, "hostId": "h", "name": id, "path": path, "addedAt": 0, "git": (id == "p").then_some(git) })).unwrap()
    };
    // `home` would claim everything the user runs.
    let home = std::env::var("HOME").unwrap();
    let projects: HashMap<String, Project> = [project("p", "/nowhere/shop"), project("home", &home)].into_iter().map(|p| (p.id.clone(), p)).collect();
    let server = |port: u16, folders: &[&str]| scan::Listener { ip: "0.0.0.0".parse().unwrap(), port, owner: port.to_string(), folders: folders.iter().map(PathBuf::from).collect(), since: 1, pids: Vec::new() };
    let check = scan::Listener { since: now_ms() - 60_000, ..server(5, &["/nowhere/wt"]) };
    let found = agents.candidates(&projects, vec![server(1, &["/nowhere/shop/api"]), server(2, &["/nowhere/shop", "/nowhere/wt/public"]), server(3, &["/srv/films"]), server(4, &[&format!("{home}/music")]), check]);
    let found: Vec<_> = found.iter().map(|c| (c.address.port, c.kind)).collect();
    assert_eq!(found, [(1, PageKind::App), (2, PageKind::Preview)]);
}

#[tokio::test]
async fn it_asks_after_a_day_whether_a_page_is_needed() {
    let (agents, _, _root) = setup();
    let server = Server::new(PAGE).await;
    let id = agent(&agents, "pages.show", json!({ "name": "x", "url": server.url("/") })).await.unwrap()["id"].clone();
    assert!(!list(&agents).await[0].forgotten);
    agents.pages.lock().save(|s| s.shown[0].since -= 2 * DAY_MS).unwrap();
    assert!(list(&agents).await[0].forgotten);
    agents.get("a").unwrap().state.lock().summary.status = AgentStatus::Running;
    assert!(!agents.pages_now()[0].forgotten, "its agent works");
    agents.get("a").unwrap().state.lock().summary.status = AgentStatus::Idle;
    agents.dispatch("pages.keep", json!({ "id": id })).await.unwrap();
    assert!(!agents.pages_now()[0].forgotten);
}

#[test]
fn a_page_that_hangs_once_stays() {
    let root = temp();
    let mut pages = Pages::load(&root);
    let project: Project = serde_json::from_value(json!({ "id": "p", "hostId": "h", "name": "Shop", "path": "/x", "addedAt": 0 })).unwrap();
    let projects = HashMap::from([("p".to_owned(), project)]);
    let mut look = |up: bool, answer: Answer| {
        let address = Address::parse("http://127.0.0.1:1/").unwrap();
        let c = Candidate { id: "i".into(), project_id: "p".into(), name: None, address: address.clone(), here: true, kind: PageKind::App, agent: None, since: None, owner: Some("1".into()) };
        let changed = pages.settle(vec![(c, up.then_some((address, None)), answer)], &projects, "h", 5);
        (changed, pages.live.len())
    };
    assert_eq!(look(true, Answer::Page(None)), (true, 1));
    assert_eq!(look(true, Answer::Page(None)), (false, 1));
    assert_eq!(look(false, Answer::Silent), (false, 1));
    assert_eq!(look(false, Answer::Silent), (true, 0));
    look(true, Answer::Page(None));
    assert_eq!(look(false, Answer::Nobody), (true, 0), "ended");
}
