use coocoo_proto::insights::{ORIGIN, Origin};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::{AgentRole, Emitter, Orchestrator, Paths};

use super::*;
use crate::AgentsConfig;
use crate::relay::tests::{add, ask, temp};

/// Projects `p` (with coordinator `c`) and `q` of this host, `far` of the linked host `old`, and
/// what GitHub says about pull requests.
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
                (None, "git.prState") => match self.prs.lock().get(p["url"].as_str().unwrap()) {
                    Some(state) => Ok(json!({ "state": state })),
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
    json!({ "kind": "decision", "title": title, "reason": "Tested; Tuesday is quiet.", "options": ["Tuesday", "After the sale"], "recommended": "Tuesday" })
}

fn todo(title: &str) -> Value {
    json!({ "kind": "todo", "title": title, "reason": "Only you have the login." })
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
    for part in ["[From the user's list “Needs you”: an answer]", "When should the checkout go live?", "The user answered (as you recommended): Tuesday"] {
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
    assert!(clean_due("2027-02-30").is_err() && clean_due("2027-02-28").is_ok());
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
