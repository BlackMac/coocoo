//! A project's folder changes (`projects.setPath`): its coordinator and the rules file move along,
//! every other agent stays where it works.
//!
//! omp keeps the directory a session was started in: `--resume <file>` ignores `--cwd` (and the
//! directory of the process), so a resumed coordinator would go on in the old folder with that
//! folder's instructions. It therefore continues in a fresh session with a handoff note
//! ([`crate::fresh`]), and that start cannot be taken back, as the earlier session belongs to the
//! old folder. While the coordinator is in a turn the change is refused.

use std::future::Future;
use std::io::ErrorKind;
use std::path::Path;
use std::sync::Arc;

use coocoo_proto::util::now_ms;
use coocoo_proto::{ApiError, ApiResult, FolderChange, ItemKind, Project, RulesMove};
use tokio::io::AsyncWriteExt;

use crate::coordinator::RULES_PATH;
use crate::state::{Agent, Life};
use crate::{Agents, handoff, write_meta};

impl Agents {
    /// Change the folder of `project` to `path` by running `change` (the registry's part) and
    /// move its coordinator along, also a switched-off one, so it works in the right folder once
    /// it is on again. `conflict` while the coordinator's agent is in a turn.
    pub async fn change_project_folder(
        self: &Arc<Self>,
        project: &Project,
        path: &str,
        change: impl Future<Output = ApiResult<Project>>,
    ) -> ApiResult<FolderChange> {
        self.runtime.get_or_init(tokio::runtime::Handle::current);
        self.refuse_while_draining()?;
        let _setup = self.coordinator_setup.lock().await;
        let agent_id = self.coordinators.lock().iter().find(|c| c.project_id == project.id).map(|c| c.agent_id.clone());
        let agent = agent_id.and_then(|id| self.get(&id).ok()).filter(|agent| {
            let st = agent.state.lock();
            st.life != Life::Stopped && st.summary.worktree.is_none()
        });
        // Held until the end: a prompt sent meanwhile starts in the new folder.
        let _gate = match &agent {
            Some(agent) => Some(agent.prompt_gate.lock().await),
            None => None,
        };
        if let Some(agent) = &agent
            && !agent.state.lock().quiet()
        {
            return Err(ApiError::conflict(
                "the project's coordinator is working (or waits for your answer); change the folder once its turn has ended, or stop it first",
            ));
        }

        let rules = copy_rules(Path::new(&project.path), Path::new(path))
            .await
            .map_err(|err| ApiError::conflict(format!("cannot copy {RULES_PATH} to {path}: {err}")))?;
        let changed = match change.await {
            Ok(changed) => changed,
            Err(err) => {
                if rules == RulesMove::Copied {
                    let _ = tokio::fs::remove_file(Path::new(path).join(RULES_PATH)).await;
                }
                return Err(err);
            }
        };

        let saved = self.edit_coordinators(|list| match list.iter_mut().find(|c| c.project_id == project.id) {
            Some(c) => {
                (c.project_path, c.updated_at) = (path.to_owned(), now_ms());
                Ok(((), vec![c.project_id.clone()]))
            }
            None => Ok(((), Vec::new())),
        });
        if let Err(err) = saved {
            tracing::warn!(project = %project.id, %err, "could not save the coordinator's new folder");
        }
        if let Some(agent) = &agent {
            self.move_agent(agent, path, rules).await;
        }
        Ok(FolderChange { project: changed, coordinator_moved: agent.is_some(), rules })
    }

    /// Let `agent` go on in `to` with its next prompt. The caller holds its `prompt_gate` and
    /// has checked that it is between turns.
    async fn move_agent(self: &Arc<Self>, agent: &Arc<Agent>, to: &str, rules: RulesMove) {
        let from = {
            let mut st = agent.state.lock();
            // Both are the old folder's.
            (st.commands, st.summary.diff) = (None, None);
            std::mem::replace(&mut st.summary.cwd, to.to_owned())
        };
        if let Err(err) = self.start_fresh(agent, "", None, "folder", true).await {
            tracing::warn!(agent = %agent.id, %err, "no handoff note for the coordinator's new folder");
        }
        // `start_fresh` leaves an agent nothing was said to as it is.
        if let Err(err) = self.stop_process(agent, Life::Hibernated, None).await {
            tracing::debug!(agent = %agent.id, %err, "the coordinator is gone");
            return;
        }
        {
            let mut st = agent.state.lock();
            st.leave_session(now_ms());
            (st.cut, st.cut_images, st.summary.fresh_undo) = (None, None, None);
            st.handoff = st.handoff.take().map(|note| handoff::moved(&note, &from, to));
        }
        let about_rules = match rules {
            RulesMove::None => String::new(),
            RulesMove::Copied => format!(". Its rules were copied to {RULES_PATH} there"),
            RulesMove::Kept => format!(". Both folders have a {RULES_PATH}: the one in the new folder counts now, the old one was left as it is"),
        };
        let notice = format!("The project's folder is now {to} (before: {from}); the coordinator continues there{about_rules}");
        self.push_item(agent, ItemKind::Notice, notice).await;
        let persisted = agent.clone();
        let _ = tokio::task::spawn_blocking(move || write_meta(&persisted)).await;
        self.changed(agent);
        self.schedule_refresh(agent, true);
    }
}

/// Copy the coordinator's rules from the folder `from` to `to`, never over existing ones. The
/// original stays: it may be committed in the old folder's repository.
async fn copy_rules(from: &Path, to: &Path) -> std::io::Result<RulesMove> {
    let rules = match tokio::fs::read(from.join(RULES_PATH)).await {
        Ok(rules) => rules,
        Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(RulesMove::None),
        Err(err) => return Err(err),
    };
    let target = to.join(RULES_PATH);
    if let Some(dir) = target.parent() {
        tokio::fs::create_dir_all(dir).await?;
    }
    match tokio::fs::OpenOptions::new().write(true).create_new(true).open(&target).await {
        Ok(mut file) => {
            file.write_all(&rules).await?;
            file.flush().await?;
            Ok(RulesMove::Copied)
        }
        Err(err) if err.kind() == ErrorKind::AlreadyExists => {
            let same = tokio::fs::read(&target).await.is_ok_and(|existing| existing == rules);
            Ok(if same { RulesMove::None } else { RulesMove::Kept })
        }
        Err(err) => Err(err),
    }
}

#[cfg(test)]
mod tests {
    use coocoo_proto::util::new_id;
    use coocoo_proto::{AgentRole, AgentStatus, Coordinator, Emitter, Paths, TimelineItem};
    use serde_json::json;

    use super::*;
    use crate::AgentsConfig;
    use crate::state::State;

    struct Fixture {
        root: std::path::PathBuf,
        agents: Arc<Agents>,
        agent: Arc<Agent>,
        project: Project,
        new: String,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    /// Project `p` in `<root>/old` whose sleeping coordinator `c` has a session and some chat.
    fn fixture() -> Fixture {
        let root = std::env::temp_dir().join(format!("coocoo-relocate-{}", new_id()));
        let dir = |name: &str| {
            std::fs::create_dir_all(root.join(name)).unwrap();
            root.join(name).to_str().unwrap().to_owned()
        };
        let (old, new) = (dir("old"), dir("new"));
        let agents = Agents::new(Emitter::new("h", 64), &Paths::under(root.join("home")), AgentsConfig::default());
        let coordinator: Coordinator = serde_json::from_value(json!({
            "projectId": "p", "projectPath": old, "agentId": "c", "enabled": true, "time": "07:30", "timezone": "UTC",
            "maxAgents": 5, "createdAt": 0, "updatedAt": 0,
        }))
        .unwrap();
        agents.coordinators.lock().push(coordinator);
        let mut summary = crate::state::tests::summary(AgentStatus::Hibernated);
        (summary.id, summary.project_id, summary.role) = ("c".into(), Some("p".into()), Some(AgentRole::Coordinator));
        (summary.cwd, summary.session_file) = (old.clone(), Some("/s/2026_abc.jsonl".into()));
        let agent = Arc::new(Agent::new(agents.root.join("c"), State::new(summary, Life::Hibernated)));
        std::fs::create_dir_all(&agent.dir).unwrap();
        for (kind, text) in [(ItemKind::User, "remember PAPAGEI"), (ItemKind::Assistant, "noted")] {
            let mut timeline = agent.timeline.lock();
            let seq = timeline.alloc();
            let item = TimelineItem { seq, id: seq.to_string(), ts: 1, kind, text: Some(text.into()), tool: None, partial: false, images: Vec::new(), from: Vec::new(), quiet: None };
            timeline.upsert(&item).unwrap();
        }
        agents.agents.write().insert("c".into(), agent.clone());
        let project = serde_json::from_value(json!({ "id": "p", "hostId": "h", "name": "P", "path": old, "addedAt": 0 })).unwrap();
        Fixture { root, agents, agent, project, new }
    }

    impl Fixture {
        fn rules(&self, folder: &str, text: &str) {
            std::fs::create_dir_all(self.root.join(folder).join(".coocoo")).unwrap();
            std::fs::write(self.root.join(folder).join(RULES_PATH), text).unwrap();
        }

        fn read_rules(&self, folder: &str) -> Option<String> {
            std::fs::read_to_string(self.root.join(folder).join(RULES_PATH)).ok()
        }

        async fn change(&self) -> ApiResult<FolderChange> {
            let moved = Project { path: self.new.clone(), ..self.project.clone() };
            self.agents.change_project_folder(&self.project, &self.new, async { Ok(moved) }).await
        }
    }

    #[tokio::test]
    async fn the_coordinator_continues_in_the_new_folder_with_its_chat() {
        let f = fixture();
        f.rules("old", "rule");
        let change = f.change().await.unwrap();
        assert_eq!((change.coordinator_moved, change.rules), (true, RulesMove::Copied));
        assert_eq!((f.read_rules("old").as_deref(), f.read_rules("new").as_deref()), (Some("rule"), Some("rule")));
        let c = f.agents.coordinator_of("c").unwrap();
        assert_eq!((c.project_path.as_str(), c.max_agents), (f.new.as_str(), 5));
        // On disk already, so a restart keeps it.
        let meta = std::fs::read_to_string(f.agent.dir.join("meta.json")).unwrap();
        assert!(meta.contains(&format!("\"cwd\":{}", json!(f.new))) || meta.contains(&format!("\"cwd\": {}", json!(f.new))), "{meta}");

        // omp would resume the session in the old folder: a fresh one, with no way back.
        {
            let st = f.agent.state.lock();
            assert_eq!((&st.summary.cwd, &st.summary.session_file, st.summary.fresh_undo), (&f.new, &None, None));
            assert_eq!(st.past_sessions.len(), 1);
            let note = st.handoff.as_deref().unwrap();
            for part in ["remember PAPAGEI", "session://abc", &f.new, &f.project.path] {
                assert!(note.contains(part), "{part}: {note}");
            }
        }
        assert!(f.agents.keep_context("c").await.is_err());
        assert_eq!(f.agent.timeline.lock().tail().iter().filter(|i| i.kind == ItemKind::User).count(), 1, "the chat stays");
    }

    #[tokio::test]
    async fn existing_rules_are_never_overwritten() {
        let f = fixture();
        f.rules("old", "old rule");
        f.rules("new", "new rule");
        assert_eq!(f.change().await.unwrap().rules, RulesMove::Kept);
        assert_eq!((f.read_rules("old").as_deref(), f.read_rules("new").as_deref()), (Some("old rule"), Some("new rule")));
    }

    #[tokio::test]
    async fn refused_while_the_coordinator_is_in_a_turn() {
        let f = fixture();
        f.rules("old", "rule");
        f.agent.state.lock().begin_prompt();
        assert_eq!(f.change().await.unwrap_err().code, "conflict");
        assert_eq!(f.read_rules("new"), None);
        assert_eq!(f.agent.summary().cwd, f.project.path);
        assert_eq!(f.agents.coordinator_of("c").unwrap().project_path, f.project.path);
    }

    #[tokio::test]
    async fn a_failed_change_leaves_everything_as_it_was() {
        let f = fixture();
        f.rules("old", "rule");
        let failed = f.agents.change_project_folder(&f.project, &f.new, async { Err(ApiError::conflict("taken")) }).await;
        assert_eq!(failed.unwrap_err().message, "taken");
        assert_eq!(f.read_rules("new"), None);
        assert_eq!(f.agent.summary().cwd, f.project.path);
    }
}
