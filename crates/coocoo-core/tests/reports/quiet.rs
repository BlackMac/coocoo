//! Which reports and answers to them need nothing from the user (`TimelineItem.quiet`).

use super::*;

/// The steps that start one agent per message, each in a directory of its own below `home`.
fn hand_out(home: &Home, messages: &[String]) -> Value {
    let steps: Vec<Value> = messages
        .iter()
        .map(|m| {
            let dir = home.0.join(format!("w-{}", util::new_id()));
            std::fs::create_dir_all(&dir).unwrap();
            json!({ "tool": "coocoo_spawn", "args": { "prompt": m, "title": "worker", "cwd": dir } })
        })
        .collect();
    json!(steps)
}

/// Says `text` after `secs`; in the report a coordinator does what such a line tells it, too.
fn says(text: &str, secs: f64) -> String {
    format!("SAY {text}\nRUN [{{\"sleep\": {secs}}}]")
}

/// The agent's answers in order, each with the number of reports when it is quiet. What is quiet
/// begins with those reports.
async fn answers(ui: &mut Client, host: Option<&str>, agent: &str) -> Vec<(String, Option<u64>)> {
    let page = ui.ok(host, "agents.timeline", json!({ "id": agent, "limit": 2000 })).await;
    let items = page["items"].as_array().unwrap();
    let answer = |i: &Value| {
        if let Some(from) = i["quiet"]["from"].as_u64() {
            let first = items.iter().find(|i| i["seq"] == from).unwrap();
            assert!(first["text"].as_str().unwrap().starts_with("[Report from") && first["ts"] == i["quiet"]["since"], "{first}");
            let between = items.iter().filter(|b| b["kind"] == "user" && b["seq"].as_u64() > Some(from) && b["seq"].as_u64() < i["seq"].as_u64());
            assert_eq!(between.count(), 0);
        }
        (i["text"].as_str().unwrap_or_default().to_owned(), i["quiet"]["reports"].as_u64())
    };
    items.iter().filter(|i| i["kind"] == "assistant").map(answer).collect()
}

async fn answered(ui: &mut Client, host: Option<&str>, agent: &str, part: &str) -> Vec<(String, Option<u64>)> {
    let deadline = tokio::time::Instant::now() + STEP;
    loop {
        let got = answers(ui, host, agent).await;
        if got.iter().any(|(text, _)| text.contains(part)) {
            ui.idle(host, agent).await;
            return answers(ui, host, agent).await;
        }
        assert!(tokio::time::Instant::now() < deadline, "no {part}: {got:?}");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

fn of<'a>(answers: &'a [(String, Option<u64>)], part: &str) -> &'a Option<u64> {
    &answers.iter().find(|(text, _)| text.contains(part)).unwrap_or_else(|| panic!("no {part}: {answers:?}")).1
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interim_reports_are_quiet_and_what_the_user_waits_for_is_not() {
    let mut s = Shop::new("quiet").await;
    let d = s.d.clone();
    let order = hand_out(&s.home, &[work(1, 0.5), work(2, 1.5), work(3, 5.0)]);
    s.ui.run(None, &d, order).await;
    answered(&mut s.ui, None, &d, "NEWS-2").await;
    s.ui.ok(None, "agents.prompt", json!({ "id": d, "message": "How far are you? NEWS-9" })).await;
    // Another order, which is done before the first one.
    answered(&mut s.ui, None, &d, "NEWS-9").await;
    let other = hand_out(&s.home, &[work(4, 0.2)]);
    s.ui.run(None, &d, other).await;
    let got = answered(&mut s.ui, None, &d, "NEWS-4").await;
    assert!(!got.iter().any(|(text, _)| text.contains("NEWS-3")), "too slow: {got:?}");
    let got = answered(&mut s.ui, None, &d, "NEWS-3").await;
    assert_eq!(got[0].1, None, "the answer to the order");
    assert_eq!((of(&got, "NEWS-1"), of(&got, "NEWS-2")), (&Some(1), &Some(1)), "{got:?}");
    assert_eq!(of(&got, "NEWS-9"), &None, "asked by the user");
    assert_eq!(of(&got, "NEWS-4"), &None, "the result of the other order");
    assert_eq!(of(&got, "NEWS-3"), &None, "the result");
    // It is kept with the chat.
    s.daemon.shutdown().await;
    s.daemon = s.home.start("127.0.0.1:0").await;
    s.ui = Client::connect(&s.daemon).await;
    assert_eq!(answers(&mut s.ui, None, &d).await, got);
    s.daemon.shutdown().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_may_need_the_user_is_never_quiet() {
    let mut s = Shop::new("loud").await;
    let d = s.d.clone();
    let entry = json!([{ "tool": "coocoo_needs_you", "args": { "action": "add", "kind": "todo", "title": "Try it", "reason": "Only you have the phone.", "steps": [{ "text": "Open the app" }] } }]);
    let ask = json!([{ "ask": { "title": "Which color?", "options": ["red", "blue"] } }]);
    // One after the other, while the first agent works on the same order all the time.
    let messages = [
        work(8, 15.0),
        "RUN [{\"sleep\": 0.1}, {\"die\": true}]".to_owned(),
        says("SAY Which one, A or B?", 1.0),
        says(&format!("RUN {entry}"), 2.0),
        says(&format!("RUN {ask}"), 3.0),
        work(5, 5.5),
    ];
    let steps = hand_out(&s.home, &messages);
    s.ui.run(None, &d, steps).await;
    let request = s.ui.request_in(None, &d).await;
    s.ui.ok(None, "agents.respond", json!({ "id": d, "requestId": request["id"], "response": { "value": "blue" } })).await;
    let got = answered(&mut s.ui, None, &d, "NEWS-5").await;
    assert_eq!(of(&got, "NEWS-5"), &Some(1), "{got:?}");
    assert_eq!(got.iter().filter(|(_, quiet)| quiet.is_some()).count(), 1, "{got:?}");
    for part in ["Which one", "Added to the user's list", "answer: blue"] {
        assert_eq!(of(&got, part), &None, "{part}");
    }
    let reports = s.ui.reports(&d, 5).await;
    assert!(reports.iter().any(|r| r.contains("ended with an error")), "{reports:?}");
    s.daemon.shutdown().await;
}

/// The same on both ends when a coordinator on another host hands the work on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reports_from_another_host_are_quiet_until_the_result() {
    let mut f = Fleet::new("quiet").await;
    let (b, x, c) = (f.b_id.clone(), f.x.clone(), f.c.clone());
    let task = hand_out(&f.home_b, &[work(1, 1.0), work(2, 3.0)]);
    f.ui.run(None, &x, send(Some(&b), &c, "followUp", format!("Task\nRUN {task}"))).await;
    let there = answered(&mut f.ui, Some(&b), &c, "NEWS-2").await;
    assert_eq!((of(&there, "NEWS-1"), of(&there, "NEWS-2")), (&Some(1), &None), "{there:?}");
    let here = answered(&mut f.ui, None, &x, "NEWS-2").await;
    assert_eq!((of(&here, "NEWS-1"), of(&here, "NEWS-2")), (&Some(1), &None), "{here:?}");
    f.stop().await;
}
