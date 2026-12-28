//! Running pages over whole daemons: the tool of agents, a restart, a linked host.

use super::*;

/// Answers every request on 127.0.0.1 with a page.
async fn website() -> (String, tokio::task::JoinHandle<()>) {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/shop/", listener.local_addr().unwrap());
    let served = tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            let _ = socket.read(&mut [0; 4096]).await;
            let _ = socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nConnection: close\r\n\r\n<title>Shop</title>").await;
        }
    });
    (url, served)
}

fn page(args: Value) -> Value {
    json!([{ "tool": "coocoo_page", "args": args }])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_page_an_agent_reports_is_listed_until_it_ends() {
    let home = Home::new("pages");
    let mut daemon = home.start("127.0.0.1:0").await;
    let mut ui = Client::connect(&daemon).await;
    let (project, agent) = ui.project(None, &home, "one").await;
    let (url, served) = website().await;
    let said = ui.result(None, &agent, page(json!({ "name": "New shop, preview", "url": url, "id": "" }))).await;
    assert!(said.contains("under “Running”") && said.contains("only on this computer"), "{said}");
    let said = ui.result(None, &agent, page(json!({ "name": "x", "url": format!("{url}?token=abc") }))).await;
    assert!(said.contains("holds a token"), "{said}");
    let has = |n: usize| move |v: &Value| v.as_array().unwrap().iter().filter(|p| p["projectId"].is_string()).count() == n;
    let list = ui.until(None, "pages.list", json!({}), has(1)).await;
    let shown = &list[0];
    assert_eq!((&shown["name"], &shown["url"], &shown["kind"], &shown["reach"]), (&json!("New shop, preview"), &json!(url), &json!("preview"), &json!("host")));
    assert_eq!((&shown["projectId"], &shown["agent"]["id"]), (&json!(project), &json!(agent)));

    // It is still there after a restart, and gone once it ended.
    daemon.shutdown().await;
    daemon = home.start("127.0.0.1:0").await;
    ui = Client::connect(&daemon).await;
    assert_eq!(ui.ok(None, "pages.list", json!({})).await[0]["id"], shown["id"]);
    daemon.shutdown().await;
    served.abort();
    let _ = served.await;
    daemon = home.start("127.0.0.1:0").await;
    ui = Client::connect(&daemon).await;
    assert_eq!(ui.ok(None, "pages.list", json!({})).await, json!([]));
    daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_host_lists_its_own_pages() {
    let mut f = Fleet::new("pages-two").await;
    let (b, x) = (f.b_id.clone(), f.c.clone());
    let (url, served) = website().await;
    f.ui.result(Some(&b), &x, page(json!({ "name": "Shop", "url": url }))).await;
    let there = f.ui.until(Some(&b), "pages.list", json!({}), |v| v.as_array().is_some_and(|l| l.len() == 1)).await;
    assert_eq!((&there[0]["hostId"], &there[0]["name"]), (&json!(b), &json!("Shop")));
    assert_eq!(f.ui.ok(None, "pages.list", json!({})).await, json!([]));
    let said = f.ui.result(Some(&b), &x, page(json!({ "action": "withdraw", "id": there[0]["id"] }))).await;
    assert!(said.contains("Not shown any more"), "{said}");
    assert_eq!(f.ui.ok(Some(&b), "pages.list", json!({})).await, json!([]));
    // An older one says that it does not know them, which clients show.
    let old = old_daemon().await;
    let mut older = Client::open(&old).await;
    assert_eq!(older.call(None, "pages.list", json!({})).await.unwrap_err()["code"], "unknown_method");
    served.abort();
    f.stop().await;
}
