use coocoo_proto::insights::{ORIGIN, Origin};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::{AgentRole, Emitter, Orchestrator, Paths};

use super::*;
use crate::AgentsConfig;
use crate::relay::tests::{add, ask, temp};

/// Projects `p` (with coordinator `c`) and `q` of this host, `far` of the linked host `old`, and
/// what GitHub says about pull requests: the state, or for an open one whether it can be merged and
/// the commit it is at.
#[derive(Default)]
struct Orch {
    prs: parking_lot::Mutex<BTreeMap<String, &'static str>>,
}

impl Orchestrator for Orch {
    fn call(&self, host: Option<String>, method: String, p: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move {
            match (host.as_deref(), method.as_str()) {
                (None, "projects.get") | (Some("old"), "projects.get") => {
                    let id = p["id"].as_str().unwrap_or_default();
                    let known = if host.is_none() { ["p", "q"].contains(&id) } else { id == "far" };
                    if !known {
                        return Err(ApiError::not_found("project"));
                    }
                    Ok(json!({ "id": id, "hostId": "h", "name": format!("Project {id}"), "path": "/tmp", "addedAt": 0 }))
                }
                (Some("old"), "boards.get") => {
                    let mut card = crate::board::new_card("Far".into(), None, CardColumn::Doing);
                    card.id = "far-card".into();
                    let mut board = Board::default();
                    board.cards.push(card);
                    Ok(serde_json::to_value(board)?)
                }
                (None, "git.prState") => match self.prs.lock().get(p["url"].as_str().unwrap()) {
                    Some(said) => {
                        let (first, head) = said.split_once(' ').unwrap_or((said, "h0"));
                        let state = if ["merged", "closed"].contains(&first) { first } else { "open" };
                        let mergeable = if state == "open" { first } else { "unknown" };
                        Ok(json!({ "state": state, "mergeable": mergeable, "head": head }))
                    }
                    None => Err(ApiError::unavailable("gh is not installed on this host")),
                },
                _ => Err(ApiError::unknown_method(&method)),
            }
        })
    }

    fn local_host_id(&self) -> String {
        "h".to_owned()
    }
}

fn host(root: &Path) -> (Arc<Agents>, Arc<Orch>) {
    let agents = Agents::new(Emitter::new("h", 4096), &Paths::under(root.to_path_buf()), AgentsConfig::default());
    let orch = Arc::new(Orch::default());
    let _ = agents.orchestrator.set(orch.clone());
    agents.coordinators.lock().push(Coordinator {
        more_times: Vec::new(),
        project_id: "p".into(),
        agent_id: "c".into(),
        enabled: true,
        time: "07:30".into(),
        timezone: "UTC".into(),
        max_agents: 3,
        last_round: None,
        next_round_at: None,
        waits_known: true,
        looked_at: None,
        session_day: None,
        project_path: String::new(),
        created_at: 0,
        updated_at: 0,
    });
    if agents.get("c").is_err() {
        // Hibernated and never woken: what they get stays in the outbox (there is no omp here).
        add(&agents, "c", "p", Life::Hibernated, |s| s.summary.role = Some(AgentRole::Coordinator));
        add(&agents, "a", "p", Life::Hibernated, |_| {});
        add(&agents, "b", "q", Life::Hibernated, |_| {});
        for id in ["a", "b", "c"] {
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
    ORIGIN.scope(origin, agents.needs_method(method, p)).await
}

fn decision(title: &str) -> Value {
    json!({ "kind": "decision", "title": title, "reason": "Tested; Tuesday is quiet.", "options": ["Tuesday", "After the sale"], "effects": ["Customers see it on Tuesday.", ""], "recommended": "Tuesday" })
}

fn todo(title: &str) -> Value {
    json!({ "kind": "todo", "title": title, "reason": "Only you have the login.", "steps": [{ "text": "Log in" }] })
}

fn with(mut value: Value, more: Value) -> Value {
    value.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    value
}

async fn added(agents: &Arc<Agents>, agent: &str, p: Value) -> String {
    by(agents, Some(agent), "needs.add", p).await.unwrap()["id"].as_str().unwrap().to_owned()
}

/// Messages left for `id`, on disk.
fn left(agents: &Agents, id: &str) -> Vec<String> {
    let list: Vec<Value> = read_json(&agents.get(id).unwrap().dir.join("outbox.json")).unwrap().unwrap_or_default();
    list.iter().map(|e| e["message"].as_str().unwrap().to_owned()).collect()
}

fn entry(agents: &Agents, id: &str) -> Entry {
    agents.needs.lock().entry(id).unwrap().clone()
}

#[tokio::test]
async fn an_answer_reaches_the_agent_once() {
    let root = temp();
    let (agents, _) = host(&root);
    let id = added(&agents, "a", decision("When should the checkout go live?")).await;
    let list = by(&agents, None, "needs.list", json!({})).await.unwrap();
    assert_eq!((list["needs"][0]["projectName"].as_str(), list["needs"][0]["author"]["id"].as_str()), (Some("Project p"), Some("a")));
    assert_eq!(list["needs"][0]["recommended"], 0);
    // Agents do not answer, also not the coordinator.
    assert!(by(&agents, Some("c"), "needs.answer", json!({ "id": id, "answer": "Tuesday" })).await.is_err());
    by(&agents, None, "needs.answer", json!({ "id": id, "answer": "Tuesday" })).await.unwrap();
    let late = by(&agents, None, "needs.answer", json!({ "id": id, "answer": "After the sale" })).await.unwrap_err();
    assert!(late.message.contains("“Tuesday”"), "a second device learns the first answer: {}", late.message);
    let sent = left(&agents, "a");
    assert_eq!(sent.len(), 1);
    for part in ["[From the user's list “Needs you”: an answer]", "When should the checkout go live?", "The user answered (as you recommended): Tuesday", "leads to: Customers see it on Tuesday."] {
        assert!(sent[0].contains(part), "{part}: {}", sent[0]);
    }
    assert!(entry(&agents, &id).delivery.unwrap().handed);

    // Opened again, a new answer says that it replaces the first one.
    by(&agents, None, "needs.reopen", json!({ "id": id })).await.unwrap();
    by(&agents, None, "needs.answer", json!({ "id": id, "answer": "In May" })).await.unwrap();
    let sent = left(&agents, "a");
    assert!(sent.last().unwrap().contains("The user answered: In May\nThis replaces the earlier answer “Tuesday”."), "{sent:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_crash_between_answer_and_message_changes_nothing() {
    let root = temp();
    let id = {
        let (agents, _) = host(&root);
        let id = added(&agents, "a", decision("Which one?")).await;
        // The answer is stored, and the daemon dies.
        agents
            .edit_needs(|needs, now| {
                let e = needs.open_entry(&id)?;
                e.need.closed = Some(NeedClosed { at: now, why: NeedEnd::Answered, answer: Some("Tuesday".into()), note: None });
                e.delivery = Some(Delivery { id: "need:x".into(), to: "a".into(), handed: false });
                Ok(((), vec![Agents::changed_need(&e.need)]))
            })
            .unwrap();
        assert!(left(&agents, "a").is_empty());
        id
    };
    let (agents, _) = host(&root);
    agents.needs_after_restart();
    assert_eq!(left(&agents, "a").len(), 1, "handed over by the next one");
    assert!(entry(&agents, &id).delivery.unwrap().handed);
    // It dies again after the message was left and before that was noted.
    agents
        .edit_needs(|needs, _| {
            let e = needs.entry(&id)?;
            e.delivery.as_mut().unwrap().handed = false;
            Ok(((), vec![Agents::changed_need(&e.need)]))
        })
        .unwrap();
    let on_disk = std::fs::read(agents.get("a").unwrap().dir.join("outbox.json")).unwrap();
    let dir = agents.get("a").unwrap().dir.clone();
    drop(agents);
    std::fs::write(dir.join("outbox.json"), on_disk).unwrap();
    let (agents, _) = host(&root);
    agents.needs_after_restart();
    assert_eq!(left(&agents, "a").len(), 1, "still one message");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn who_may_do_what() {
    let root = temp();
    let (agents, _) = host(&root);
    let id = added(&agents, "a", todo("Add the DNS record")).await;
    // One per agent; the refusal names what is open.
    let full = by(&agents, Some("a"), "needs.add", todo("Something else")).await.unwrap_err();
    assert!(full.message.contains("Add the DNS record") && full.message.contains(&id), "{}", full.message);
    // Urgent is not held back, and tells the user at once.
    let mut events = agents.emitter.subscribe();
    added(&agents, "a", with(todo("Switch the heater off"), json!({ "urgent": "It reads 61 °C." }))).await;
    assert!(events.recv().await.unwrap().json.contains("\"alert\":true"));
    // Another project's agent changes nothing; the coordinator does.
    assert_eq!(by(&agents, Some("b"), "needs.close", json!({ "id": id })).await.unwrap_err().code, "forbidden");
    by(&agents, Some("c"), "needs.update", json!({ "id": id, "due": "2027-03-01" })).await.unwrap();
    assert_eq!(entry(&agents, &id).need.due.as_deref(), Some("2027-03-01"));
    // The user reads the texts and does not rewrite them.
    assert!(by(&agents, None, "needs.update", json!({ "id": id, "title": "x" })).await.is_err());
    // Entries about other projects are the Fleet Coordinator's.
    assert_eq!(by(&agents, Some("c"), "needs.add", with(todo("x"), json!({ "projectId": "q" }))).await.unwrap_err().code, "forbidden");
    // Five per coordinator.
    for n in 0..5 {
        added(&agents, "c", todo(&format!("Task {n}"))).await;
    }
    assert!(by(&agents, Some("c"), "needs.add", todo("Task 5")).await.is_err());
    // Who works for another agent reports there.
    agents.await_report("c", "a", None);
    by(&agents, Some("a"), "needs.close", json!({ "id": id })).await.unwrap();
    let refused = by(&agents, Some("a"), "needs.add", todo("Mine again")).await.unwrap_err();
    assert!(refused.message.contains("your final answer"), "{}", refused.message);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn the_fleet_coordinator_adds_entries_for_an_older_host() {
    let root = temp();
    let (agents, _) = host(&root);
    let role = json!({ "role": { "hostId": "h", "hostName": "H", "agentId": "c", "projectId": "p", "projectName": "Project p", "since": 0 } });
    std::fs::create_dir_all(root.join("data")).unwrap();
    std::fs::write(root.join("data/fleet.json"), role.to_string()).unwrap();
    *agents.fleet.lock() = crate::fleet::load(&root.join("data/fleet.json"));
    assert!(agents.is_fleet_coordinator("c"));
    let id = added(&agents, "c", with(decision("Merge it?"), json!({ "projectId": "far", "host": "old" }))).await;
    let need = entry(&agents, &id).need;
    assert_eq!((need.project_host.as_deref(), need.project_name.as_deref()), (Some("old"), Some("Project far")));
    // Five for each project, so that the whole list fits.
    for n in 0..5 {
        added(&agents, "c", todo(&format!("Own {n}"))).await;
    }
    for n in 0..4 {
        added(&agents, "c", with(todo(&format!("Far {n}")), json!({ "projectId": "far", "host": "old" }))).await;
    }
    assert!(by(&agents, Some("c"), "needs.add", with(todo("Far 5"), json!({ "projectId": "far", "host": "old" }))).await.is_err());
    by(&agents, None, "needs.answer", json!({ "id": id, "answer": "Tuesday" })).await.unwrap();
    assert_eq!(left(&agents, "c").len(), 1);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn pull_requests_and_cards_close_their_entries() {
    let root = temp();
    let (agents, orch) = host(&root);
    let pr = |n: u32| format!("https://github.com/o/r/pull/{n}");
    let merge = added(&agents, "c", with(todo("Merge the search"), json!({ "pr": format!("{}/files", pr(1)) }))).await;
    let told = added(&agents, "c", with(todo("Merge the import"), json!({ "pr": pr(2), "tellWhenDone": true }))).await;
    let dropped = added(&agents, "c", with(todo("Merge the export"), json!({ "pr": pr(3) }))).await;
    // Another agent about the same one: a single entry.
    let double = by(&agents, Some("a"), "needs.add", with(todo("Please merge"), json!({ "pr": pr(1) }))).await.unwrap_err();
    assert!(double.message.contains(&merge), "{}", double.message);
    // Without gh nothing closes.
    agents.check_needs(true).await;
    assert!(entry(&agents, &merge).need.closed.is_none());
    orch.prs.lock().extend([(pr(1), "merged"), (pr(2), "merged"), (pr(3), "closed")]);
    agents.check_needs(false).await;
    assert!(entry(&agents, &merge).need.closed.is_none(), "looked up a moment ago");
    agents.check_needs(true).await;
    let why = |id: &str| entry(&agents, id).need.closed.map(|c| c.why);
    assert_eq!([why(&merge), why(&told), why(&dropped)], [Some(NeedEnd::Merged), Some(NeedEnd::Merged), Some(NeedEnd::PrClosed)]);
    let sent = left(&agents, "c");
    assert_eq!(sent.len(), 2, "a merge starts no turn unless the agent goes on with it: {sent:?}");
    assert!(sent[0].contains("It is merged.") && sent[1].contains("WITHOUT a merge"), "{sent:?}");

    let card = crate::board::new_card("Refined".into(), None, CardColumn::Todo);
    let card_id = card.id.clone();
    agents.edit_board("p", |b| Ok((b.cards.push(card), true))).unwrap();
    assert!(by(&agents, Some("c"), "needs.add", with(todo("x"), json!({ "cardId": "nope" }))).await.is_err());
    let id = added(&agents, "c", with(decision("Build it?"), json!({ "cardId": card_id }))).await;
    agents.edit_board("p", |b| crate::board::move_card(b, &card_id, CardColumn::Done, 0).map(|_| ((), true))).unwrap();
    for _ in 0..200 {
        if why(&id).is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(why(&id), Some(NeedEnd::CardDone));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_pull_request_with_conflicts_is_told_once_per_commit() {
    let root = temp();
    let url = "https://github.com/o/r/pull/1";
    let (id, on_disk, dir) = {
        let (agents, orch) = host(&root);
        let id = added(&agents, "a", with(todo("Merge the search"), json!({ "pr": url }))).await;
        let changed_at = entry(&agents, &id).need.updated_at;
        let told = || left(&agents, "a").len();
        let hint = || entry(&agents, &id).need.conflict.map(|c| c.to.map(|to| to.title));
        let says = async |said: &'static str| {
            orch.prs.lock().insert(url.into(), said);
            agents.check_needs(true).await
        };
        // Without gh nothing is known.
        assert!(!agents.check_needs(true).await);
        assert_eq!((told(), hint()), (0, None));
        assert!(says("unknown h1").await, "asked again soon");
        assert_eq!((told(), hint()), (0, None));

        let mut events = agents.emitter.subscribe();
        assert!(!says("conflicting h1").await);
        assert_eq!((told(), hint()), (1, Some(Some("Agent a".into()))));
        let text = &left(&agents, "a")[0];
        assert!(text.starts_with("[From the user's list “Needs you”: a pull request has conflicts]") && text.contains(url) && text.contains(&id), "{text}");
        while let Ok(event) = events.try_recv() {
            assert!(!event.json.contains("\"alert\":true"), "the user is not disturbed: {}", event.json);
        }
        says("conflicting h1").await;
        // GitHub works it out anew after each merge into the base.
        says("unknown h1").await;
        assert_eq!((told(), hint().is_some()), (1, true));
        // Gone, and back with the same commit: known already.
        says("mergeable h1").await;
        assert_eq!((told(), hint()), (1, None));
        says("conflicting h1").await;
        assert_eq!((told(), hint()), (1, Some(Some("Agent a".into()))));
        // Resolved with a commit, and the next one conflicts again.
        says("mergeable h2").await;
        assert_eq!(hint(), None);
        says("conflicting h3").await;
        assert_eq!((told(), hint().is_some()), (2, true));
        // What its agent changes keeps the note, unless it is about another pull request.
        by(&agents, Some("a"), "needs.update", json!({ "id": id, "reason": "Two in a row." })).await.unwrap();
        assert!(hint().is_some());
        assert!(entry(&agents, &id).need.closed.is_none() && entry(&agents, &id).need.updated_at >= changed_at);
        let dir = agents.get("a").unwrap().dir.clone();
        (id, std::fs::read(dir.join("outbox.json")).unwrap(), dir)
    };
    std::fs::write(dir.join("outbox.json"), on_disk).unwrap();
    // The next daemon knows whom it told of what.
    let (agents, orch) = host(&root);
    orch.prs.lock().insert(url.into(), "conflicting h3");
    agents.needs_after_restart();
    agents.check_needs(true).await;
    assert_eq!(left(&agents, "a").len(), 2, "no third message");
    // It died before the message was left: made up for.
    agents
        .edit_needs(|needs, _| {
            let e = needs.entry(&id)?;
            e.conflict_told.as_mut().unwrap().delivery = Delivery { id: "need:x".into(), to: "a".into(), handed: false };
            Ok(((), vec![Agents::changed_need(&e.need)]))
        })
        .unwrap();
    agents.needs_after_restart();
    agents.needs_after_restart();
    assert_eq!(left(&agents, "a").len(), 3);
    assert!(entry(&agents, &id).conflict_told.unwrap().delivery.handed);
    // Another pull request, of which nothing is known.
    by(&agents, Some("a"), "needs.update", json!({ "id": id, "pr": "https://github.com/o/r/pull/2" })).await.unwrap();
    let e = entry(&agents, &id);
    assert!(e.need.conflict.is_none() && e.conflict_told.is_none());
    // Merged: the entry closes without a note about conflicts.
    orch.prs.lock().insert("https://github.com/o/r/pull/2".into(), "conflicting h9");
    agents.check_needs(true).await;
    orch.prs.lock().insert("https://github.com/o/r/pull/2".into(), "merged");
    agents.check_needs(true).await;
    let need = entry(&agents, &id).need;
    assert!(need.closed.is_some() && need.conflict.is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn conflicts_go_to_the_coordinator_when_the_agent_is_gone() {
    let root = temp();
    let (agents, orch) = host(&root);
    let pr = |n: u32| format!("https://github.com/o/r/pull/{n}");
    let led = added(&agents, "a", with(todo("Led"), json!({ "pr": pr(1) }))).await;
    let alone = added(&agents, "b", with(todo("Alone"), json!({ "pr": pr(2) }))).await;
    orch.prs.lock().extend([(pr(1), "conflicting h1"), (pr(2), "conflicting h1")]);
    agents.handle_method("agents.archive", json!({ "id": "b" })).await.unwrap();
    agents.check_needs(true).await;
    agents.check_needs(true).await;
    let to = |id: &str| entry(&agents, id).need.conflict.unwrap().to.map(|a| a.id);
    assert_eq!((to(&led).as_deref(), left(&agents, "a").len()), (Some("a"), 1));
    assert_eq!(to(&alone), None, "shown, but nobody is there to be told");
    // Whoever was told goes: the coordinator gets it, once.
    agents.handle_method("agents.archive", json!({ "id": "a" })).await.unwrap();
    agents.check_needs(true).await;
    agents.check_needs(true).await;
    assert_eq!(to(&led).as_deref(), Some("c"));
    let sent = left(&agents, "c");
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("The entry was added by “Agent a” (agentId a), which is gone."), "{sent:?}");
    assert!(line(&entry(&agents, &led).need, now_ms()).contains("its pull request has conflicts"));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn an_agent_that_goes_leaves_its_decisions_to_the_coordinator() {
    let root = temp();
    let (agents, _) = host(&root);
    let led = added(&agents, "a", decision("Led?")).await;
    let alone = added(&agents, "b", decision("Alone?")).await;
    for id in ["a", "b"] {
        assert_eq!(agents.keep_reasons(&agents.summary(id).unwrap()).len(), 1, "asked before");
        agents.handle_method("agents.archive", json!({ "id": id })).await.unwrap();
    }
    assert_eq!(entry(&agents, &alone).need.closed.unwrap().why, NeedEnd::AgentGone, "visibly, not silently");
    by(&agents, None, "needs.answer", json!({ "id": led, "answer": "Tuesday" })).await.unwrap();
    let sent = left(&agents, "c");
    assert!(sent[0].contains("The entry was added by “Agent a” (agentId a), which is gone."), "{sent:?}");
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn an_urgent_entry_stays_until_it_is_seen() {
    let root = temp();
    let (agents, _) = host(&root);
    let id = added(&agents, "a", with(todo("Heater"), json!({ "urgent": "61 °C" }))).await;
    assert!(by(&agents, None, "needs.snooze", json!({ "id": id, "until": now_ms() + 1000 })).await.is_err());
    by(&agents, Some("a"), "needs.close", json!({ "id": id, "note": "Fuse out." })).await.unwrap();
    let need = entry(&agents, &id).need;
    assert!(need.closed.is_none() && need.solved.unwrap().note.as_deref() == Some("Fuse out."));
    assert_eq!(by(&agents, Some("a"), "needs.update", json!({ "id": id, "urgent": "" })).await.unwrap_err().code, "forbidden");
    // The user makes it ordinary, and no agent makes it urgent again.
    by(&agents, None, "needs.update", json!({ "id": id, "urgent": "" })).await.unwrap();
    assert_eq!(by(&agents, Some("a"), "needs.update", json!({ "id": id, "urgent": "again" })).await.unwrap_err().code, "forbidden");
    by(&agents, None, "needs.snooze", json!({ "id": id, "until": now_ms() + 60_000 })).await.unwrap();
    assert!(entry(&agents, &id).need.snoozed_until.is_some());
    // Dialogs and stopped agents are put off by their ids.
    by(&agents, None, "needs.snooze", json!({ "requestId": "q1", "until": now_ms() + 60_000 })).await.unwrap();
    assert!(by(&agents, None, "needs.list", json!({})).await.unwrap()["later"]["request:q1"].is_i64());
    by(&agents, None, "needs.snooze", json!({ "requestId": "q1" })).await.unwrap();
    assert!(by(&agents, None, "needs.list", json!({})).await.unwrap()["later"]["request:q1"].is_null());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn what_waits_in_a_dialog_is_not_listed_twice() {
    let root = temp();
    let (agents, _) = host(&root);
    ask(&agents.get("a").unwrap(), "q17");
    let double = with(decision("Which database?"), json!({ "reason": "Agent waits, request q17." }));
    assert!(by(&agents, Some("c"), "needs.add", double).await.unwrap_err().message.contains("coocoo_request_relay"));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn fields_are_checked() {
    assert_eq!(one_line("a\n b\u{202e}c\u{7}"), "a bc");
    assert_eq!(clean_pr("https://github.com/o/r/pull/12/files#x").unwrap(), "https://github.com/o/r/pull/12");
    for bad in ["https://github.com/o/r/issues/12", "https://evil.example/o/r/pull/1", "https://github.com/o/-r/pull/1", "https://github.com/o/r/pull/x", "http://github.com/o/r/pull/1"] {
        assert!(clean_pr(bad).is_err(), "{bad}");
    }
    assert!(clean_link("https://example.org/a?b#c").is_ok());
    for bad in ["javascript:alert(1)", "https://user:pw@example.org", "https://", "example.org", "https://a b"] {
        assert!(clean_link(bad).is_err(), "{bad}");
    }
    let berlin = TimeZone::get("Europe/Berlin").unwrap();
    let due = |text: &str| clean_due(text, &berlin).ok().map(|(day, at)| (day, at.map(|at| Timestamp::from_millisecond(at).unwrap().to_string())));
    assert_eq!((due("2027-02-30"), due("18:00"), due("2027-02-28")), (None, None, Some(("2027-02-28".into(), None))));
    let at = |day: &str, utc: &str| Some((day.to_owned(), Some(utc.to_owned())));
    assert_eq!(due("2027-01-05 18:00"), at("2027-01-05", "2027-01-05T17:00:00Z"));
    // The clocks change: a time that is skipped is the one after it, one that comes twice the first.
    assert_eq!(due("2027-03-28T02:30"), at("2027-03-28", "2027-03-28T01:30:00Z"));
    assert_eq!(due("2027-10-31 02:30"), at("2027-10-31", "2027-10-31T00:30:00Z"));
    // With an offset the day is the one here.
    assert_eq!(due("2027-01-05T23:30-05:00"), at("2027-01-06", "2027-01-06T04:30:00Z"));
    let (one, two) = (["Yes".to_owned(), "No".to_owned()], |list: [&str; 2]| list.map(str::to_owned));
    assert!(clean_effects(&one, &[]).unwrap_err().message.contains("`effects`"));
    assert!(clean_effects(&one, &two(["", " "])).unwrap().is_empty());
    assert_eq!(clean_effects(&one, &two(["It goes out.", ""])).unwrap(), ["It goes out.", ""]);
    // Never changed on the way: the user pastes it.
    let long = "k".repeat(MAX_COPY);
    assert_eq!(clean_copy(&format!(" {long} ")).unwrap(), long);
    for bad in ["a\nb", "a\u{202e}b", &"k".repeat(MAX_COPY + 1)] {
        assert!(clean_copy(bad).is_err());
    }
    assert_eq!(clean_label("Open PartnerNet").unwrap(), "PartnerNet");
    let options = |list: &[&str]| clean_options(&list.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>());
    assert!(options(&["Yes"]).is_err() && options(&["Yes", "yes"]).is_err() && options(&["Yes", "No"]).is_ok());
    assert!(recommended(&["Yes".into(), "No".into()], None).is_err());
}

#[test]
fn an_unreadable_file_is_kept_aside() {
    let root = temp();
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("needs.json"), "{ torn").unwrap();
    assert_eq!(Needs::load(&root).stored.entries.len(), 0);
    let aside = std::fs::read_dir(&root).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with("needs.unreadable-"));
    assert!(aside);
    let _ = std::fs::remove_dir_all(root);
}

/// What the morning message counts on this host.
#[tokio::test]
async fn what_is_open_for_the_user() {
    let root = temp();
    let (agents, _) = host(&root);
    const TODAY: &str = "2027-01-05";
    const END: i64 = 1_000_000_000_000_000;
    let open = |agents: &Agents| {
        let mut open: Vec<_> = agents.open_for_user(TODAY, END).into_iter().map(|i| (i.kind, i.agent, i.same)).collect();
        open.sort();
        open
    };
    assert!(open(&agents).is_empty());
    let set = |id: &str, edit: &dyn Fn(&mut crate::state::State)| {
        let agent = agents.get(id).unwrap();
        let mut st = agent.state.lock();
        edit(&mut st);
        st.sync();
    };
    // Finished and nobody has read it, also when it works again.
    set("a", &|s| s.summary.unread = true);
    assert_eq!(open(&agents), [(OpenKind::Finished, "Agent a".into(), None)]);
    // It asks: that is what waits. Passed on here it is one thing; another host's dialog counts here too.
    ask(&agents.get("a").unwrap(), "r1");
    let copy = |id: &str, host: Option<&str>| UiRequest {
        id: format!("copy-{id}"),
        agent_id: "c".into(),
        method: "ask".into(),
        payload: json!({}),
        created_at: 1,
        relay: Some(coocoo_proto::RequestRelay { agent_id: id.into(), agent_title: format!("Agent {id}"), request_id: "r1".into(), host_id: host.map(str::to_owned), note: None }),
    };
    set("c", &|s| s.relays = vec![copy("a", None), copy("far", Some("two"))]);
    let waiting = |id: &str, host: &str| (OpenKind::Waiting, format!("Agent {id}"), Some(format!("agent:{host}:{id}")));
    assert_eq!(open(&agents), [waiting("a", "h"), waiting("far", "two")]);
    // Put off beyond today; until then it counts.
    by(&agents, None, "needs.snooze", json!({ "requestId": "r1", "until": END - 1 })).await.unwrap();
    assert_eq!(open(&agents).len(), 2);
    by(&agents, None, "needs.snooze", json!({ "requestId": "r1", "until": END })).await.unwrap();
    assert_eq!(open(&agents), [waiting("far", "two")]);
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn an_entry_says_how_it_is_settled() {
    let root = temp();
    let (agents, _) = host(&root);
    let bare = json!({ "kind": "todo", "title": "Release the devices", "reason": "See /admin/publishing." });
    let refused = by(&agents, Some("a"), "needs.add", bare.clone()).await.unwrap_err();
    assert!(refused.message.contains("`steps`") && refused.message.contains("decision"), "{}", refused.message);
    let mut unclear = decision("Which one?");
    unclear.as_object_mut().unwrap().remove("effects");
    assert!(by(&agents, Some("a"), "needs.add", unclear).await.unwrap_err().message.contains("`effects`"));

    let steps = json!([{ "text": "Open the reports", "link": "https://example.org/reports", "copy": "2026-12" }, { "text": "Send the picture", "link": "" }]);
    let id = added(&agents, "a", with(bare, json!({ "steps": steps, "link": "https://example.org", "linkLabel": "Shop", "worked": "Three are listed." }))).await;
    let need = entry(&agents, &id).need;
    assert_eq!((need.steps.len(), need.steps[1].link.as_deref(), need.link_label.as_deref()), (2, None, Some("Shop")));
    // A label belongs to its address, and what is left has to lead somewhere.
    by(&agents, Some("a"), "needs.update", json!({ "id": id, "link": "https://example.net" })).await.unwrap();
    assert_eq!(entry(&agents, &id).need.link_label, None);
    assert!(by(&agents, Some("a"), "needs.update", json!({ "id": id, "link": "", "steps": [] })).await.is_err());
    for bad in [json!([{ "text": "x", "link": "javascript:alert(1)" }]), json!([{ "text": "" }]), json!(vec![json!({ "text": "x" }); MAX_STEPS + 1])] {
        assert!(by(&agents, Some("a"), "needs.update", json!({ "id": id, "steps": bad })).await.is_err());
    }
    // One from before stays, and its agent hears what it lacks.
    agents.edit_needs(|needs, _| Ok(((needs.entry(&id)?.need.steps.clear(), needs.entry(&id)?.need.link = None), vec![NeedsEvent::default()]))).unwrap();
    by(&agents, Some("a"), "needs.update", json!({ "id": id, "reason": "Still open." })).await.unwrap();
    assert!(line(&entry(&agents, &id).need, now_ms()).contains("does not say how"));

    // Other answers need their effects again.
    let id = added(&agents, "c", decision("When?")).await;
    assert!(by(&agents, Some("c"), "needs.update", json!({ "id": id, "options": ["Now", "Later"], "recommended": "Now" })).await.is_err());
    by(&agents, Some("c"), "needs.update", json!({ "id": id, "reason": "Quiet day." })).await.unwrap();
    assert_eq!(entry(&agents, &id).need.effects.len(), 2);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn the_user_asks_about_a_todo() {
    let root = temp();
    let (agents, _) = host(&root);
    let id = added(&agents, "a", todo("Release the devices")).await;
    let ask = |what: &str, text: Option<&str>| json!({ "id": id, "what": what, "text": text });
    assert!(by(&agents, Some("c"), "needs.ask", ask("how", None)).await.is_err(), "only the user asks");
    assert!(by(&agents, None, "needs.ask", ask("text", None)).await.is_err());
    by(&agents, None, "needs.ask", ask("doIt", None)).await.unwrap();
    // A second tap is no second message.
    by(&agents, None, "needs.ask", ask("doIt", None)).await.unwrap();
    let sent = left(&agents, "a");
    assert_eq!(sent.len(), 1);
    for part in [HEADER, "1. Log in", "not a permission", &id] {
        assert!(sent[0].contains(part), "{part}: {}", sent[0]);
    }
    assert!(entry(&agents, &id).asks.is_empty() && entry(&agents, &id).need.closed.is_none());
    // What the agent changes before it has read the question is no answer to it.
    by(&agents, Some("a"), "needs.update", json!({ "id": id, "due": "2027-03-01" })).await.unwrap();
    assert!(entry(&agents, &id).need.asked.unwrap().reply.is_none());
    agents.get("a").unwrap().state.lock().outbox = Default::default();
    by(&agents, Some("a"), "needs.update", json!({ "id": id, "steps": [{ "text": "Press Release" }], "note": "Only you may." })).await.unwrap();
    assert_eq!(entry(&agents, &id).need.asked.unwrap().reply.unwrap().note.as_deref(), Some("Only you may."));

    // Archived: the coordinator gets it, and may change the entry.
    agents.handle_method("agents.archive", json!({ "id": "a" })).await.unwrap();
    by(&agents, None, "needs.ask", ask("text", Some("Where is that?"))).await.unwrap();
    let sent = left(&agents, "c");
    assert!(sent[0].contains("The user writes: Where is that?") && sent[0].contains("which is gone"), "{sent:?}");
    assert_eq!(entry(&agents, &id).need.asked.unwrap().to.id, "c");
    // Without one nobody is there; the to-do stays.
    let alone = added(&agents, "b", todo("Alone")).await;
    assert!(by(&agents, Some("b"), "needs.update", json!({ "id": alone, "note": "x" })).await.is_err(), "nothing was asked");
    agents.handle_method("agents.archive", json!({ "id": "b" })).await.unwrap();
    assert_eq!(by(&agents, None, "needs.ask", json!({ "id": alone, "what": "how" })).await.unwrap_err().code, "conflict");
    assert!(entry(&agents, &alone).need.closed.is_none());
    let choice = added(&agents, "c", decision("Which?")).await;
    assert!(by(&agents, None, "needs.ask", json!({ "id": choice, "what": "how" })).await.is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_question_survives_a_crash_before_it_is_handed_over() {
    let root = temp();
    let id = {
        let (agents, _) = host(&root);
        let id = added(&agents, "a", todo("Release")).await;
        let ask = Ask { id: "need:q".into(), to: "a".into(), what: NeedAsk::How, text: None };
        agents.edit_needs(|needs, _| Ok((needs.open_entry(&id)?.asks.push(ask), vec![NeedsEvent::default()]))).unwrap();
        id
    };
    let (agents, _) = host(&root);
    agents.needs_after_restart();
    assert_eq!(left(&agents, "a").len(), 1);
    assert!(entry(&agents, &id).asks.is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn what_is_due_comes_back_in_time_and_once() {
    let root = temp();
    let (agents, _) = host(&root);
    let zone = TimeZone::system();
    let now = now_ms();
    let time = |ms: i64| Timestamp::from_millisecond(ms).unwrap().to_string();
    let hour = 3_600_000;
    let id = added(&agents, "a", with(todo("Publish"), json!({ "due": time(now + 2 * hour), "lead": 30 }))).await;
    assert!(by(&agents, Some("a"), "needs.update", json!({ "id": id, "due": time(now - hour) })).await.is_err(), "has passed");
    // Put off until tomorrow by a client that knows no better: it is back for the reminder.
    by(&agents, None, "needs.snooze", json!({ "id": id, "until": now + 20 * hour })).await.unwrap();
    let need = entry(&agents, &id).need;
    assert_eq!((need.snoozed_until, need.remind_at), (need.remind_at, need.due_at.map(|at| at - hour / 2)));
    assert!(line(&need, now).contains(&format!("put off by the user until {}", crate::forum::clock(need.remind_at.unwrap()))));

    let mut events = agents.emitter.subscribe();
    agents.remind_due(now + hour);
    let at = need.remind_at.unwrap();
    agents.remind_due(at);
    agents.remind_due(at + 1000);
    let told = events.try_recv().unwrap().json.clone();
    assert!(told.contains("\"remind\":true") && told.contains("\"alert\":true"), "{told}");
    assert!(events.try_recv().is_err(), "once");
    assert_eq!((entry(&agents, &id).need.snoozed_until, agents.reminded_since(at).len()), (None, 1));
    // Not again after a restart, nor with another time.
    drop(agents);
    let (agents, _) = host(&root);
    by(&agents, Some("a"), "needs.update", json!({ "id": id, "due": time(now + 3 * hour) })).await.unwrap();
    assert_eq!(entry(&agents, &id).need.remind_at, Some(now + 3 * hour - hour / 2), "the lead stays");
    let mut events = agents.emitter.subscribe();
    agents.remind_due(now + 4 * hour);
    assert!(events.try_recv().is_err());

    // Done before: nothing comes. The host was off for a day: that is for the morning message.
    let done = added(&agents, "b", with(todo("Done"), json!({ "due": time(now + hour) }))).await;
    by(&agents, None, "needs.close", json!({ "id": done })).await.unwrap();
    added(&agents, "b", with(todo("Missed"), json!({ "due": time(now + hour) }))).await;
    while events.try_recv().is_ok() {}
    agents.remind_due(now + 20 * hour);
    let missed = events.try_recv().unwrap().json.clone();
    assert!(missed.contains("Missed") && !missed.contains("\"remind\":true") && events.try_recv().is_err());

    // What is due on a day is back at six; after that there is no time left, until it is overdue.
    let mut need = entry(&agents, &id).need;
    (need.due, need.due_at, need.remind_at) = (Some("2027-01-05".into()), None, None);
    let on = |text: &str| crate::cron::parse_time(text, &zone).unwrap();
    let back = |now: &str, until: &str| back_at(&need, on(until), on(now), &zone).ok();
    assert_eq!(back("2027-01-05T10:00", "2027-01-06T08:00"), Some(on("2027-01-05T18:00")));
    assert_eq!(back("2027-01-05T19:00", "2027-01-06T08:00"), None);
    assert_eq!(back("2027-01-04T10:00", "2027-01-05T08:00"), Some(on("2027-01-05T08:00")));
    assert_eq!(back("2027-01-06T10:00", "2027-01-07T08:00"), Some(on("2027-01-07T08:00")));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn pictures_are_kept_with_the_entry() {
    let root = temp();
    let (agents, _) = host(&root);
    let file = root.join("draft.png");
    std::fs::write(&file, b"png").unwrap();
    std::fs::write(root.join("notes.txt"), b"x").unwrap();
    let with_files = |files: Value| with(todo("Look"), json!({ "pictures": files }));
    assert!(by(&agents, Some("a"), "needs.add", with_files(json!([{ "file": root.join("notes.txt") }]))).await.is_err());
    let id = added(&agents, "a", with_files(json!([{ "file": file, "caption": "Option A" }]))).await;
    std::fs::remove_file(&file).unwrap();
    let picture = entry(&agents, &id).need.pictures.remove(0);
    let got = by(&agents, None, "needs.picture", json!({ "id": id, "name": picture.name })).await.unwrap();
    assert_eq!((got["mime"].as_str(), got["data"].as_str()), (Some("image/png"), Some("cG5n")));
    assert!(by(&agents, None, "needs.picture", json!({ "id": id, "name": "../../needs.json" })).await.is_err());
    let dir = agents.needs.lock().pictures();
    // One that was refused leaves nothing, and what is no longer shown goes.
    std::fs::write(&file, b"png").unwrap();
    assert!(by(&agents, Some("a"), "needs.add", with_files(json!([{ "file": file }]))).await.is_err());
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
    by(&agents, Some("a"), "needs.update", json!({ "id": id, "pictures": [] })).await.unwrap();
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn cards_of_other_hosts_and_of_entries_opened_again() {
    let root = temp();
    let (agents, _) = host(&root);
    let role = json!({ "role": { "hostId": "h", "hostName": "H", "agentId": "c", "projectId": "p", "projectName": "Project p", "since": 0 } });
    std::fs::write(root.join("data/fleet.json"), role.to_string()).unwrap();
    *agents.fleet.lock() = crate::fleet::load(&root.join("data/fleet.json"));
    let far = |card: &str| json!({ "kind": "todo", "title": "Read the plan", "reason": "It is yours.", "projectId": "far", "host": "old", "cardId": card });
    assert!(by(&agents, Some("c"), "needs.add", far("nope")).await.is_err());
    added(&agents, "c", far("far-card")).await;

    let card = crate::board::new_card("Refined".into(), None, CardColumn::Todo);
    let card_id = card.id.clone();
    agents.edit_board("p", |b| Ok((b.cards.push(card), true))).unwrap();
    let id = added(&agents, "a", json!({ "kind": "todo", "title": "Read it", "reason": "It is yours.", "cardId": card_id })).await;
    by(&agents, None, "needs.close", json!({ "id": id })).await.unwrap();
    by(&agents, None, "needs.reopen", json!({ "id": id })).await.unwrap();
    // Still leads to its card, which no longer closes it.
    agents.edit_board("p", |b| crate::board::move_card(b, &card_id, CardColumn::Done, 0).map(|_| ((), true))).unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let need = entry(&agents, &id).need;
    assert!(need.closed.is_none() && need.card_id.as_deref() == Some(card_id.as_str()));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_coordinator_adds_its_own_while_it_works_for_another() {
    let root = temp();
    let (agents, _) = host(&root);
    // Agent `b` asked the coordinator something, which it reads now.
    assert!(agents.await_report("b", "c", Some("w1")));
    agents.get("c").unwrap().state.lock().has_read(Some("w1".into()), false, None, 0);
    let id = added(&agents, "c", decision("When?")).await;
    for n in 0..4 {
        added(&agents, "c", todo(&format!("Task {n}"))).await;
    }
    assert!(by(&agents, Some("c"), "needs.add", todo("Task 4")).await.unwrap_err().message.contains("5 open already"));
    // Closed before anybody heard of it: nothing to tell. Changed: still an added one.
    let gone = agents.needs.lock().open().last().unwrap().id.clone();
    by(&agents, Some("c"), "needs.close", json!({ "id": gone })).await.unwrap();
    by(&agents, Some("c"), "needs.update", json!({ "id": id, "reason": "Quiet day." })).await.unwrap();
    let entered = agents.get("c").unwrap().state.lock().entered.clone();
    assert_eq!((entered.len(), entered.iter().all(|e| e.what == EntryChange::Added)), (4, true));

    // The answer is the coordinator's; the other one hears of it, also after a crash, and once.
    agents.edit_needs(|needs, _| Ok((needs.entry(&id)?.senders[0].title.clear(), vec![NeedsEvent::default()]))).unwrap();
    by(&agents, None, "needs.answer", json!({ "id": id, "answer": "Tuesday" })).await.unwrap();
    assert_eq!((left(&agents, "c").len(), left(&agents, "b").len()), (1, 0), "no message, so no turn");
    agents.edit_needs(|needs, _| Ok((needs.entry(&id)?.untold = true, vec![NeedsEvent::default()]))).unwrap();
    crate::write_meta(&agents.get("b").unwrap());
    drop(agents);
    let (agents, _) = host(&root);
    agents.needs_after_restart();
    let news = agents.get("b").unwrap().state.lock().settled.clone();
    assert!(news.len() == 1 && news[0].starts_with("“When?”: the user answered “Tuesday”") && news[0].contains("agentId c"), "{news:?}");
    let message = wrap(&news, "Go on");
    assert_eq!((strip(&message), strip("Go on")), ("Go on", "Go on"));
    let _ = std::fs::remove_dir_all(root);
}
