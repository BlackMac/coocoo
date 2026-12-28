//! A fresh context for a new task: the chat stays (agent, timeline, title, directory), below it
//! a new omp session starts with a handoff note ([`crate::handoff`]) instead of the whole
//! earlier conversation. A long session re-reads its context on every request, and after a
//! pause re-writes it into the prompt cache, although a new task rarely needs it.
//!
//! - `agents.prompt` takes `context`: `keep` (default), `fresh`, or `auto` (fresh once the
//!   context is large and the agent has been idle for a while, [`Agents::fresh_after`]).
//! - The session left stays on disk and in `meta.json`; `agents.keepContext` takes the latest
//!   fresh start back until the next prompt.
//! - `handoff: "none"` leaves the note out, for a caller whose prompt carries all the new session
//!   should know (an assistant with a memory of its own).
//! - `AgentSummary.sessionCut` says where in the chat the current session begins.

use std::sync::Arc;

use coocoo_proto::util::now_ms;
use coocoo_proto::{AgentSummary, ApiError, ApiResult, DiffFile, DiffResult, ItemKind, SessionCut};
use omp_rpc::{Client, ImageContent, SetSessionNameCommand};
use serde_json::json;

use crate::handoff::{self, Handoff};
use crate::process::call;
use crate::state::{Agent, Cut, Delivery, Life, PendingPrompt, State};
use crate::{Agents, AgentsConfig, timeline};

/// From when a new task of this agent starts in a fresh session by itself (`context: "auto"`):
/// `agents.freshContextIdleSecs` after its last activity, while the context of its session holds
/// at least `agents.freshContextTokens` tokens. `None` below that.
pub(crate) fn fresh_after(config: &AgentsConfig, st: &State) -> Option<i64> {
    let min = config.fresh_context_tokens;
    if min == 0 || st.summary.session_file.is_none() {
        return None;
    }
    let idle_ms = i64::try_from(config.fresh_context_idle_secs).unwrap_or(i64::MAX).saturating_mul(1000);
    (st.summary.context_tokens? >= min).then(|| st.summary.last_activity_at.saturating_add(idle_ms))
}

impl Agents {
    /// [`fresh_after`] with this daemon's settings.
    pub(crate) fn fresh_after(&self, st: &State) -> Option<i64> {
        fresh_after(&self.config, st)
    }

    /// Switch `agent` to a fresh omp session for a new task that starts with `prompt`: build
    /// the handoff note, stop the process, set the session aside and mark the cut in the
    /// timeline. The note goes out with the next prompt. The caller holds `agent.prompt_gate`
    /// and has checked [`State::fresh_start`].
    pub(crate) async fn start_fresh(
        self: &Arc<Self>,
        agent: &Arc<Agent>,
        prompt: &str,
        images: Option<Vec<ImageContent>>,
        trigger: &'static str,
        with_note: bool,
    ) -> ApiResult<()> {
        let (session, todos, cwd, tokens, idle_ms) = {
            let st = agent.state.lock();
            let idle_ms = now_ms() - st.summary.last_activity_at;
            (st.summary.session_file.clone(), st.todos.clone(), st.summary.cwd.clone(), st.summary.context_tokens, idle_ms)
        };
        let Some(session) = session else { return Ok(()) };
        let changes = self.uncommitted(&cwd).await;
        let (path, tail) = {
            let tl = agent.timeline.lock();
            (tl.path().to_owned(), tl.tail())
        };
        let tasks = tokio::task::spawn_blocking(move || handoff::tasks(timeline::whole(&path, tail))).await.map_err(ApiError::internal)?;
        if tasks.is_empty() {
            // Nothing was said in this chat yet: its session is as fresh as one gets.
            return Ok(());
        }
        // Without a note the cut still shows in the chat, with nothing to unfold.
        let note = with_note
            .then(|| Handoff { tasks: &tasks, todos: &todos, changes: changes.as_deref(), cwd: &cwd, session_file: &session }.render());

        self.stop_process(agent, Life::Hibernated, None).await?;
        let now = now_ms();
        let stand_in = agent.state.lock().summary.stand_in.clone();
        if agent.state.lock().leave_session(now).is_none() {
            return Ok(());
        }
        let seq = self.push_item(agent, ItemKind::ContextCut, note.clone().unwrap_or_default()).await;
        {
            let mut st = agent.state.lock();
            st.handoff = note;
            st.cut_images = images;
            let before = st.summary.session_cut;
            st.cut = seq.map(|seq| Cut { seq, prompt: prompt.to_owned(), previous: session, before });
            st.summary.fresh_undo = seq;
            st.summary.session_cut = seq.map(|seq| SessionCut { seq, at: now }).or(before);
        }
        self.note_back(agent, stand_in).await;
        self.record_agent(agent, "context.fresh", |event| {
            let event = event.ms(idle_ms).meta("trigger", trigger).meta("note", with_note);
            match tokens {
                Some(tokens) => event.meta("tokens", tokens),
                None => event,
            }
        });
        self.changed(agent);
        Ok(())
    }

    /// `agents.keepContext`: take the latest fresh start back. The fresh session is set aside
    /// (a turn running in it is cut off), the earlier one is the agent's session again and gets
    /// the prompt the fresh one started with.
    pub(crate) async fn keep_context(self: &Arc<Self>, id: &str) -> ApiResult<AgentSummary> {
        let agent = self.get(id)?;
        self.refuse_while_draining()?;
        let gone = || ApiError::conflict("there is no fresh start to take back");
        let _turn = agent.sending.lock().await;
        let prompt = {
            let _gate = agent.prompt_gate.lock().await;
            {
                let st = agent.state.lock();
                if st.life == Life::Stopped {
                    return Err(ApiError::conflict("the agent is archived"));
                }
                if st.cut.is_none() {
                    return Err(gone());
                }
            }
            self.stop_process(&agent, Life::Hibernated, None).await?;
            {
                let mut st = agent.state.lock();
                let images = st.cut_images.take();
                let cut = st.rejoin_session(now_ms()).ok_or_else(gone)?;
                // Sent below, whether the fresh session had read it or not.
                let plain = |message: &str| message.trim_end_matches(crate::tools::REPORTED_NOTE).to_owned();
                let prompt = plain(&cut.prompt);
                let mut watch = None;
                st.outbox.retain(|e| {
                    let other = plain(&e.message) != prompt;
                    if !other {
                        watch.clone_from(&e.watch);
                    }
                    other
                });
                st.arriving.clone_from(&watch);
                st.begin_prompt();
                PendingPrompt { watch, ..PendingPrompt::new(cut.prompt, images, Delivery::FollowUp) }
            }
        };
        self.push_item(&agent, ItemKind::Notice, "Back to the full context: the earlier session continues".to_owned()).await;
        self.record_agent(&agent, "context.keep", |event| event);
        self.deliver(&agent, prompt, false).await?;
        Ok(agent.summary())
    }

    /// A fresh session of a chat gets the agent's title, so omp does not name it after the
    /// handoff note.
    pub(crate) async fn name_fresh_session(&self, agent: &Agent, client: &Arc<Client>, resumed: bool) {
        if resumed {
            return;
        }
        let title = {
            let st = agent.state.lock();
            if st.past_sessions.is_empty() {
                return;
            }
            st.summary.title.clone()
        };
        if let Err(err) = call(client.clone(), SetSessionNameCommand { name: title }).await {
            tracing::debug!(agent = %agent.id, %err, "cannot name the fresh session");
        }
    }

    /// Uncommitted changes in `cwd`; `None` when it is not a git repository (or git fails).
    async fn uncommitted(&self, cwd: &str) -> Option<Vec<DiffFile>> {
        let value = self.orch().ok()?.call(None, "git.diff".to_owned(), json!({ "cwd": cwd })).await.ok()?;
        serde_json::from_value::<DiffResult>(value).ok().map(|diff| diff.files)
    }
}

#[cfg(test)]
mod tests {
    use coocoo_proto::AgentStatus;

    use super::*;

    fn state(tokens: Option<u64>, session: bool, last_activity_at: i64) -> State {
        let mut summary = crate::state::tests::summary(AgentStatus::Hibernated);
        summary.context_tokens = tokens;
        summary.session_file = session.then(|| "/s/a.jsonl".to_owned());
        summary.last_activity_at = last_activity_at;
        State::new(summary, Life::Hibernated)
    }

    #[test]
    fn a_fresh_start_is_suggested_for_a_large_context_after_the_idle_time() {
        let defaults = AgentsConfig::default();
        assert_eq!(fresh_after(&defaults, &state(Some(150_000), true, 1_000)), Some(1_000 + 3_600_000));
        assert_eq!(fresh_after(&defaults, &state(Some(149_999), true, 1_000)), None);
        // Unknown size, or no session to leave.
        assert_eq!(fresh_after(&defaults, &state(None, true, 1_000)), None);
        assert_eq!(fresh_after(&defaults, &state(Some(500_000), false, 1_000)), None);

        let tuned = AgentsConfig { fresh_context_tokens: 1_000, fresh_context_idle_secs: 0, ..AgentsConfig::default() };
        assert_eq!(fresh_after(&tuned, &state(Some(1_000), true, 7)), Some(7));
        let off = AgentsConfig { fresh_context_tokens: 0, ..AgentsConfig::default() };
        assert_eq!(fresh_after(&off, &state(Some(900_000), true, 7)), None);
    }
}
