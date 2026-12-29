use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc;
use std::time::Duration;

use coocoo_proto::util::new_id;
use coocoo_proto::{AgentRole, AgentStatus, AgentSummary, Coordinator, Emitter, Paths, TimelineItem};
use omp_rpc::{Client, ClientOptions};
use serde_json::json;

use super::*;
use crate::AgentsConfig;
use crate::state::{Proc, State};

const DUMMY: &str = "dummy-SECRET-value-4711";

pub(crate) fn temp() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("coocoo-relay-{}", new_id()))
}

/// A daemon's agents with coordinator `c` of project `p`, in a turn so its reports stay queued.
pub(crate) fn fleet(root: &std::path::Path) -> Arc<Agents> {
    let agents = Agents::new(Emitter::new("h", 4096), &Paths::under(root.to_path_buf()), AgentsConfig::default());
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
        add(&agents, "c", "p", Life::Live, |s| {
            s.summary.role = Some(AgentRole::Coordinator);
            s.summary.title = "Coordinator".into();
            s.outstanding = 1;
        });
    }
    agents
}

pub(crate) fn add(agents: &Agents, id: &str, project: &str, life: Life, edit: impl FnOnce(&mut State)) -> Arc<Agent> {
    let mut summary: AgentSummary = crate::state::tests::summary(AgentStatus::Idle);
    (summary.id, summary.title, summary.project_id) = (id.into(), format!("Agent {id}"), Some(project.into()));
    let mut state = State::new(summary, life);
    edit(&mut state);
    state.sync();
    let agent = Arc::new(Agent::new(agents.root.join(id), state));
    agents.agents.write().insert(id.into(), agent.clone());
    agent
}

/// The frames a fake omp process of an agent receives.
pub(crate) struct Omp {
    frames: mpsc::Receiver<Value>,
    _out: std::io::PipeWriter,
}

impl Omp {
    /// `None`: nothing came for long, even on a busy machine.
    pub(crate) fn next(&self) -> Option<Value> {
        self.frames.recv_timeout(Duration::from_secs(20)).ok()
    }

    pub(crate) fn gets_nothing(&self) -> bool {
        self.frames.recv_timeout(Duration::from_millis(500)).is_err()
    }
}

/// Give `agent` a live process that only records what it is sent.
pub(crate) fn live(agent: &Agent) -> Omp {
    let (client_read, mut server_write) = std::io::pipe().unwrap();
    let (server_read, client_write) = std::io::pipe().unwrap();
    server_write.write_all(b"{\"type\":\"ready\"}\n").unwrap();
    let (client, _events) = Client::from_io(client_read, client_write, ClientOptions::default()).unwrap();
    let (tx, frames) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(server_read).lines() {
            let Ok(line) = line else { return };
            if let Ok(frame) = serde_json::from_str::<Value>(&line) {
                let _ = tx.send(frame);
            }
        }
    });
    let mut st = agent.state.lock();
    st.proc = Some(Proc { client: Arc::new(client), pid: 0, redactor: Arc::default(), stamp: None, _cgroup: None });
    st.life = Life::Live;
    st.sync();
    Omp { frames, _out: server_write }
}

pub(crate) fn ask(agent: &Agent, id: &str) -> UiRequest {
    let request = UiRequest {
        id: id.into(),
        agent_id: agent.id.clone(),
        method: "ask".into(),
        payload: json!({
            "type": "extension_ui_request", "method": "ask", "id": id,
            "questions": [{
                "id": "db", "question": "Which database?", "recommended": 1,
                "options": [{ "label": "SQLite", "description": "one file" }, { "label": "Postgres" }],
            }],
        }),
        created_at: now_ms(),
        relay: None,
    };
    agent.state.lock().add_request(request.clone());
    request
}

pub(crate) fn select(agent: &Agent, id: &str, extra: Value) -> UiRequest {
    let mut payload = json!({ "type": "extension_ui_request", "method": "select", "id": id, "title": "Deploy where?", "options": ["staging", "prod"] });
    if let (Value::Object(p), Value::Object(e)) = (&mut payload, extra) {
        p.extend(e);
    }
    let request = UiRequest { id: id.into(), agent_id: agent.id.clone(), method: "select".into(), payload, created_at: now_ms(), relay: None };
    agent.state.lock().add_request(request.clone());
    request
}

pub(crate) fn secret_request(agent: &Agent, id: &str) -> UiRequest {
    let request = UiRequest {
        id: id.into(),
        agent_id: agent.id.clone(),
        method: "secret".into(),
        payload: json!({ "method": "secret", "name": "DUMMY_TOKEN", "description": "For the test API", "projectId": "p", "projectName": "P" }),
        created_at: now_ms(),
        relay: None,
    };
    agent.state.lock().add_request(request.clone());
    request
}

fn assistant(agent: &Agent, text: &str) {
    let mut tl = agent.timeline.lock();
    let seq = tl.alloc();
    let item = TimelineItem { seq, id: seq.to_string(), ts: now_ms(), kind: ItemKind::Assistant, text: Some(text.into()), tool: None, partial: false, images: Vec::new(), from: Vec::new(), quiet: None };
    tl.upsert(&item).unwrap();
}

pub(crate) fn timeline(agent: &Agent) -> String {
    std::fs::read_to_string(agent.dir.join("timeline.jsonl")).unwrap_or_default()
}

/// Let the notices written off the caller's thread land.
async fn settle() {
    tokio::time::sleep(Duration::from_millis(300)).await;
}

/// Wait for a notice with `text` in the agent's chat.
async fn noticed(agent: &Agent, text: &str) {
    for _ in 0..500 {
        if timeline(agent).contains(text) {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no “{text}” in {}", timeline(agent));
}

pub(crate) fn reports(agent: &Agent) -> Vec<Report> {
    agent.state.lock().reports.clone()
}

#[tokio::test]
async fn the_report_and_the_tools_carry_what_is_asked() {
    let root = temp();
    let agents = fleet(&root);
    let c = agents.get("c").unwrap();
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    assert!(agents.await_report("c", "w", None));
    assistant(&w, "Both work; Postgres scales better, SQLite is simpler.");
    let request = ask(&w, "q1");
    agents.request_opened(&w, &request);
    let due = reports(&c);
    assert_eq!(due.len(), 1);
    assert_eq!((due[0].outcome, due[0].request_id.as_deref()), (Outcome::Waiting, Some("q1")));
    let message = crate::report::report_message(&due, "h", false);
    for part in [
        "is waiting for the user]",
        "Its last text before asking:\nBoth work; Postgres scales better, SQLite is simpler.",
        "\"requestId\": \"q1\"",
        "\"kind\": \"ask\"",
        "\"question\": \"Which database?\"",
        "\"label\": \"Postgres\"",
        "\"recommended\": 1",
        "coocoo_request_answer",
        "coocoo_request_relay",
    ] {
        assert!(message.contains(part), "{part}: {message}");
    }
    // People get the question alone.
    assert_eq!(due[0].shown.as_deref(), Some("Which database?"));
    // A second dialog is reported too; one closed before the report went out is not.
    let second = select(&w, "q2", json!({}));
    agents.request_opened(&w, &second);
    w.state.lock().resolve_request("q2");
    c.state.lock().outstanding = 0;
    let (sent, _) = agents.due_reports(&c).unwrap();
    assert_eq!(sent.iter().map(|r| r.request_id.clone().unwrap()).collect::<Vec<_>>(), ["q1"]);

    // `agents.output` (coocoo_output, coocoo_wait) and the agents list carry the content.
    let output = agents.handle_method("agents.output", json!({ "id": "w" })).await.unwrap();
    assert_eq!(output["requests"][0]["payload"]["questions"][0]["question"], "Which database?");
    let view = request_view(&agents.open_requests("w")[0], true);
    assert_eq!(view["questions"][0]["options"][1]["label"], "Postgres");
    assert!(view.get("type").is_none() && view.get("id").is_none());
    assert!(request_view(&request, false).get("answerWith").is_none());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_view_leaves_images_out_and_names_who_must_answer() {
    let image = format!("data:image/png;base64,{}", "A".repeat(5000));
    let form = UiRequest {
        id: "f".into(),
        agent_id: "w".into(),
        method: "form".into(),
        payload: json!({ "method": "form", "html": format!("<form><img src=\"{image}\" alt=\"Mock\"><input name=\"n\" value=\"3\"></form>") }),
        created_at: 0,
        relay: None,
    };
    let view = request_view(&form, true);
    let html = view["html"].as_str().unwrap();
    assert!(html.contains("<img src=\"data:…\" alt=\"Mock\">") && html.contains("value=\"3\""), "{html}");
    let approval = UiRequest { method: "select".into(), payload: json!({ "title": "Run rm -rf build?", "options": ["Allow", "Deny"], "approval": true }), ..form.clone() };
    assert!(super::approval(&approval));
    assert!(request_view(&approval, true)["answerWith"].as_str().unwrap().contains("only the user"));
}

/// omp takes back a tool call while the user is asked to confirm it (they stop the turn): the
/// dialog closes, and the agent stays usable. It once hung with everything that looks at it.
#[tokio::test(flavor = "multi_thread")]
async fn a_confirmation_closes_when_its_tool_call_is_cancelled() {
    let root = temp();
    let agents = fleet(&root);
    let c = agents.get("c").unwrap();
    agents.handle();
    let me = agents.clone();
    let tool = omp_rpc::HostTool::new("remove", "", Map::new(), move |_, ctx| {
        let ask = crate::coordinator::Confirmation { title: "Remove it?".into(), message: String::new(), yes: "Remove", danger: true };
        me.confirm("c", ask, ctx).map(|yes| yes.to_string().into()).map_err(Into::into)
    });
    let (client_read, mut omp_out) = std::io::pipe().unwrap();
    let (omp_in, client_write) = std::io::pipe().unwrap();
    let mut omp_answers = omp_out.try_clone().unwrap();
    std::thread::spawn(move || {
        for line in BufReader::new(omp_in).lines().map_while(Result::ok) {
            let frame: Value = serde_json::from_str(&line).unwrap();
            if frame["type"] == "set_host_tools" {
                let answer = json!({ "type": "response", "id": frame["id"], "command": "set_host_tools", "success": true, "data": { "toolNames": ["remove"] } });
                writeln!(omp_answers, "{answer}").unwrap();
            }
        }
    });
    let mut send = move |frame: Value| writeln!(omp_out, "{frame}").unwrap();
    send(json!({ "type": "ready" }));
    let options = ClientOptions { tools: vec![tool], ..ClientOptions::default() };
    let (client, _events) = Client::from_io(client_read, client_write, options).unwrap();
    c.state.lock().proc = Some(Proc { client: Arc::new(client), pid: 0, redactor: Arc::default(), stamp: None, _cgroup: None });
    send(json!({ "type": "host_tool_call", "id": "h1", "toolCallId": "t1", "toolName": "remove", "arguments": {} }));
    // Never waits for the lock itself: with the fault that would hang the test, too.
    let open = || c.state.try_lock_for(Duration::from_secs(5)).expect("the agent is locked for good").requests.len();
    let until = async |n: usize| {
        for _ in 0..2000 {
            if open() == n {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{} dialogs open, not {n}", open());
    };
    until(1).await;
    send(json!({ "type": "host_tool_cancel", "id": "x1", "targetId": "h1" }));
    until(0).await;
    // What follows the closing needs the agent as well.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(open(), 0);
    assert!(agents.confirmations.lock().is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[tokio::test]
async fn an_answer_by_the_coordinator_reaches_the_agent_and_says_who_gave_it() {
    let root = temp();
    let agents = fleet(&root);
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let omp = live(&w);
    ask(&w, "q1");
    // Answers that do not fit the question are refused before anything goes out.
    let wrong = json!({ "answers": [{ "id": "db", "selectedOptions": ["MySQL"] }] });
    assert!(agents.answer_for_user("c", Manages::Project, "w", "q1", wrong).is_err());
    assert!(agents.answer_for_user("c", Manages::Project, "w", "q1", json!({ "value": "x" })).is_err());
    let result = agents
        .answer_for_user("c", Manages::Project, "w", "q1", json!({ "answers": [{ "id": "db", "selectedOptions": ["Postgres"] }] }))
        .unwrap();
    assert!(result.contains("Which database? → Postgres"), "{result}");
    let frame = omp.next().expect("the answer went to omp");
    assert_eq!((frame["type"].as_str(), frame["id"].as_str()), (Some("extension_ui_response"), Some("q1")));
    assert_eq!(frame["answers"][0]["selectedOptions"], json!(["Postgres"]));
    assert!(w.state.lock().requests.is_empty());
    assert_eq!(w.summary().status, AgentStatus::Running);
    // Answered once: a second answer finds nothing.
    assert!(agents.answer_for_user("c", Manages::Project, "w", "q1", json!({ "cancelled": true })).is_err());
    settle().await;
    assert!(timeline(&w).contains("Answered by “Coordinator” for the user: Which database? → Postgres"), "{}", timeline(&w));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn what_is_the_users_alone_is_refused() {
    let root = temp();
    let agents = fleet(&root);
    let c = agents.get("c").unwrap();
    let w = add(&agents, "w", "p", Life::Live, |_| {});
    add(&agents, "elsewhere", "q", Life::Live, |_| {});
    let _omp = live(&w);
    secret_request(&w, "s1");
    select(&w, "a1", json!({ "approval": true }));
    select(&w, "plan", json!({ "planFilePath": "/tmp/plan.md" }));
    let confirm = ask(&w, "conf");
    let (tx, _rx) = tokio::sync::oneshot::channel();
    agents.confirmations.lock().insert(confirm.id.clone(), tx);
    for (id, why) in [("s1", "secret"), ("a1", "permission"), ("plan", "permission"), ("conf", "Coocoo's own confirmation")] {
        let err = agents.answer_for_user("c", Manages::Project, "w", id, json!({ "cancelled": true })).unwrap_err();
        assert!(err.message.contains(why), "{id}: {}", err.message);
    }
    // Coocoo's own confirmations are not passed on either; secrets and permissions are.
    assert!(agents.relay_for_user("c", Manages::Project, "w", "conf", None).is_err());
    for id in ["s1", "a1"] {
        agents.relay_for_user("c", Manages::Project, "w", id, None).unwrap();
    }
    // Its own requests, other projects' agents, and agents that manage nobody.
    let own = select(&c, "mine", json!({}));
    assert!(agents.answer_for_user("c", Manages::Project, "c", &own.id, json!({ "value": "prod" })).is_err());
    assert!(agents.relay_for_user("c", Manages::Project, "c", &own.id, None).is_err());
    select(&agents.get("elsewhere").unwrap(), "e1", json!({}));
    assert!(agents.answer_for_user("c", Manages::Project, "elsewhere", "e1", json!({ "value": "prod" })).is_err());
    let plain = select(&w, "p1", json!({}));
    assert!(agents.answer_for_user("w", Manages::Nothing, "c", &own.id, json!({ "value": "prod" })).is_err());
    assert!(agents.relay_for_user("w", Manages::Nothing, "c", &own.id, None).is_err());
    // A coordinator switched off manages nothing any more.
    agents.coordinators.lock()[0].enabled = false;
    assert!(agents.answer_for_user("c", Manages::Project, "w", &plain.id, json!({ "value": "prod" })).is_err());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_relayed_request_is_answered_from_the_coordinators_chat() {
    let root = temp();
    let agents = fleet(&root);
    let c = agents.get("c").unwrap();
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let omp = live(&w);
    let request = select(&w, "q1", json!({}));
    let mut events = agents.emitter.subscribe();
    agents.relay_for_user("c", Manages::Project, "w", "q1", Some("I would pick staging first.".into())).unwrap();
    // Idempotent.
    assert!(agents.relay_for_user("c", Manages::Project, "w", "q1", None).unwrap().contains("already waits"));
    let copy = {
        let st = c.state.lock();
        assert_eq!(st.relays.len(), 1);
        // The coordinator needs the user, but is not blocked on a dialog of its own.
        assert_eq!((st.summary.pending_requests, st.summary.status), (1, AgentStatus::Running));
        assert!(st.requests.is_empty());
        st.relays[0].clone()
    };
    assert_eq!(copy.agent_id, "c");
    assert_eq!(copy.payload, request.payload);
    let relay = copy.relay.clone().unwrap();
    assert_eq!((relay.agent_id.as_str(), relay.request_id.as_str(), relay.agent_title.as_str()), ("w", "q1", "Agent w"));
    assert_eq!(relay.note.as_deref(), Some("I would pick staging first."));
    let announced = events.recv().await.unwrap();
    assert_eq!(announced.name, events::AGENT_REQUEST);
    assert!(announced.json.contains("\"agentId\":\"c\"") && announced.json.contains("\"relay\""));
    // The coordinator's chat lists it with its own dialogs.
    let detail = agents.handle_method("agents.get", json!({ "id": "c" })).await.unwrap();
    assert_eq!(detail["requests"][0]["id"], copy.id.as_str());

    agents.handle_method("agents.respond", json!({ "id": "c", "requestId": copy.id, "response": { "value": "staging" } })).await.unwrap();
    let frame = omp.next().unwrap();
    assert_eq!((frame["id"].as_str(), frame["value"].as_str()), (Some("q1"), Some("staging")));
    assert!(w.state.lock().requests.is_empty());
    assert!(c.state.lock().relays.is_empty());
    assert_eq!(c.summary().pending_requests, 0);
    let due = reports(&c);
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].outcome, Outcome::Closed);
    assert_eq!(due[0].text.as_deref(), Some("The user answered the request you passed on in your chat: staging"));
    settle().await;
    assert!(timeline(&w).contains("Answered by the user in the chat of “Coordinator”: staging"), "{}", timeline(&w));
    assert!(timeline(&w).contains("Passed on to the user in the chat of “Coordinator”."));
    assert!(timeline(&c).contains("“Agent w”'s request was answered here: staging"), "{}", timeline(&c));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn the_first_answer_wins() {
    let root = temp();
    let agents = fleet(&root);
    let c = agents.get("c").unwrap();
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let omp = live(&w);
    select(&w, "q1", json!({}));
    agents.relay_for_user("c", Manages::Project, "w", "q1", None).unwrap();
    let copy = c.state.lock().relays[0].id.clone();
    // The user answers in the agent's own chat first.
    agents.handle_method("agents.respond", json!({ "id": "w", "requestId": "q1", "response": { "value": "prod" } })).await.unwrap();
    assert!(c.state.lock().relays.is_empty(), "the copy closed with the original");
    let late = agents.handle_method("agents.respond", json!({ "id": "c", "requestId": copy, "response": { "value": "staging" } })).await;
    assert!(late.is_err());
    assert!(agents.answer_for_user("c", Manages::Project, "w", "q1", json!({ "value": "staging" })).is_err());
    assert_eq!(omp.next().unwrap()["value"], "prod");
    assert!(omp.gets_nothing(), "answered once");
    assert_eq!(reports(&c)[0].text.as_deref(), Some("The user answered the request you passed on in its own chat: prod"));

    // The other way round: the copy first, the original's chat second.
    select(&w, "q2", json!({}));
    agents.relay_for_user("c", Manages::Project, "w", "q2", None).unwrap();
    let copy = c.state.lock().relays[0].id.clone();
    agents.handle_method("agents.respond", json!({ "id": "c", "requestId": copy, "response": { "cancelled": true } })).await.unwrap();
    assert!(agents.handle_method("agents.respond", json!({ "id": "w", "requestId": "q2", "response": { "value": "prod" } })).await.is_err());
    assert_eq!(omp.next().unwrap()["cancelled"], true);
    assert!(omp.gets_nothing());
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_request_that_vanishes_closes_its_copy() {
    let root = temp();
    let agents = fleet(&root);
    let c = agents.get("c").unwrap();
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let request = select(&w, "q1", json!({}));
    agents.relay_for_user("c", Manages::Project, "w", "q1", None).unwrap();
    // omp withdrew it (abort, timeout).
    let resolved = w.state.lock().resolve_request("q1").unwrap();
    agents.request_closed(&w, &resolved, End::Withdrawn);
    assert!(c.state.lock().relays.is_empty());
    assert!(reports(&c)[0].text.as_deref().unwrap().contains("withdrew the request"));
    // It went with the process.
    let again = select(&w, "q2", json!({}));
    agents.relay_for_user("c", Manages::Project, "w", "q2", None).unwrap();
    let (_, dropped) = w.state.lock().take_process(Life::Crashed);
    agents.requests_dropped(&w, &dropped);
    assert!(c.state.lock().relays.is_empty());
    assert!(reports(&c)[1].text.as_deref().unwrap().contains("process ended"));
    assert_ne!(request.id, again.id);
    // The coordinator's process going away keeps what it passed on.
    select(&w, "q3", json!({}));
    w.state.lock().life = Life::Live;
    agents.relay_for_user("c", Manages::Project, "w", "q3", None).unwrap();
    let (_, own) = c.state.lock().take_process(Life::Hibernated);
    assert!(own.is_empty());
    assert_eq!((c.summary().status, c.summary().pending_requests), (AgentStatus::Hibernated, 1));
    settle().await;
    assert!(timeline(&c).contains("withdrew its request"), "{}", timeline(&c));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn a_secret_passed_on_never_reaches_the_coordinator() {
    let root = temp();
    let agents = fleet(&root);
    let c = agents.get("c").unwrap();
    let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
    let mut events = agents.emitter.subscribe();
    secret_request(&w, "s1");
    let mut answer = agents.test_secret_waiter("w", "s1", "DUMMY_TOKEN");
    let relayed = agents.relay_for_user("c", Manages::Project, "w", "s1", Some("Needed for the import.".into())).unwrap();
    assert!(relayed.contains("never the value"));
    let copy = c.state.lock().relays[0].clone();
    assert_eq!(copy.method, "secret");
    // Never through agents.respond, and never answered by the coordinator.
    assert!(agents.handle_method("agents.respond", json!({ "id": "c", "requestId": copy.id, "response": { "value": DUMMY } })).await.is_err());
    assert!(agents.answer_for_user("c", Manages::Project, "w", "s1", json!({ "value": DUMMY })).is_err());

    agents.handle_method("secrets.provide", json!({ "id": "c", "requestId": copy.id, "value": DUMMY })).await.unwrap();
    assert!(matches!(answer.try_recv(), Ok(crate::secret::Answer::Provided(_))), "the asking agent got it");
    let stored = std::fs::read_to_string(root.join("data/secrets/p.json")).unwrap();
    assert!(stored.contains(DUMMY), "it is in the store");
    assert!(w.state.lock().requests.is_empty() && c.state.lock().relays.is_empty());
    let due = reports(&c);
    assert_eq!(due[0].text.as_deref(), Some("The user saved the secret DUMMY_TOKEN in your chat. You do not see its value; “Agent w” gets it as $DUMMY_TOKEN."));
    let message = crate::report::report_message(&due, "h", false);
    // A second provide finds nothing open.
    assert!(agents.handle_method("secrets.provide", json!({ "id": "c", "requestId": copy.id, "value": "other-value" })).await.is_err());

    settle().await;
    crate::write_meta(&c);
    crate::write_meta(&w);
    // Nothing on the coordinator's side holds the value: report, timeline, meta.json, events.
    assert!(!message.contains(DUMMY), "{message}");
    for file in walk(&c.dir) {
        let text = std::fs::read_to_string(&file).unwrap_or_default();
        assert!(!text.contains(DUMMY), "{}", file.display());
    }
    assert!(timeline(&c).contains("The user saved DUMMY_TOKEN for “Agent w” here."), "{}", timeline(&c));
    while let Ok(event) = events.try_recv() {
        assert!(!event.json.contains(DUMMY), "{} {}", event.name, event.json);
    }
    // Nor does the asking agent's side.
    for file in walk(&w.dir) {
        assert!(!std::fs::read_to_string(&file).unwrap_or_default().contains(DUMMY), "{}", file.display());
    }

    // Declined in the coordinator's chat.
    secret_request(&w, "s2");
    let mut declined = agents.test_secret_waiter("w", "s2", "DUMMY_TOKEN");
    agents.relay_for_user("c", Manages::Project, "w", "s2", None).unwrap();
    let copy = c.state.lock().relays[0].id.clone();
    agents.handle_method("agents.respond", json!({ "id": "c", "requestId": copy, "response": { "cancelled": true } })).await.unwrap();
    assert!(matches!(declined.try_recv(), Ok(crate::secret::Answer::Declined)));
    assert_eq!(reports(&c)[1].text.as_deref(), Some("The user declined to provide the secret DUMMY_TOKEN in your chat."));
    let _ = std::fs::remove_dir_all(root);
}

fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files.extend(walk(&path));
        } else {
            files.push(path);
        }
    }
    files
}

#[tokio::test]
async fn a_relay_open_at_a_restart_is_offered_again() {
    let root = temp();
    {
        let agents = fleet(&root);
        let c = agents.get("c").unwrap();
        let w = add(&agents, "w", "p", Life::Live, |st| st.outstanding = 1);
        // A permission: it makes no sense without the call it is for.
        select(&w, "q1", json!({ "approval": true }));
        agents.relay_for_user("c", Manages::Project, "w", "q1", Some("Staging first.".into())).unwrap();
        settle().await;
        // The daemon dies: the copy is in meta.json, the dialog in no process any more.
        crate::write_meta(&c);
        crate::write_meta(&w);
    }
    let agents = fleet(&root);
    let (c, w) = (agents.get("c").unwrap(), agents.get("w").unwrap());
    assert_eq!(c.state.lock().relays.len(), 1, "persisted");
    agents.relays_after_restart();
    assert!(c.state.lock().relays.is_empty());
    assert_eq!(c.summary().pending_requests, 0);
    assert_eq!(w.state.lock().relay_again, vec![RelayAgain { owner_id: "c".into(), host: None, note: Some("Staging first.".into()) }]);
    // Resumed, it asks again: passed on again, with the note.
    w.state.lock().life = Life::Live;
    let request = select(&w, "q9", json!({}));
    agents.request_opened(&w, &request);
    let copy = c.state.lock().relays[0].clone();
    assert_eq!(copy.relay.as_ref().map(|r| (r.request_id.as_str(), r.note.as_deref())), Some(("q9", Some("Staging first."))));
    assert!(w.state.lock().relay_again.is_empty(), "once");
    noticed(&c, "cut off when Coocoo restarted").await;
    noticed(&c, "asks again after the restart").await;
    // A turn that ends without asking again drops the offer.
    w.state.lock().relay_again = vec![RelayAgain { owner_id: "c".into(), host: None, note: None }];
    agents.relay_turn_ended(&w);
    assert!(w.state.lock().relay_again.is_empty());
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn answers_read_as_text() {
    let request = UiRequest {
        id: "c".into(),
        agent_id: "w".into(),
        method: "confirm".into(),
        payload: json!({ "title": "Delete?", "yesLabel": "Delete" }),
        created_at: 0,
        relay: None,
    };
    let body = |v: Value| v.as_object().unwrap().clone();
    assert_eq!(answer_text(&request, &body(json!({ "confirmed": true }))), "Delete");
    assert_eq!(answer_text(&request, &body(json!({ "confirmed": false }))), "No");
    assert_eq!(answer_text(&request, &body(json!({ "cancelled": true }))), "dismissed");
    assert_eq!(answer_text(&request, &body(json!({ "data": { "extras": ["a", "b"] } }))), "extras: [\"a\",\"b\"]");
    assert_eq!(answer_text(&request, &body(json!({ "data": { "size": "L" } }))), "size: L");
}
