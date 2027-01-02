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

/// An agent listed under one project works in the folder of another: its entry belongs there. The user
/// moves it on a linked host, and every client hears of it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_entry_belongs_to_the_folder_it_was_made_in_and_can_be_moved() {
    let mut f = Fleet::new("feed-place").await;
    let (b, p) = (f.b_id.clone(), f.p.clone());
    let b = Some(b.as_str());
    let (q, _) = f.ui.project(b, &f.home_b, "q").await;
    let dir = f.home_b.0.join("q");
    repository(&mut f.ui, b, &q, &dir).await;
    let copy = f.home_b.0.join("q-copy");
    git(&dir, &["worktree", "add", "-q", "-b", "copy", copy.to_str().unwrap()]);
    commit(&copy, "model");
    f.ui.ok(b, "projects.refresh", json!({ "id": q })).await;
    for project in [&p, &q] {
        f.ui.ok(b, "feed.setRule", json!({ "projectId": project, "rule": "done" })).await;
    }
    let worker = f.ui.ok(b, "agents.create", json!({ "projectId": p, "cwd": copy, "prompt": "RUN []" })).await["id"].as_str().unwrap().to_owned();
    f.ui.idle(b, &worker).await;
    let said = f.ui.result(b, &worker, json!([post("A model of the boiler")])).await;
    assert!(said.contains("in the user's Feed"), "{said}");
    let entry = f.ui.ok(b, "feed.list", json!({})).await["entries"][0].clone();
    assert_eq!((&entry["projectId"], &entry["projectName"]), (&json!(q), &json!("q")), "{entry}");

    let mut other = Client::connect(&f.a).await;
    other.ok(None, "system.subscribe", json!({ "scope": "all" })).await;
    let moved = f.ui.ok(b, "feed.move", json!({ "id": entry["id"], "projectId": p })).await;
    assert_eq!((&moved["projectId"], &moved["at"]), (&json!(p), &entry["at"]));
    other.event("feed.changed", |_| true).await;
    assert_eq!(other.ok(b, "feed.list", json!({})).await["entries"][0]["projectId"], json!(p));
    // Its agent goes on with it where it is now.
    let id = entry["id"].as_str().unwrap();
    f.ui.result(b, &worker, json!([{ "tool": "coocoo_feed", "args": { "id": id, "title": "The boiler as a model" } }])).await;
    let after = f.ui.ok(b, "feed.list", json!({})).await;
    assert_eq!((titles(&after), &after["entries"][0]["projectId"]), (vec!["The boiler as a model"], &json!(p)));
    f.stop().await;
}

/// `GET path` with `token`: status, head and body.
fn picture(addr: std::net::SocketAddr, query: &str, token: &str) -> (u16, String, Vec<u8>) {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(addr).unwrap();
    stream.set_read_timeout(Some(STEP)).unwrap();
    write!(stream, "GET /api/picture?{query} HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").unwrap();
    let mut answer = Vec::new();
    stream.read_to_end(&mut answer).unwrap();
    let end = answer.windows(4).position(|w| w == b"\r\n\r\n").unwrap();
    let head = String::from_utf8(answer[..end].to_vec()).unwrap().to_ascii_lowercase();
    (head[9..12].parse().unwrap(), head, answer[end + 4..].to_vec())
}

/// The pictures of every host come from the daemon the browser is connected to, beside the WebSocket.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pictures_of_a_linked_host_come_over_http_and_small() {
    let mut f = Fleet::new("feed-pictures").await;
    let (b, project, c, dir) = (f.b_id.clone(), f.p.clone(), f.c.clone(), f.home_b.0.join("p"));
    f.ui.ok(Some(&b), "feed.setRule", json!({ "projectId": project, "rule": "done" })).await;
    repository(&mut f.ui, Some(&b), &project, &dir).await;
    let mut n = 1u32;
    let noise = image::RgbImage::from_fn(1200, 400, |_, _| {
        n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        image::Rgb([(n >> 24) as u8, 90, 200])
    });
    noise.save(dir.join(".shot.png")).unwrap();
    let post = json!([{ "tool": "coocoo_feed", "args": { "kind": "feature", "title": "Orders", "text": "All on one page.", "images": [{ "path": ".shot.png", "alt": "Orders" }] } }]);
    f.ui.result(Some(&b), &c, post).await;
    let entry = f.ui.until(Some(&b), "feed.list", json!({}), |p| p["entries"][0]["id"].is_string()).await["entries"][0].clone();
    let (id, name) = (entry["id"].as_str().unwrap(), entry["images"][0]["name"].as_str().unwrap());
    let (addr, token) = (f.a.local_addr(), f.a.token.clone());
    let ask = async |query: String, token: &str| {
        let token = token.to_owned();
        tokio::task::spawn_blocking(move || picture(addr, &query, &token)).await.unwrap()
    };
    let of = |method: &str, name: &str| format!("host={b}&method={method}&params=%7B%22id%22:%22{id}%22,%22name%22:%22{name}%22%7D");

    let (status, head, whole) = ask(of("feed.image", name), &token).await;
    assert_eq!((status, whole.starts_with(b"\x89PNG")), (200, true), "{head}");
    assert!(head.contains("cache-control: private") && head.contains("vary: authorization"), "{head}");
    let (status, head, small) = ask(of("feed.image", name) + "&width=480", &token).await;
    assert!(status == 200 && head.contains("content-type: image/jpeg") && small.len() * 4 < whole.len(), "{head}: {} of {}", small.len(), whole.len());
    assert_eq!(image::load_from_memory(&small).unwrap().width(), 480);

    assert_eq!(ask(of("feed.image", name) + "&width=480", "wrong").await.0, 401, "also what is kept");
    assert_eq!(ask(of("feed.image", "none.png"), &token).await.0, 404);
    assert_eq!(ask(of("agents.delete", name), &token).await.0, 400, "nothing but pictures");
    f.stop().await;
}

/// A comment on what a linked host shows: its coordinator, at work, gets it after its turn and
/// answers beside it. Asleep, it is woken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_comment_reaches_the_coordinator_of_a_linked_host() {
    let mut f = Fleet::new("feed-comments").await;
    let (b, project, c, dir) = (f.b_id.clone(), f.p.clone(), f.c.clone(), f.home_b.0.join("p"));
    let b = Some(b.as_str());
    f.ui.ok(b, "feed.setRule", json!({ "projectId": project, "rule": "done" })).await;
    repository(&mut f.ui, b, &project, &dir).await;
    f.ui.result(b, &c, json!([post("Orders")])).await;
    let id = f.ui.until(b, "feed.list", json!({}), |p| p["entries"][0]["id"].is_string()).await["entries"][0]["id"].clone();
    let asked = async |ui: &mut Client, part: &str| {
        for _ in 0..200 {
            if ui.chat(b, &c, "user").await.iter().filter(|t| t.contains(part)).count() == 1 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("not brought: {part}");
    };

    f.ui.ok(b, "agents.prompt", json!({ "id": c, "message": "RUN [{\"sleep\": 1.5}]" })).await;
    f.ui.until(b, "agents.get", json!({ "id": c }), |a| a["summary"]["status"] == "running").await;
    let entry = f.ui.ok(b, "feed.comment", json!({ "id": id, "text": "Does it print?" })).await;
    assert_eq!(entry["comments"][0]["to"]["id"], json!(c));
    asked(&mut f.ui, "): Does it print?").await;
    f.ui.idle(b, &c).await;
    let answer = json!([{ "tool": "coocoo_feed", "args": { "action": "reply", "id": id, "comment": entry["comments"][0]["id"], "text": "Not yet." } }]);
    let said = f.ui.result(b, &c, answer).await;
    assert!(said.contains("under their comment"), "{said}");
    let page = f.ui.ok(b, "feed.list", json!({})).await;
    assert_eq!((&page["entries"][0]["comments"][0]["replies"][0]["text"], &page["replies"]), (&json!("Not yet."), &json!(1)), "{page}");

    f.ui.idle(b, &c).await;
    f.ui.ok(b, "agents.hibernate", json!({ "id": c })).await;
    f.ui.ok(b, "feed.comment", json!({ "id": id, "text": "A pity." })).await;
    asked(&mut f.ui, "): A pity.").await;
    // An agent does not speak for the user, not even one of another host.
    let origin = json!([{ "tool": "coocoo_feed", "args": { "action": "comment", "id": id, "text": "Great" } }]);
    assert!(f.ui.result(b, &c, origin).await.contains("unknown action"));
    f.stop().await;
}
