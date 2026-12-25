//! What the Fleet Coordinator does with single agents, of any project on this host: set them
//! (`fleet.agentSet`) and stop their turn (`fleet.agentStop`), as the user can in the UI. More
//! careful than there: it hibernates no agent that is at work, and neither stops nor hibernates
//! itself.

use std::sync::Arc;
use std::time::Duration;

use coocoo_proto::{AgentRole, AgentSummary, ApiError, ApiResult};
use omp_rpc::AbortCommand;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::time::Instant;

use super::Change;
use crate::Agents;
use crate::process::call;
use crate::state::{Agent, Life};

/// How long a stopped turn may take to end before the answer says that it has not.
const STOP_WAIT: Duration = Duration::from_secs(15);
const STOP_POLL: Duration = Duration::from_millis(50);

/// Unknown fields are refused: what a newer host asks for must not be dropped silently.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AgentSetParams {
    agent_id: String,
    title: Option<String>,
    pinned: Option<bool>,
    model: Option<String>,
    thinking: Option<String>,
    #[serde(default)]
    hibernate: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct AgentStopParams {
    agent_id: String,
}

impl Agents {
    /// `fleet.agentSet`: everything is checked before anything changes, and hibernating comes last.
    pub(super) async fn fleet_agent_set(self: &Arc<Self>, p: AgentSetParams) -> ApiResult<Value> {
        let role = self.fleet_caller()?;
        let agent = self.get(&p.agent_id)?;
        let own = agent.id == role.agent_id;
        let before = agent.summary();
        if p.title.is_none() && p.pinned.is_none() && p.model.is_none() && p.thinking.is_none() && !p.hibernate {
            return Err(ApiError::invalid("nothing to change: give `title`, `pinned`, `model`, `thinking` or `hibernate: true`"));
        }
        if p.title.as_deref().is_some_and(|title| title.trim().is_empty() || title.contains(char::is_control)) {
            return Err(ApiError::invalid("`title` must be one line and not empty"));
        }
        if own && let Some(title) = &p.title {
            crate::own_name::clean_name(title)?;
        }
        if p.pinned.is_some() && before.role == Some(AgentRole::Coordinator) {
            return Err(ApiError::invalid("a coordinator has its own place in the sidebar and cannot be pinned"));
        }
        if (p.model.is_some() || p.thinking.is_some() || p.hibernate) && agent.state.lock().life == Life::Stopped {
            return Err(ApiError::conflict("the agent is archived: only its title and pin can change"));
        }
        if let Some(model) = &p.model {
            self.require_model(model.trim()).await?;
        }
        if let Some(level) = &p.thinking
            && matches!(crate::api::parse_thinking(level.trim())?.as_str(), "auto" | "inherit")
        {
            return Err(ApiError::invalid(format!("`{level}` is no fixed thinking level: use off, minimal, low, medium, high, xhigh or max")));
        }
        if p.hibernate {
            if own {
                return Err(ApiError::invalid("that is yourself: hibernating would cut off this turn. You hibernate by yourself when idle"));
            }
            may_hibernate(&agent)?;
        }

        let had_process = agent.client().is_some();
        let who = self.agent_label(&role.agent_id);
        let mut notes = Vec::new();
        let done = self.apply(&agent, &p, &who, &mut notes).await;
        let after = agent.summary();
        // Also after a failure: some of it may have been done before.
        let mut changes = agent_changed(&before, &after);
        let list = |changes: &[Change]| changes.iter().map(|c| format!("{}: {} → {}", c.field, c.from, c.to)).collect::<Vec<_>>().join("; ");
        // The agent's chat has a notice of the hibernation already, and the Fleet Coordinator's own
        // chat hears of everything from its tool.
        if !changes.is_empty() && !own {
            self.notice_for(&agent.id, format!("Changed by {who}: {}", list(&changes))).await;
        }
        if p.hibernate && had_process && agent.client().is_none() {
            changes.push(Change { field: "process", from: "running".to_owned(), to: "hibernated".to_owned() });
        }
        let text = list(&changes);
        if let Err(mut err) = done {
            if !text.is_empty() {
                err.message.push_str(&format!(" (changed before that: {text})"));
            }
            return Err(err);
        }
        let mut result = self.agent_view(&after).await;
        result["was"] = json!(before.title);
        result["changes"] = changes.iter().map(|c| json!({ "setting": c.field, "old": c.from, "new": c.to })).collect();
        result["text"] = json!(text);
        if !notes.is_empty() {
            result["note"] = json!(notes.join(" "));
        }
        Ok(result)
    }

    async fn apply(self: &Arc<Self>, agent: &Arc<Agent>, p: &AgentSetParams, who: &str, notes: &mut Vec<String>) -> ApiResult<()> {
        let set = |method: &'static str, params: Value| Box::pin(self.handle_method(method, params));
        if let Some(title) = p.title.as_deref().filter(|_| self.is_fleet_coordinator(&agent.id)) {
            self.rename_self(&agent.id, title, true)?;
        } else if let Some(title) = &p.title {
            set("agents.rename", json!({ "id": agent.id, "title": title })).await?;
        }
        if let Some(pinned) = p.pinned {
            set("agents.pin", json!({ "id": agent.id, "pinned": pinned })).await?;
        }
        if let Some(model) = p.model.as_deref().map(str::trim).filter(|m| agent.summary().model.as_deref() != Some(m)) {
            set("agents.setModel", json!({ "id": agent.id, "model": model })).await?;
        }
        if let Some(level) = p.thinking.as_deref().map(str::trim) {
            set("agents.setThinking", json!({ "id": agent.id, "level": level })).await?;
        }
        if p.model.is_some() || p.thinking.is_some() {
            notes.extend(self.thinking_note(agent, p.thinking.as_deref().map(str::trim)).await);
        }
        if p.hibernate {
            // A prompt sent meanwhile waits and wakes it again.
            let _gate = agent.prompt_gate.lock().await;
            may_hibernate(agent)?;
            if agent.client().is_none() {
                notes.push("It has no process that could be hibernated.".to_owned());
            }
            self.hibernate(agent, format!("Hibernated by {who}; the session resumes on the next message")).await?;
        }
        Ok(())
    }

    /// What is worth saying about the level the agent thinks at now, `wanted` or not.
    async fn thinking_note(&self, agent: &Arc<Agent>, wanted: Option<&str>) -> Option<String> {
        if agent.client().is_none() {
            return Some(
                "It has no process now, so model and thinking level are what it starts with next. Only then omp checks the level: one the model lacks becomes another, which its chat header and a new coocoo_agent_set show."
                    .to_owned(),
            );
        }
        let Some((level, accepted)) = self.read_thinking(agent).await else {
            return Some("omp did not say which thinking level applies now, so `thinking` is only the wanted one.".to_owned());
        };
        self.changed(agent);
        let accepted = if accepted.is_empty() { String::new() } else { format!(" The model takes: {}.", accepted.join(", ")) };
        match (level, wanted) {
            (None, _) => Some(format!("omp names no thinking level for this model, so none applies.{accepted}")),
            (Some(level), Some(wanted)) if level != wanted => Some(format!("Not the wanted thinking level: `{wanted}` was asked for, `{level}` applies.{accepted}")),
            _ => None,
        }
    }

    /// `fleet.agentStop`: end the agent's turn, as the Stop button does.
    pub(super) async fn fleet_agent_stop(&self, p: AgentStopParams) -> ApiResult<Value> {
        let role = self.fleet_caller()?;
        let agent = self.get(&p.agent_id)?;
        // Before the turn ends: a message omp drops with it is not sent again.
        self.hold_outbox(&agent).await;
        if agent.id == role.agent_id {
            return Err(ApiError::invalid("that is yourself: end your turn by answering"));
        }
        if agent.state.lock().quiet() {
            let mut result = self.agent_view(&agent.summary()).await;
            (result["wasInTurn"], result["stopped"]) = (json!(false), json!(false));
            result["note"] = json!("It was not in a turn, so there was nothing to stop.");
            return Ok(result);
        }
        let ended = self.end_turn(&agent, &format!("Stopped by {}", self.agent_label(&role.agent_id))).await?;
        let (queued, subagents) = {
            let st = agent.state.lock();
            (st.queued_steering.len() + st.queued_follow_up.len(), st.subagents.len())
        };
        let mut notes = Vec::new();
        if !ended {
            notes.push(format!("omp took the stop, but the turn had not ended after {} seconds.", STOP_WAIT.as_secs()));
        }
        if queued > 0 {
            notes.push(format!("{queued} message(s) still wait in its queue and may start another turn."));
        }
        if subagents > 0 {
            notes.push(format!("{subagents} of its subagents still run."));
        }
        let mut result = self.agent_view(&agent.summary()).await;
        (result["wasInTurn"], result["stopped"]) = (json!(true), json!(ended));
        if !notes.is_empty() {
            result["note"] = json!(notes.join(" "));
        }
        Ok(result)
    }

    /// End the turn `agent` is in, saying `notice` in its chat; whether it ended in time.
    pub(crate) async fn end_turn(&self, agent: &Arc<Agent>, notice: &str) -> ApiResult<bool> {
        let turn = agent.state.lock().turn.as_ref().map(|t| t.started_at);
        let client = agent.client().ok_or_else(|| ApiError::conflict("the agent is just starting and cannot be stopped yet; try again in a moment"))?;
        call(client, AbortCommand {}).await?;
        self.notice_for(&agent.id, notice.to_owned()).await;

        let deadline = Instant::now() + STOP_WAIT;
        // The next turn, of a queued message, may begin at once.
        loop {
            let ended = {
                let st = agent.state.lock();
                !st.busy() || (turn.is_some() && st.turn.as_ref().map(|t| t.started_at) != turn)
            };
            if ended || Instant::now() >= deadline {
                return Ok(ended);
            }
            tokio::time::sleep(STOP_POLL).await;
        }
    }

    /// Which agent it is and how it stands.
    pub(super) async fn agent_view(&self, s: &AgentSummary) -> Value {
        let project = match &s.project_id {
            Some(id) => self.project(id).await.ok().map(|p| p.name),
            None => None,
        };
        json!({
            "agentId": s.id,
            "host": self.host_id(),
            "title": s.title,
            "project": project,
            "status": s.status,
            "model": s.model,
            "thinking": s.thinking,
        })
    }

    /// Refuse a model this host does not have: without a process a wrong name would only fail at
    /// the agent's next start.
    pub(super) async fn require_model(self: &Arc<Self>, model: &str) -> ApiResult<()> {
        let models = Box::pin(self.handle_method("agents.models", Value::Null)).await?;
        let known = models
            .as_array()
            .into_iter()
            .flatten()
            .any(|m| model.split_once('/').is_some_and(|(provider, id)| m["provider"] == provider && m["id"] == id));
        if known {
            return Ok(());
        }
        Err(ApiError::invalid(format!("this host has no model `{model}`; coocoo_models with its `host` lists them")))
    }
}

/// `conflict` while hibernating would cut off work or drop an open request.
fn may_hibernate(agent: &Agent) -> ApiResult<()> {
    if agent.state.lock().quiet() {
        return Ok(());
    }
    Err(ApiError::conflict("the agent is working or waits for an answer: hibernating would cut that off. Stop it first (coocoo_agent_stop) if that is wanted"))
}

fn agent_changed(before: &AgentSummary, after: &AgentSummary) -> Vec<Change> {
    let pinned = |s: &AgentSummary| (if s.pinned_at.is_some() { "yes" } else { "no" }).to_owned();
    let or_default = |value: &Option<String>| value.clone().unwrap_or_else(|| "default".to_owned());
    [
        ("title", before.title.clone(), after.title.clone()),
        ("pinned", pinned(before), pinned(after)),
        ("model", or_default(&before.model), or_default(&after.model)),
        ("thinking", or_default(&before.thinking), or_default(&after.thinking)),
    ]
    .into_iter()
    .filter(|(_, from, to)| from != to)
    .map(|(field, from, to)| Change { field, from, to })
    .collect()
}
