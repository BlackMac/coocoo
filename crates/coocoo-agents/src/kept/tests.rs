use coocoo_proto::AgentStatus;
use serde_json::json;

use super::*;
use crate::coordinator::Manages;
use crate::relay::tests::{add, ask, fleet, live, reports, secret_request, select, temp};
use crate::state::Life;

/// What waits in the outbox on disk, as `(id, message)`.
fn outbox_of(agent: &Agent) -> Vec<(String, String)> {
    let list: Vec<Value> = coocoo_proto::util::read_json(&agent.dir.join("outbox.json")).unwrap().unwrap_or_default();
    list.iter().map(|e| (e["id"].as_str().unwrap().to_owned(), e["message"].as_str().unwrap().to_owned())).collect()
}

fn read(agent: &Agent) -> Value {
    coocoo_proto::util::read_json(&agent.dir.join("meta.json")).unwrap().unwrap()
}

/// Agents without an omp that could start: what is sent stays in the outbox or is given up, so the
/// tests look at the files right after the answer.
fn answer() -> Value {
    json!({ "answers": [{ "id": "db", "selectedOptions": ["Postgres"] }] })
}

#[tokio::test]
async fn a_dialog_outlives_an_ordered_restart_and_a_crash() {
    for ordered in [true, false] {
        let root = temp();
        {
            let agents = fleet(&root);
            let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
            let _omp = live(&w);
            ask(&w, "q1");
            agents.relay_for_user("c", Manages::Project, "w", "q1", Some("Postgres, it scales.".into())).unwrap();
            write_meta(&agents.get("c").unwrap());
            write_meta(&w);
            if ordered {
                agents.shutdown().await;
            }
        }
        let agents = fleet(&root);
        let (c, w) = (agents.get("c").unwrap(), agents.get("w").unwrap());
        assert_eq!((w.summary().status, w.summary().pending_requests, w.summary().error), (AgentStatus::Waiting, 1, None), "ordered: {ordered}");
        assert!(w.state.lock().restart.is_none(), "it is not woken for nothing");
        agents.relays_after_restart();
        let copy = c.state.lock().relays[0].clone();
        assert_eq!(copy.relay.as_ref().and_then(|r| r.note.as_deref()), Some("Postgres, it scales."), "the copy stays valid");
        let output = agents.handle_method("agents.output", json!({ "id": "w" })).await.unwrap();
        assert_eq!((output["status"].as_str(), output["requests"][0]["id"].as_str()), (Some("waiting"), Some("q1")));

        // Answered in the coordinator's chat; the first answer counts. (In a turn, so that its
        // report stays queued.)
        c.state.lock().outstanding = 1;
        agents.handle_method("agents.respond", json!({ "id": "c", "requestId": copy.id, "response": answer() })).await.unwrap();
        let sent = outbox_of(&w);
        assert_eq!(sent.len(), 1);
        assert_eq!(sent[0].0, "answer:q1");
        assert!(sent[0].1.contains("- Which database?") && sent[0].1.contains("The user answered:\n\nWhich database? → Postgres"), "{}", sent[0].1);
        assert!(read(&w).get("dialogs").is_none(), "no longer open on disk");
        assert!(agents.handle_method("agents.respond", json!({ "id": "w", "requestId": "q1", "response": answer() })).await.is_err());
        assert!(c.state.lock().relays.is_empty());
        assert_eq!(reports(&c).last().unwrap().text.as_deref(), Some("The user answered the request you passed on in your chat: Which database? → Postgres"));
        let _ = std::fs::remove_dir_all(root);
    }
}

#[tokio::test]
async fn an_answer_is_neither_lost_nor_given_twice_when_the_daemon_dies_with_it() {
    let root = temp();
    {
        let agents = fleet(&root);
        let w = add(&agents, "w", "p", Life::Hibernated, |st| st.kept = Vec::new());
        let request = ask(&w, "q1");
        let mut st = w.state.lock();
        st.requests.clear();
        st.kept.push(request.clone());
        st.sync();
        drop(st);
        write_meta(&w);
        // Dies after the message is on disk and before the dialog is taken out of `meta.json`.
        let taken = agents.take_kept(&w, "q1").unwrap();
        agents.leave_message(&w, &message_id("q1"), answer_message(&taken, "The user answered:\n\nPostgres")).unwrap();
        assert!(!w.state.lock().outbox.due(), "held back until that is noted");
        assert_eq!(read(&w)["dialogs"][0]["id"], "q1");
    }
    let agents = fleet(&root);
    let w = agents.get("w").unwrap();
    assert_eq!((w.summary().status, w.summary().pending_requests), (AgentStatus::Hibernated, 0), "not asked again");
    assert!(w.state.lock().outbox.due(), "the next daemon sends it");
    // Left a second time under the same id, it is still one message.
    agents.leave_message(&w, &message_id("q1"), "again".into()).unwrap();
    assert_eq!(outbox_of(&w).len(), 1);
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn permissions_and_own_confirmations_are_not_kept() {
    let root = temp();
    let agents = fleet(&root);
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let x = add(&agents, "x", "p", Life::Live, |st| st.outstanding = 1);
    let _omps = (live(&w), live(&x));
    select(&w, "a1", json!({ "approval": true }));
    select(&x, "own", json!({ OWN: true }));
    agents.shutdown().await;
    for agent in [&w, &x] {
        assert!(agent.state.lock().kept.is_empty());
        assert!(agent.state.lock().restart.is_some(), "told that it was cut off, and asks again");
    }
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_kept_secret_request_saves_the_value_and_never_passes_it_on() {
    let root = temp();
    let agents = fleet(&root);
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let _omp = live(&w);
    secret_request(&w, "s1");
    agents.shutdown().await;
    assert!(agents.handle_method("agents.respond", json!({ "id": "w", "requestId": "s1", "response": { "value": "x" } })).await.is_err());
    // Its omp cannot start: the message is given up once it is this agent's turn to be sent to.
    let sending = w.sending.lock().await;
    agents.handle_method("secrets.provide", json!({ "id": "w", "requestId": "s1", "value": "dummy-value-0815" })).await.unwrap();
    assert!(std::fs::read_to_string(root.join("data/secrets/p.json")).unwrap().contains("dummy-value-0815"));
    let sent = outbox_of(&w);
    assert!(sent[0].1.contains("The user saved DUMMY_TOKEN: use $DUMMY_TOKEN") && !sent[0].1.contains("0815"), "{}", sent[0].1);
    assert_eq!(w.summary().pending_requests, 0);
    // Then the chat has it, and the agent is marked as failed.
    drop(sending);
    let given_up = || w.timeline.lock().last(ItemKind::Error).is_some_and(|i| i.text.as_deref().is_some_and(|t| t.contains("Message not delivered") && t.contains("use $DUMMY_TOKEN")));
    for _ in 0..200 {
        if given_up() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(given_up() && w.summary().error.is_some() && outbox_of(&w).is_empty(), "{:?}", w.timeline.lock().last(ItemKind::Error));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_dialog_goes_with_its_archived_agent() {
    let root = temp();
    let agents = fleet(&root);
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let _omp = live(&w);
    ask(&w, "q1");
    agents.relay_for_user("c", Manages::Project, "w", "q1", None).unwrap();
    agents.shutdown().await;
    agents.handle_method("agents.archive", json!({ "id": "w" })).await.unwrap();
    assert_eq!((w.summary().status, w.summary().pending_requests), (AgentStatus::Stopped, 0));
    assert!(agents.get("c").unwrap().state.lock().relays.is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_note_about_an_open_question_is_taken_off_for_the_chat() {
    let told = wrap("“Which database?”", "go on\n\nplease");
    assert!(told.starts_with("[Coocoo: the user has not answered yet"));
    assert_eq!(strip(&told), "go on\n\nplease");
    assert_eq!(strip("plain"), "plain");
}
