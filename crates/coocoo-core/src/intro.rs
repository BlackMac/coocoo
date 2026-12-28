//! `intro.*`: whether it is time to introduce a feature to the user, asked on every host. What was
//! shown is kept by `coocoo_agents`; what an introduction says is the feature's and the UI's.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use coocoo_agents::intros::{COORDINATOR, IMPROVER};
use coocoo_proto::error::{ok, params};
use coocoo_proto::util::now_ms;
use coocoo_proto::{AgentStatus, AgentSummary, ApiError, ApiResult, Project};
use futures_util::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::app::App;

/// How long a linked host may take to say what it knows.
const ASK: Duration = Duration::from_secs(5);
/// Linked hosts have this long after a start until they count as offline.
const LINKING: Duration = Duration::from_secs(20);
/// Several agents of a project worked within this time (ms): time to introduce its coordinator.
const TOGETHER: i64 = 86_400_000;
const SEVERAL: usize = 2;

/// `intro.part`: what one host knows.
#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IntroPart {
    /// It was introduced there, or needs no introduction.
    seen: bool,
    /// Coocoo is not new there.
    settled: bool,
    /// ms that questions waited for the user.
    pub waits: Vec<u64>,
    /// It can tell whether the feature is in use there; the first version with introductions says
    /// nothing, and knew the Improver only.
    #[serde(default)]
    knows: bool,
    /// The project it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    about: Option<Busy>,
}

/// A project in which the user has several agents at work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Busy {
    project_id: String,
    agents: usize,
    last_activity_at: i64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct About {
    host_id: String,
    project_id: String,
}

/// `intro.next`.
#[derive(Default, Serialize)]
struct Next {
    #[serde(skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    about: Option<About>,
    /// Ask again soon: a linked host may still come.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    wait: bool,
}

/// `intro.due`.
#[derive(Serialize)]
struct Due {
    due: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    wait: bool,
}

pub(crate) struct Host {
    id: String,
    pub name: String,
}

pub(crate) struct Parts {
    /// This host's and those of the linked hosts that can say.
    pub known: Vec<(Host, IntroPart)>,
    /// A linked host is offline.
    offline: bool,
    /// One is online and cannot say.
    silent: bool,
}

#[derive(Serialize, Deserialize)]
struct NameParams {
    name: String,
}

#[derive(Deserialize)]
struct NextParams {
    names: Vec<String>,
}

#[derive(Default, Deserialize)]
struct SettingsParams {
    off: Option<bool>,
}

/// The project with the most agents the user started that worked in the last [`TOGETHER`], at
/// least [`SEVERAL`]; of equals the latest. Left out: `automatic` agents, those another one
/// started, archived ones, coordinators, and projects with a persona, whose assistant leads them.
fn busiest(agents: &[AgentSummary], projects: &[Project], automatic: &HashSet<String>, now: i64) -> Option<Busy> {
    let mut busy: HashMap<&str, Busy> = HashMap::new();
    for a in agents {
        let own = a.parent_id.is_none() && a.role.is_none() && !automatic.contains(&a.id);
        if !own || a.status == AgentStatus::Stopped || a.last_activity_at < now - TOGETHER {
            continue;
        }
        let Some(project) = projects.iter().find(|p| a.project_id.as_ref() == Some(&p.id) && p.persona.is_none()) else { continue };
        let b = busy.entry(&project.id).or_insert_with(|| Busy { project_id: project.id.clone(), agents: 0, last_activity_at: 0 });
        b.agents += 1;
        b.last_activity_at = b.last_activity_at.max(a.last_activity_at);
    }
    busy.into_values().filter(|b| b.agents >= SEVERAL).max_by_key(|b| (b.agents, b.last_activity_at))
}

impl App {
    pub(crate) async fn intro_method(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        match method {
            "intro.tell" => return self.agents.intro_told(p),
            "intro.next" => {
                let NextParams { names } = params(p)?;
                return ok(self.intro_next(&names).await);
            }
            "intro.settings" => {
                let SettingsParams { off } = if p.is_null() { SettingsParams::default() } else { params(p)? };
                return self.agents.intro_settings(off);
            }
            _ => {}
        }
        let NameParams { name } = params(p)?;
        match method {
            "intro.due" => {
                let next = self.intro_next(&[name]).await;
                ok(Due { due: next.name.is_some(), wait: next.wait })
            }
            "intro.part" => ok(self.intro_part(&name).await?),
            "intro.show" => self.agents.intro_show(&name),
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    async fn intro_part(self: &Arc<Self>, name: &str) -> ApiResult<IntroPart> {
        let (insights, agents, now) = (self.insights.clone(), self.agents.summaries(), now_ms());
        let logged = insights.log_enabled();
        let (used, agents) = tokio::task::spawn_blocking(move || (insights.intro(&agents, now), agents)).await.map_err(ApiError::internal)?;
        let mut part =
            IntroPart { seen: self.agents.intro_seen(name), settled: used.settled, waits: used.waits, knows: matches!(name, IMPROVER | COORDINATOR), about: None };
        if name == COORDINATOR && !part.seen {
            // Written to before that was kept. Without a usage log nobody knows by whom: better none
            // than one too many.
            part.seen = self.agents.coordinators_on().iter().any(|(id, written_to)| used.prompted.contains(id) || (*written_to && !logged));
            part.about = busiest(&agents, &self.workspace.projects(), &used.automatic, now);
        }
        Ok(part)
    }

    pub(crate) async fn intro_parts(self: &Arc<Self>, name: &str) -> Parts {
        let (online, offline): (Vec<_>, Vec<_>) = self.peers.read().iter().cloned().partition(|p| p.info().online);
        let asked = online.len();
        let ask = online.into_iter().map(|peer| async move {
            let answer = tokio::time::timeout(ASK, peer.request("intro.part", json!({ "name": name }))).await.ok()?.ok()?;
            let info = peer.info();
            Some((Host { id: info.id, name: info.name }, serde_json::from_str(answer.get()).ok()?))
        });
        let (mine, theirs) = tokio::join!(self.intro_part(name), join_all(ask));
        let me = Host { id: self.host_id.clone(), name: self.config.lock().name.clone() };
        let theirs: Vec<_> = theirs.into_iter().flatten().collect();
        let silent = theirs.len() < asked;
        Parts { known: mine.ok().map(|part| (me, part)).into_iter().chain(theirs).collect(), offline: !offline.is_empty(), silent }
    }

    /// The first of `names` that is due.
    async fn intro_next(self: &Arc<Self>, names: &[String]) -> Next {
        if self.agents.intros_rest() {
            return Next::default();
        }
        for name in names {
            if self.agents.intro_seen(name) {
                continue;
            }
            let Parts { known, offline, silent } = self.intro_parts(name).await;
            if known.iter().any(|(_, p)| p.seen) {
                self.agents.intro_needless(name);
                continue;
            }
            if offline && self.started.elapsed() < LINKING {
                return Next { wait: true, ..Next::default() };
            }
            if !known.iter().any(|(_, p)| p.settled) {
                continue;
            }
            // Whether the Improver is on every host knows; whether another feature is in use only
            // the host it is used on.
            if name != IMPROVER && (silent || known.iter().any(|(_, p)| !p.knows)) {
                continue;
            }
            let about = known.into_iter().filter_map(|(host, p)| Some((host.id, p.about?))).max_by_key(|(_, b)| (b.agents, b.last_activity_at));
            if name == COORDINATOR && about.is_none() {
                continue;
            }
            return Next { name: Some(name.clone()), about: about.map(|(host_id, b)| About { host_id, project_id: b.project_id }), wait: false };
        }
        Next::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 100 * TOGETHER;

    fn agent(id: &str, project: &str, ago: i64, more: Value) -> AgentSummary {
        let mut a = json!({
            "id": id, "hostId": "h", "projectId": project, "title": id, "cwd": "/", "status": "idle",
            "createdAt": 0, "lastActivityAt": NOW - ago, "unread": false, "pendingRequests": 0,
        });
        a.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        serde_json::from_value(a).unwrap()
    }

    #[test]
    fn several_agents_are_two_the_user_started_within_a_day() {
        let project = |id: &str| serde_json::from_value::<Project>(json!({ "id": id, "hostId": "h", "name": id, "path": format!("/{id}"), "addedAt": 0 })).unwrap();
        let mut persona = project("persona");
        persona.persona = Some(serde_json::from_value(json!({ "name": "Ada" })).unwrap());
        let projects = [project("p"), project("q"), persona];
        let none = json!({});
        let of = |others: &[AgentSummary]| {
            let mut all = vec![agent("one", "p", 1000, none.clone())];
            all.extend(others.iter().cloned());
            busiest(&all, &projects, &HashSet::from(["scheduled".to_owned()]), NOW).map(|b| (b.project_id, b.agents))
        };
        let p = |n| Some(("p".to_owned(), n));
        assert_eq!(of(&[agent("two", "p", TOGETHER, none.clone())]), p(2));
        for other in [
            agent("old", "p", TOGETHER + 1, none.clone()),
            agent("elsewhere", "q", 0, none.clone()),
            agent("scheduled", "p", 0, none.clone()),
            agent("child", "p", 0, json!({ "parentId": "one" })),
            agent("c", "p", 0, json!({ "role": "coordinator" })),
            agent("archived", "p", 0, json!({ "status": "stopped" })),
        ] {
            assert_eq!(of(std::slice::from_ref(&other)), None, "{}", other.id);
        }
        // An assistant leads the agents of its project; one that was removed is no place to go.
        for gone in ["persona", "removed"] {
            assert_eq!(of(&[agent("a", gone, 0, none.clone()), agent("b", gone, 0, none.clone())]), None, "{gone}");
        }
        // The most agents, then the latest.
        let q = [agent("a", "q", 0, none.clone()), agent("b", "q", 0, none.clone())];
        assert_eq!(of(&[&q[..], &[agent("two", "p", 5, none.clone())]].concat()), Some(("q".to_owned(), 2)));
        assert_eq!(of(&[&q[..], &[agent("two", "p", 5, none.clone()), agent("three", "p", 5, none.clone())]].concat()), p(3));
    }
}
