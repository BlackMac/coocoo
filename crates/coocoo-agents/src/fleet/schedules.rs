//! What the Fleet Coordinator does with the scheduled runs of any project on this host, as the
//! user can in the UI: read them (`fleet.schedules`), create, change, pause and delete them
//! (`fleet.scheduleSave`, `fleet.scheduleDelete`) and run one now (`fleet.scheduleRun`). Every
//! change is told in the chat of the project's coordinator.

use std::sync::Arc;

use coocoo_proto::{ApiError, ApiResult, Schedule};
use serde::Deserialize;
use serde_json::{Value, json};

use super::board::{DeleteParams, ListParams, cut, page_of, slice};
use super::changed_lines;
use crate::schedule::MAX_NAME;
use crate::{Agents, cron};

/// How much of its prompt a schedule shows in the list, in characters.
const PROMPT_CHARS: usize = 500;

/// Unknown fields are refused: what a newer host asks for must not be dropped silently.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct SaveParams {
    project_id: String,
    /// Without it a new one is made.
    id: Option<String>,
    name: Option<String>,
    prompt: Option<String>,
    cron: Option<String>,
    /// ISO 8601; without an offset read in the schedule's zone.
    at: Option<String>,
    timezone: Option<String>,
    /// `""`: a new agent per run.
    agent_id: Option<String>,
    fresh_context: Option<bool>,
    worktree: Option<bool>,
    /// `""`: the default model.
    model: Option<String>,
    enabled: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct RunParams {
    project_id: String,
    id: String,
}

fn given(text: Option<&String>) -> Option<&str> {
    text.map(|t| t.trim()).filter(|t| !t.is_empty())
}

/// When it runs, and next.
fn timing(s: &Schedule) -> String {
    let time = |ms: i64| cron::zone(&s.timezone).map_or_else(|_| ms.to_string(), |zone| cron::format_time(ms, &zone));
    match (&s.cron, s.at) {
        (Some(cron), _) => format!("`{cron}` ({})", s.timezone),
        (None, Some(at)) => format!("once, {}", time(at)),
        (None, None) => "never".to_owned(),
    }
}

/// When it runs next, for the user.
fn next(s: &Schedule) -> String {
    match (s.next_run_at, cron::zone(&s.timezone)) {
        (Some(at), Ok(zone)) => format!("next run {} ({})", cron::format_time(at, &zone), s.timezone),
        _ => "no next run".to_owned(),
    }
}

fn target(s: &Schedule) -> String {
    match &s.agent_id {
        Some(id) => format!("agent “{}”{}", s.agent_title.as_deref().unwrap_or(id), if s.fresh_context { " in a fresh session" } else { "" }),
        None => format!("a new agent{}{}", if s.worktree { " in its own worktree" } else { "" }, s.model.as_ref().map_or_else(String::new, |m| format!(" on {m}"))),
    }
}

fn changes(old: &Schedule, new: &Schedule) -> Vec<String> {
    let on = |s: &Schedule| (if s.enabled { "on" } else { "paused" }).to_owned();
    let mut changes: Vec<String> = [("name", old.name.clone(), new.name.clone()), ("time", timing(old), timing(new)), ("runs in", target(old), target(new)), ("state", on(old), on(new))]
        .into_iter()
        .filter(|(_, from, to)| from != to)
        .map(|(what, from, to)| format!("{what}: {from} → {to}"))
        .collect();
    if old.prompt != new.prompt {
        changes.push(format!("prompt:\n{}", changed_lines(&old.prompt, &new.prompt)));
    }
    changes
}

impl Agents {
    /// `fleet.schedules`: the project's, with the start of their prompts, or one in full.
    pub(super) async fn fleet_schedules(&self, p: ListParams) -> ApiResult<Value> {
        self.fleet_caller()?;
        let project = self.project(&p.project_id).await?;
        let mut result = self.page_head(&project);
        if let Some(id) = &p.id {
            let schedule = self.find_schedule(&project.id, id)?;
            result["prompt"] = slice(&schedule.prompt, p.offset)?;
            result["schedule"] = json!(Schedule { prompt: String::new(), ..schedule });
            return Ok(result);
        }
        let list: Vec<Value> = {
            let list = self.schedules.lock();
            let ours = list.iter().filter(|s| s.project_id == project.id);
            ours.map(|s| {
                let mut view = json!(Schedule { prompt: cut(&s.prompt, PROMPT_CHARS), ..s.clone() });
                let chars = s.prompt.chars().count();
                if chars > PROMPT_CHARS {
                    view["promptChars"] = json!(chars);
                }
                view
            })
            .collect()
        };
        let (list, more) = page_of(list, p.offset);
        (result["schedules"], result["more"]) = (json!(list), json!(more));
        Ok(result)
    }

    /// `fleet.scheduleSave`: `schedules.add` or `schedules.update`, refusing what those would leave
    /// out without a word.
    pub(super) async fn fleet_schedule_save(self: &Arc<Self>, p: SaveParams) -> ApiResult<Value> {
        let me = self.fleet_caller()?.agent_id;
        let project = self.project(&p.project_id).await?;
        let old = p.id.as_deref().map(|id| self.find_schedule(&project.id, id)).transpose()?;
        if old.is_none() && (given(p.name.as_ref()).is_none() || given(p.prompt.as_ref()).is_none()) {
            return Err(ApiError::invalid("a new schedule needs `name` and `prompt`"));
        }
        if p.name.as_ref().is_some_and(|name| name.trim().chars().count() > MAX_NAME) {
            return Err(ApiError::invalid(format!("`name` is longer than {MAX_NAME} characters")));
        }
        let to_agent = match &p.agent_id {
            Some(id) => !id.trim().is_empty(),
            None => old.as_ref().is_some_and(|s| s.agent_id.is_some()),
        };
        if to_agent && (p.worktree == Some(true) || given(p.model.as_ref()).is_some()) {
            return Err(ApiError::invalid("`worktree` and `model` are for runs in new agents, but this one prompts an existing agent"));
        }
        if !to_agent && p.fresh_context == Some(true) {
            return Err(ApiError::invalid("`freshContext` is for an existing agent (`agentId`); a new one starts fresh anyway"));
        }
        if let Some(model) = given(p.model.as_ref()) {
            self.require_model(model).await?;
        }
        let mut params = json!({ "projectId": project.id });
        if let Some(at) = given(p.at.as_ref()) {
            let zone = given(p.timezone.as_ref()).map(str::to_owned).or_else(|| old.as_ref().map(|s| s.timezone.clone())).unwrap_or_else(cron::host_zone);
            let zone = cron::zone(&zone).map_err(ApiError::invalid)?;
            params["at"] = json!(cron::parse_time(at, &zone).map_err(ApiError::invalid)?);
        }
        let texts = [("name", p.name), ("prompt", p.prompt), ("cron", p.cron), ("timezone", p.timezone), ("agentId", p.agent_id), ("model", p.model)];
        for (key, value) in texts {
            if let Some(value) = value {
                params[key] = json!(value.trim());
            }
        }
        for (key, value) in [("freshContext", p.fresh_context), ("worktree", p.worktree), ("enabled", p.enabled)] {
            if let Some(value) = value {
                params[key] = json!(value);
            }
        }
        let method = match &old {
            Some(old) => {
                params["scheduleId"] = json!(old.id);
                "schedules.update"
            }
            None => {
                params["byAgentId"] = json!(me);
                "schedules.add"
            }
        };
        let new: Schedule = serde_json::from_value(Box::pin(self.schedule_method(method, params)).await?)?;
        let text = match &old {
            None => format!("“{}” ({}) added: {}, in {}; {}", new.name, new.id, timing(&new), target(&new), next(&new)),
            Some(old) => {
                let changes = changes(old, &new);
                if changes.is_empty() { String::new() } else { format!("“{}” ({}): {}; {}", old.name, old.id, changes.join("; "), next(&new)) }
            }
        };
        let mut result = self.fleet_told(&project, "Schedules", &text).await?;
        result["schedule"] = json!(new);
        Ok(result)
    }

    /// `fleet.scheduleRun`: *Run now*.
    pub(super) async fn fleet_schedule_run(self: &Arc<Self>, p: RunParams) -> ApiResult<Value> {
        self.fleet_caller()?;
        let project = self.project(&p.project_id).await?;
        let schedule = self.find_schedule(&project.id, &p.id)?;
        let (me, due) = (self.clone(), schedule.clone());
        // In a task of its own, without this call's origin: the run is the schedule's, so it may
        // start an agent where the coordinator decides who works, as it does by the clock.
        let run = tokio::spawn(async move { me.run_schedule(due, true).await }).await.map_err(ApiError::internal)?;
        let mut outcome = crate::schedule::outcome_name(run.outcome).to_owned();
        if let Some(message) = &run.message {
            outcome.push_str(&format!(" ({message})"));
        }
        let mut result = self.fleet_told(&project, "Schedules", &format!("“{}” ({}) run now: {outcome}", schedule.name, schedule.id)).await?;
        result["schedule"] = json!(self.find_schedule(&project.id, &p.id)?);
        Ok(result)
    }

    /// `fleet.scheduleDelete`: like the UI, the user is asked first.
    pub(super) async fn fleet_schedule_delete(self: &Arc<Self>, p: DeleteParams) -> ApiResult<Value> {
        self.fleet_caller()?;
        let project = self.project(&p.project_id).await?;
        let schedule = self.find_schedule(&project.id, &p.id)?;
        if !p.confirmed {
            return Ok(json!({ "project": project.name, "confirm": {
                "title": format!("Delete the schedule “{}”?", schedule.name),
                "message": format!("It runs {}. Agents it started stay.", timing(&schedule)),
            } }));
        }
        Box::pin(self.schedule_method("schedules.remove", json!({ "projectId": project.id, "scheduleId": p.id }))).await?;
        let mut result = self.fleet_told(&project, "Schedules", &format!("“{}” ({}) deleted: {}", schedule.name, schedule.id, timing(&schedule))).await?;
        result["deleted"] = json!(p.id);
        Ok(result)
    }
}
