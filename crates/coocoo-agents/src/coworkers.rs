//! Agents that share a working copy know of each other. A starting process gets the agents
//! working in the same directory in its system prompt ([`Agents::coworker_prompt`]), so a new
//! agent knows from its first step and a resumed one gets the current list. Agents already
//! running are told about a newcomer ([`Agents::announce_newcomer`]): as an `aside` while in a
//! turn, else at the start of their next turn, so nobody is woken for it. The agent that started
//! the newcomer learns it from its `coocoo_spawn` result instead ([`Agents::shared_working_copy`]).

use std::sync::Arc;

use coocoo_proto::AgentSummary;

use crate::Agents;
use crate::state::{Agent, Delivery, Life, PendingPrompt};

/// Co-workers named in a system prompt; the rest are counted.
const MAX_LISTED: usize = 10;

const RULES: &str = "Their changes are not yours: do not revert, discard, stash, reset, check out over or reformat \
them, commit only the files and hunks you changed yourself, and do not switch the branch. If your work overlaps \
with theirs, coordinate with `coocoo_send` (their agent id).";

/// Whether agents in `a` and `b` work in the same working copy: the same directory, or (within
/// one project's checkout) one inside the other. Worktrees have directories of their own.
fn same_working_copy(a: &AgentSummary, b: &AgentSummary) -> bool {
    let (x, y) = (a.cwd.trim_end_matches('/'), b.cwd.trim_end_matches('/'));
    let nested = |inner: &str, outer: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.starts_with('/'));
    x == y || (a.project_id.is_some() && a.project_id == b.project_id && (nested(x, y) || nested(y, x)))
}

fn describe(s: &AgentSummary) -> String {
    let status = serde_json::to_value(s.status).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
    let mut line = format!("- {} (agent `{}`, {status})", crate::report::title(&s.title), s.id);
    if let Some(task) = &s.task {
        line.push_str(": ");
        line.push_str(&task.text);
    }
    line
}

impl Agents {
    /// The other agents, not archived, that work in `me`'s working copy; most recently active first.
    fn coworkers(&self, me: &AgentSummary) -> Vec<(Arc<Agent>, AgentSummary)> {
        let mut found: Vec<(Arc<Agent>, AgentSummary)> = self
            .agents
            .read()
            .values()
            .filter(|a| a.id != me.id)
            .filter_map(|a| {
                let st = a.state.lock();
                (!st.deleted && st.life != Life::Stopped && same_working_copy(&st.summary, me)).then(|| (a.clone(), st.summary.clone()))
            })
            .collect();
        found.sort_by_key(|(_, s)| std::cmp::Reverse(s.last_activity_at));
        found
    }

    /// The system prompt paragraph for `agent`'s starting process; `None` while it works alone.
    pub(crate) fn coworker_prompt(&self, agent: &Agent) -> Option<String> {
        let me = agent.summary();
        let others = self.coworkers(&me);
        if others.is_empty() {
            return None;
        }
        let mut text = format!(
            "You are not the only agent in this working copy ({}): its files, git index and branch are shared with these other Coocoo agents:\n",
            me.cwd
        );
        for (_, s) in others.iter().take(MAX_LISTED) {
            text.push_str(&describe(s));
            text.push('\n');
        }
        if others.len() > MAX_LISTED {
            text.push_str(&format!("- and {} more (`coocoo_agents` lists them)\n", others.len() - MAX_LISTED));
        }
        text.push_str(RULES);
        Some(text)
    }

    /// Tell the agents already working in the new `agent`'s working copy that it joined, except
    /// the one that started it (its spawn result says so, see [`Self::shared_working_copy`]).
    pub(crate) fn announce_newcomer(&self, agent: &Agent) {
        let new = agent.summary();
        let notice = format!(
            "Another Coocoo agent now works in your working copy ({}): {} (agent `{}`). {RULES} No reply needed; continue your task.",
            new.cwd, crate::report::title(&new.title), new.id
        );
        for (other, _) in self.coworkers(&new) {
            if new.parent_id.as_deref() == Some(other.id.as_str()) {
                continue;
            }
            other.state.lock().notices.push(notice.clone());
            self.deliver_notices(&other);
        }
    }

    /// For the result of `starter`'s `coocoo_spawn`: the rules for sharing, when the `started`
    /// agent of this host works in `starter`'s working copy.
    pub(crate) fn shared_working_copy(&self, starter: &str, started: &str) -> Option<String> {
        let (me, new) = (self.summary(starter)?, self.summary(started)?);
        same_working_copy(&me, &new).then(|| {
            format!(
                "It works in your working copy ({}): its changes are not yours, commit only the files and hunks you changed \
                 yourself, and do not switch the branch.",
                new.cwd
            )
        })
    }

    /// Send `agent`'s queued notices and Forum mentions as one `aside` while it is in a turn (it reads them at its
    /// next step); an idle agent keeps them until its next turn starts, one whose model refused until it goes on. Only a turn that ends in
    /// the moment the notice is on its way could still make omp begin another one.
    pub(crate) fn deliver_notices(&self, agent: &Arc<Agent>) {
        let Some(me) = self.me.upgrade() else { return };
        let (client, message, mentions) = {
            let mut st = agent.state.lock();
            if !st.streaming || st.summary.refused.is_some() || (st.notices.is_empty() && st.mentions.is_empty()) {
                return;
            }
            let Some(proc) = &st.proc else { return };
            let client = proc.client.clone();
            let mut notices = std::mem::take(&mut st.notices);
            let mentions = std::mem::take(&mut st.mentions);
            if !mentions.is_empty() {
                notices.push(crate::forum::mention_text(&mentions));
            }
            st.begin_prompt();
            (client, notices.join("\n\n"), mentions)
        };
        let agent = agent.clone();
        self.handle().spawn(async move {
            me.record_own_prompt(&agent.id, &message);
            let prompt = PendingPrompt::new(message, None, Delivery::Aside);
            if let Err(err) = me.send_prompt(&agent, client, prompt, None).await {
                tracing::warn!(agent = %agent.id, %err, "cannot pass a notice on to the agent");
                agent.state.lock().mentions.splice(0..0, mentions);
                me.changed(&agent);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent(cwd: &str, project: Option<&str>) -> AgentSummary {
        let mut s: AgentSummary = serde_json::from_value(serde_json::json!({
            "id": "a", "hostId": "h", "title": "t", "cwd": cwd, "status": "idle", "createdAt": 0, "lastActivityAt": 0,
            "unread": false, "pendingRequests": 0, "subagents": 0
        }))
        .unwrap();
        s.project_id = project.map(str::to_owned);
        s
    }

    #[test]
    fn working_copies() {
        let main = agent("/p/app", Some("p"));
        assert!(same_working_copy(&main, &agent("/p/app/", Some("p"))));
        assert!(same_working_copy(&main, &agent("/p/app/ui", Some("p"))), "a subdirectory of the same checkout");
        assert!(!same_working_copy(&main, &agent("/wt/app-feature", Some("p"))), "a worktree of the project");
        assert!(!same_working_copy(&main, &agent("/p/application", Some("p"))));
        // Without a project a parent directory (say $HOME) does not claim everything below it.
        assert!(!same_working_copy(&agent("/home/u", None), &agent("/home/u/x", None)));
        assert!(same_working_copy(&agent("/home/u/x", None), &agent("/home/u/x", None)));
    }

    #[test]
    fn the_starter_learns_of_a_shared_working_copy_from_the_spawn_result() {
        use coocoo_proto::{Emitter, Paths};

        use crate::state::State;

        let root = std::env::temp_dir().join(format!("coocoo-coworkers-{}", coocoo_proto::util::new_id()));
        let agents = Agents::new(Emitter::new("h", 16), &Paths::under(root.clone()), crate::AgentsConfig::default());
        let add = |id: &str, cwd: &str, parent: Option<&str>| {
            let mut s = agent(cwd, Some("p"));
            (s.id, s.title, s.parent_id) = (id.into(), id.into(), parent.map(str::to_owned));
            let a = Arc::new(Agent::new(agents.root.join(id), State::new(s, Life::Hibernated)));
            agents.agents.write().insert(id.into(), a.clone());
            a
        };
        let starter = add("starter", "/p/app", None);
        let other = add("other", "/p/app", None);
        let helper = add("helper", "/p/app", Some("starter"));
        agents.announce_newcomer(&helper);
        assert!(starter.state.lock().notices.is_empty(), "the starter is not told about its own agent");
        let notices = other.state.lock().notices.clone();
        assert_eq!(notices.len(), 1);
        assert!(notices[0].contains("agent `helper`"));

        let hint = agents.shared_working_copy("starter", "helper").expect("a hint for a shared working copy");
        assert!(hint.starts_with("It works in your working copy (/p/app)"), "{hint}");
        add("in-worktree", "/wt/app-feature", Some("starter"));
        assert_eq!(agents.shared_working_copy("starter", "in-worktree"), None);
        assert_eq!(agents.shared_working_copy("starter", "on-another-host"), None);
        let _ = std::fs::remove_dir_all(root);
    }
}
