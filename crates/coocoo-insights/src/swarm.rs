//! `insights.swarm`: this host's part of the Swarm view, counted from its usage log.
//!
//! - A message is a successful `agents.prompt`. Only the host the receiver runs on logs it, so one
//!   between hosts counts exactly once; its sender is in `meta.by`.
//! - `actor: "user"` without a `device` came through an interface (the OpenAI-compatible API,
//!   another WebSocket client) and was not necessarily written by a person: counted apart, as in
//!   the Stats tab. What Coocoo itself sends (`prompt.daemon`) is nobody's message.
//! - A turn is a `turn.start`. An agent that only ended one in the period is listed without any:
//!   it may have sent messages from that turn.
//! - Who started an agent is in `agent.created`; `agents.create` and `boards.cardStart` log the
//!   same start again.
//!
//! Only ids, counts and times leave the host: titles and states come with the list of agents, and
//! an agent that is not in it was deleted.

use std::collections::{BTreeMap, HashMap};

use coocoo_proto::insights::{Actor, InsightEvent};
use coocoo_proto::{AgentStatus, AgentSummary};
use serde::{Deserialize, Serialize};

use crate::ledger::LedgerAgent;

const DAY_MS: i64 = 86_400_000;
/// How far back the start of an agent is looked up.
const STARTS_DAYS: i64 = 90;

/// Longest period.
pub const MAX_DAYS: u32 = 90;

/// The event kinds [`count`] reads.
pub const KINDS: &[&str] = &["agents.prompt", "turn.start", "turn.end", "agent.created"];

/// From when on [`count`] needs events for a period that begins at `from`.
pub fn read_from(from: i64, to: i64) -> i64 {
    from.min(to - STARTS_DAYS * DAY_MS)
}

/// `insights.swarm` result: one host's agents and the messages they received.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmPart {
    /// The period, by this host's clock (Unix ms, `[from, to)`).
    pub from: i64,
    pub to: i64,
    /// Oldest entry of the usage log; nothing is known from before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_since: Option<i64>,
    pub log_enabled: bool,
    pub agents: Vec<SwarmAgent>,
    pub messages: Vec<SwarmMessages>,
}

/// An agent of this host with activity in the period.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmAgent {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub turns: u64,
    /// Messages that came through an interface.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub api: u64,
    /// Its last logged event in the period (Unix ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_by: Option<Starter>,
    /// The agent that started it (also one of a linked host).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Starter {
    /// A person, directly or by starting a card.
    User,
    /// A program, through an interface.
    Api,
    Agent,
    Schedule,
    /// Coocoo, as a project's coordinator.
    Coordinator,
}

/// Messages from one sender to one agent of this host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SwarmMessages {
    /// The sending agent, also one of a linked host; absent: the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    pub to: String,
    pub count: u64,
}

/// Count `[from, to)`. `events` go back to [`read_from`]; `live` are the agents that exist now,
/// `ledger` also knows the deleted ones.
pub fn count(events: &[InsightEvent], ledger: &[LedgerAgent], live: &[AgentSummary], from: i64, to: i64) -> SwarmPart {
    let mut agents: BTreeMap<&str, SwarmAgent> = BTreeMap::new();
    let mut messages: BTreeMap<(Option<&str>, &str), u64> = BTreeMap::new();
    let mut starts: HashMap<&str, (Option<Starter>, Option<&str>)> = HashMap::new();
    for event in events.iter().filter(|e| e.ok && e.ts < to) {
        let Some(id) = event.agent_id.as_deref() else { continue };
        if event.kind == "agent.created" {
            starts.insert(id, (starter(event), text(event, "parentId")));
            continue;
        }
        if event.ts < from {
            continue;
        }
        let agent = agents.entry(id).or_default();
        agent.last = agent.last.max(Some(event.ts));
        if event.project_id.is_some() {
            agent.project_id.clone_from(&event.project_id);
        }
        match (event.kind.as_str(), event.actor) {
            ("turn.start", _) => agent.turns += 1,
            ("agents.prompt", Actor::User) if event.device.is_none() => agent.api += 1,
            ("agents.prompt", Actor::User) => *messages.entry((None, id)).or_default() += 1,
            ("agents.prompt", Actor::Agent) => {
                if let Some(by) = text(event, "by").filter(|by| *by != id) {
                    *messages.entry((Some(by), id)).or_default() += 1;
                }
            }
            _ => {}
        }
    }
    // At work since before the period.
    for agent in live.iter().filter(|a| matches!(a.status, AgentStatus::Starting | AgentStatus::Running | AgentStatus::Waiting)) {
        agents.entry(&agent.id).or_default();
    }
    let known: HashMap<&str, &LedgerAgent> = ledger.iter().map(|a| (a.id.as_str(), a)).collect();
    let agents = agents
        .into_iter()
        .map(|(id, mut agent)| {
            let known = known.get(id);
            let (started_by, parent) = starts.get(id).copied().unwrap_or_default();
            agent.id = id.to_owned();
            agent.parent_id = parent.map(str::to_owned).or_else(|| known.and_then(|k| k.parent_id.clone()));
            agent.started_by = started_by.or(agent.parent_id.is_some().then_some(Starter::Agent));
            agent.project_id = agent.project_id.or_else(|| known.and_then(|k| k.project_id.clone()));
            agent
        })
        .collect();
    let messages = messages.into_iter().map(|((by, to), count)| SwarmMessages { from: by.map(str::to_owned), to: to.to_owned(), count }).collect();
    SwarmPart { from, to, agents, messages, ..SwarmPart::default() }
}

fn text<'a>(event: &'a InsightEvent, key: &str) -> Option<&'a str> {
    event.meta.get(key).and_then(|v| v.as_str())
}

/// Who caused an `agent.created`.
fn starter(event: &InsightEvent) -> Option<Starter> {
    match (text(event, "source")?, event.actor) {
        ("agent", _) => Some(Starter::Agent),
        ("schedule", _) => Some(Starter::Schedule),
        ("coordinator", _) => Some(Starter::Coordinator),
        (_, Actor::User) => Some(if event.device.is_some() { Starter::User } else { Starter::Api }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    const NOW: i64 = 1_798_000_000_000;

    fn event(ago: i64, kind: &str, agent: &str, actor: Actor, more: Value) -> InsightEvent {
        let mut line = json!({ "ts": NOW - ago, "kind": kind, "agentId": agent, "projectId": "p", "actor": actor });
        line.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(line).unwrap()
    }

    fn day(events: &[InsightEvent], ledger: &[LedgerAgent]) -> SwarmPart {
        count(events, ledger, &[], NOW - DAY_MS, NOW)
    }

    fn sent(part: &SwarmPart) -> Vec<(Option<&str>, &str, u64)> {
        part.messages.iter().map(|m| (m.from.as_deref(), m.to.as_str(), m.count)).collect()
    }

    #[test]
    fn a_message_between_hosts_counts_once_at_the_receiver() {
        let by = json!({ "meta": { "by": "far" } });
        // What the sender's host logs about the same moment: only its own turn.
        let sender = day(&[event(9, "turn.start", "far", Actor::Daemon, json!({}))], &[]);
        let receiver = day(&[event(8, "agents.prompt", "here", Actor::Agent, by.clone()), event(5, "agents.prompt", "here", Actor::Agent, by)], &[]);
        assert_eq!(sent(&sender), []);
        assert_eq!(sent(&receiver), [(Some("far"), "here", 2)]);
        assert_eq!(receiver.agents.iter().map(|a| a.id.as_str()).collect::<Vec<_>>(), ["here"], "the sender is its own host's to describe");
    }

    #[test]
    fn only_what_a_person_wrote_is_the_users() {
        let part = day(
            &[
                event(9, "agents.prompt", "a", Actor::User, json!({ "device": "phone" })),
                event(8, "agents.prompt", "a", Actor::User, json!({})),
                event(7, "prompt.daemon", "a", Actor::Daemon, json!({})),
                event(6, "agents.prompt", "a", Actor::User, json!({ "device": "phone", "ok": false })),
                event(5, "agents.prompt", "a", Actor::Agent, json!({ "meta": { "by": "a" } })),
            ],
            &[],
        );
        assert_eq!(sent(&part), [(None, "a", 1)]);
        assert_eq!((part.agents[0].api, part.agents[0].turns), (1, 0));
    }

    #[test]
    fn the_period_ends_the_counting_but_not_the_origin() {
        let part = day(
            &[
                event(40 * DAY_MS, "agent.created", "a", Actor::Agent, json!({ "meta": { "source": "agent", "parentId": "boss" } })),
                event(DAY_MS + 1, "turn.start", "a", Actor::Daemon, json!({})),
                event(DAY_MS + 1, "turn.start", "gone", Actor::Daemon, json!({})),
                event(DAY_MS, "turn.start", "a", Actor::Daemon, json!({})),
                event(DAY_MS - 1, "turn.end", "b", Actor::Daemon, json!({})),
                event(0, "turn.start", "a", Actor::Daemon, json!({})),
            ],
            &[],
        );
        let agents: Vec<_> = part.agents.iter().map(|a| (a.id.as_str(), a.turns, a.last)).collect();
        assert_eq!(agents, [("a", 1, Some(NOW - DAY_MS)), ("b", 0, Some(NOW - DAY_MS + 1))]);
        assert_eq!((part.agents[0].started_by, part.agents[0].parent_id.as_deref()), (Some(Starter::Agent), Some("boss")));
    }

    #[test]
    fn deleted_agents_stay_without_their_title() {
        let ledger = LedgerAgent {
            id: "dead".into(),
            title: "Secret plans".into(),
            project_id: Some("p".into()),
            cwd: "/w".into(),
            worktree: None,
            session_files: Vec::new(),
            parent_id: Some("boss".into()),
            created_at: 1,
            deleted_at: Some(NOW),
        };
        let part = day(&[event(5, "turn.start", "dead", Actor::Daemon, json!({ "projectId": null }))], &[ledger]);
        let dead = SwarmAgent {
            id: "dead".into(),
            project_id: Some("p".into()),
            turns: 1,
            last: Some(NOW - 5),
            started_by: Some(Starter::Agent),
            parent_id: Some("boss".into()),
            ..SwarmAgent::default()
        };
        assert_eq!(part.agents, [dead]);
        assert!(!serde_json::to_string(&part).unwrap().contains("Secret"));
    }

    #[test]
    fn starters_tell_people_from_programs() {
        let who = |actor, source: &str, device: Value| starter(&event(1, "agent.created", "a", actor, json!({ "device": device, "meta": { "source": source } })));
        assert_eq!(who(Actor::User, "user", json!("phone")), Some(Starter::User));
        assert_eq!(who(Actor::User, "card", json!("phone")), Some(Starter::User));
        assert_eq!(who(Actor::User, "user", Value::Null), Some(Starter::Api));
        assert_eq!(who(Actor::Daemon, "schedule", Value::Null), Some(Starter::Schedule));
        assert_eq!(who(Actor::User, "coordinator", json!("phone")), Some(Starter::Coordinator));
        assert_eq!(who(Actor::Daemon, "card", Value::Null), None);
    }
}
