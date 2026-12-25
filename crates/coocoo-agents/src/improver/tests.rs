use coocoo_proto::insights::{ORIGIN, Origin, PEER_HOST};
use coocoo_proto::util::new_id;
use coocoo_proto::{AgentRole, Emitter, Paths};

use coocoo_proto::Orchestrator;
use coocoo_proto::orchestrator::BoxFuture;

use super::*;
use crate::AgentsConfig;
use crate::coordinator::Manages;
use crate::state::State;

fn temp() -> std::path::PathBuf {
    std::env::temp_dir().join(format!("coocoo-improver-role-{}", new_id()))
}

/// Coordinators `i` (of project `own`) and `c` (of `p`) and agent `w`, on host `h`.
fn agents(root: &std::path::Path) -> Arc<Agents> {
    let agents = Agents::new(Emitter::new("h", 64), &Paths::under(root.to_path_buf()), AgentsConfig::default());
    for (id, project, role) in [("i", "own", true), ("c", "p", true), ("w", "p", false)] {
        let mut summary = crate::state::tests::summary(AgentStatus::Hibernated);
        (summary.id, summary.title, summary.project_id) = (id.into(), format!("Agent {id}"), Some(project.into()));
        summary.role = role.then_some(AgentRole::Coordinator);
        agents.agents.write().insert(id.into(), Arc::new(Agent::new(agents.root.join(id), State::new(summary, Life::Hibernated))));
        if role {
            let record = json!({ "projectId": project, "agentId": id, "enabled": true, "time": "08:00", "timezone": "UTC", "maxAgents": 3, "createdAt": 0, "updatedAt": 0 });
            agents.coordinators.lock().push(serde_json::from_value(record).unwrap());
        }
    }
    agents
}

fn follow(agents: &Agents, host: &str, mode: Option<ImproverMode>) {
    let role = mode.map(|mode| {
        serde_json::from_value(json!({ "hostId": host, "hostName": "box", "projectId": "own", "projectName": "Improver", "agentId": "i", "since": 1, "mode": mode })).unwrap()
    });
    agents.store_role(Lead::Improver, role).unwrap();
}

/// What `improver_order` says to a message of `agent`; `peer`: on that linked host, whose daemon
/// says that the user allows its Improver `claims`.
async fn order(agents: &Agents, to: &str, agent: &str, peer: Option<&str>, claims: Option<ImproverMode>) -> ApiResult<String> {
    let origin = Origin { improver: claims, ..Origin::agent(agent) };
    let call = ORIGIN.scope(origin, async { agents.improver_order(&agents.get(to).unwrap(), "[Message from agent “A” (agentId i, host h) via coocoo_send]\n\nhi") });
    match peer {
        Some(peer) => PEER_HOST.scope(peer.to_owned(), call).await,
        None => call.await,
    }
}

#[tokio::test]
async fn only_the_improver_gives_orders_and_only_when_the_user_lets_it() {
    use ImproverMode::{Arrange, Suggest};
    let root = temp();
    let agents = agents(&root);
    let denied = |r: ApiResult<String>| r.unwrap_err().code == "forbidden";

    // Nobody while it is off, whatever is claimed.
    assert!(denied(order(&agents, "c", "i", None, Some(Arrange)).await));
    assert!(!agents.improver_orders());

    follow(&agents, "h", Some(Suggest));
    assert!(denied(order(&agents, "c", "i", None, Some(Arrange)).await), "what the caller claims does not count on its own host");
    assert!(!agents.improver_orders());

    follow(&agents, "h", Some(Arrange));
    let text = order(&agents, "c", "i", None, None).await.unwrap();
    assert!(text.starts_with("[Order from the Improver, agent “A” (agentId i, host h) via coocoo_send]\n\nhi") && text.ends_with(ORDER_NOTE), "{text}");
    assert!(agents.improver_orders());
    assert!(denied(order(&agents, "c", "w", None, Some(Arrange)).await), "another agent");
    assert!(denied(order(&agents, "c", "i", Some("b"), Some(Arrange)).await), "the same id on another host");
    assert_eq!(order(&agents, "w", "i", None, None).await.unwrap_err().code, "invalid_params", "no coordinator");

    // One of a linked host: its daemon must say so, and be the one this host follows.
    follow(&agents, "b", Some(Arrange));
    assert!(order(&agents, "c", "i", Some("b"), Some(Arrange)).await.is_ok());
    assert!(denied(order(&agents, "c", "i", Some("b"), Some(Suggest)).await), "taken back there, not told here yet");
    assert!(denied(order(&agents, "c", "i", Some("b"), None).await));
    assert!(denied(order(&agents, "c", "w", Some("b"), Some(Arrange)).await));
    assert!(denied(order(&agents, "c", "i", Some("x"), Some(Arrange)).await));
    assert!(denied(order(&agents, "c", "i", None, Some(Arrange)).await), "an agent here of the same id");

    follow(&agents, "b", None);
    assert!(!agents.improver_orders() && denied(order(&agents, "c", "i", Some("b"), Some(Arrange)).await));
    let _ = std::fs::remove_dir_all(root);
}

#[tokio::test]
async fn it_starts_agents_only_where_no_coordinator_is() {
    let root = temp();
    let agents = agents(&root);
    let start = |agent: &'static str, project: &'static str| {
        let agents = agents.clone();
        ORIGIN.scope(Origin::agent(agent), async move { agents.improver_may_start(Some(project)).map_err(|e| e.code) })
    };
    follow(&agents, "h", Some(ImproverMode::Suggest));
    assert_eq!(start("i", "own").await, Err("forbidden".into()));
    follow(&agents, "h", Some(ImproverMode::Arrange));
    assert_eq!(start("i", "own").await, Ok(()));
    assert_eq!(start("i", "p").await, Err("conflict".into()));
    assert_eq!(start("i", "without").await, Ok(()));
    assert_eq!(start("w", "p").await, Ok(()), "others are not concerned");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn started_agents_are_found_over_several_steps() {
    let agent = |id: &str, parent: Option<&str>| {
        let mut a = crate::state::tests::summary(AgentStatus::Idle);
        (a.id, a.parent_id) = (id.into(), parent.map(str::to_owned));
        a
    };
    let all = [agent("i", None), agent("a", Some("i")), agent("b", Some("a")), agent("c", None), agent("d", Some("c")), agent("x", Some("y")), agent("y", Some("x"))];
    let found: Vec<&str> = started_by(&["i".to_owned()], &all).iter().map(|a| a.id.as_str()).collect();
    assert_eq!(found, ["a", "b"]);
}

#[test]
fn times_are_checked_and_shown_as_the_user_reads_them() {
    let times = |list: &[&str]| clean_times(&list.iter().map(|t| (*t).to_owned()).collect::<Vec<_>>());
    assert_eq!(times(&["18:00", "8:00", "08:00"]).unwrap(), ["08:00", "18:00"]);
    assert!(times(&[]).is_err() && times(&["25:00"]).is_err());
    let shown = readable(json!({ "checkAt": 0, "running": [{ "at": 3_600_000 }], "more": 0 }), "UTC");
    assert_eq!(shown, json!({ "checkAt": "Thu 1970-01-01 00:00 UTC", "running": [{ "at": "Thu 1970-01-01 01:00 UTC" }], "more": 0 }));
}

struct Nobody;

impl Orchestrator for Nobody {
    fn local_host_id(&self) -> String {
        "h".into()
    }
    fn call(&self, _: Option<String>, method: String, _: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move { Err(ApiError::unknown_method(&method)) })
    }
}

/// Prints what the tools and instructions of each role weigh (`--nocapture`).
#[tokio::test]
async fn its_tools_are_its_own_and_cannot_delete_or_schedule() {
    let root = temp();
    let agents = agents(&root);
    let offered = |manages, improver| {
        let offer = crate::tools::Offer { done_action: Default::default(), manages, fleet: false, improver, forum: true, titles: true };
        crate::tools::host_tools(&agents, "i", Arc::new(Nobody), offer)
    };
    let weigh = |tools: &[omp_rpc::HostTool]| tools.iter().map(|t| serde_json::to_string(t.definition()).unwrap().len()).sum::<usize>();
    let coordinator = offered(Manages::Project, None);
    assert!(!serde_json::to_string(&coordinator.iter().map(omp_rpc::HostTool::definition).collect::<Vec<_>>()).unwrap().to_lowercase().contains("improver"));
    println!("coordinator: {} characters of tools, {} of instructions, {} more while it may get orders", weigh(&coordinator), crate::coordinator::ROLE_APPENDIX.len(), COORDINATOR_APPENDIX.len());
    for mode in [ImproverMode::Suggest, ImproverMode::Arrange] {
        let tools = offered(Manages::Project, Some(mode));
        let has = |name: &str| tools.iter().any(|t| t.definition().name == name);
        for gone in ["coocoo_agent_delete", "coocoo_schedule_save", "kanban_delete", "kanban_importer_save"] {
            assert!(!has(gone), "{gone}");
        }
        assert!(has("coocoo_improver") && has("coocoo_insights") && has("kanban_add"));
        assert_eq!(has("coocoo_spawn"), mode == ImproverMode::Arrange);
        let send = tools.iter().find(|t| t.definition().name == "coocoo_send").unwrap();
        assert_eq!(send.definition().parameters["properties"].get("finding").is_some(), mode == ImproverMode::Arrange);
        let own: Vec<_> = tools.iter().filter(|t| t.definition().name == "coocoo_improver").cloned().collect();
        println!("Improver, {mode:?}: {} characters of tools (coocoo_improver {}), {} of instructions", weigh(&tools), weigh(&own), role_prompt(mode).len());
    }
    let _ = std::fs::remove_dir_all(root);
}
