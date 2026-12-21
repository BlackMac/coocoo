//! Reports back to an agent that handed out work, so it does not have to block in
//! `coocoo_wait`.
//!
//! An agent that manages others (a project's coordinator, a persona's assistant) and starts an
//! agent of this host with `coocoo_spawn` or messages one with `coocoo_send` is owed a report
//! ([`Awaited`] in its `meta.json`). When that agent ends the turn the work caused, finished
//! (idle) or failed (error, also a crashed process), the report (id, title, outcome, full final
//! answer) is queued at the owner ([`Report`], also in `meta.json`) and delivered as a message
//! like `coocoo_send`'s: an owner between turns starts a new turn with it, a busy one gets it
//! once its turn ends (several due reports go out as one message). An agent that opens a dialog
//! for the user is reported as waiting, once per dialog, with what it asks ([`crate::relay`]:
//! the owner may answer it or pass it on); a waiting report whose dialog closed before it went
//! out is dropped. Its final answer follows when it is done. A dialog the owner passed on to
//! the user reports how it ended.
//!
//! - Collecting the answer with `coocoo_wait` drops the report ([`Agents::report_collected`]).
//! - A message to an agent that is itself owed a report by the sender is the answer to that
//!   work and owes nothing back; reports themselves are no `coocoo_send` and owe nothing either,
//!   so nothing ping-pongs.
//! - During a restart's drain nothing is reported or delivered: paused agents report when they
//!   finish after the restart; [`Agents::reports_after_restart`] settles what ended unseen.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use coocoo_proto::util::now_ms;
use coocoo_proto::{AgentStatus, UiRequest};
use omp_rpc::PromptStatus;
use serde::{Deserialize, Serialize};

use crate::Agents;
use crate::state::{Agent, Life, State};

/// How a waiting report ends: what the owner may do about it.
const WAITING_NEXT: &str = "Answer it yourself with coocoo_request_answer when the project's rules, your task or the conversation make the answer clear; pass it on to the user with coocoo_request_relay when it is their decision (a secret or a permission always is). If you do neither, it waits for the user in the agent's own chat. Its final answer is reported once it is done.";

/// An agent the owner handed work to and is owed a report by.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Awaited {
    pub agent_id: String,
    /// When the work was handed out (Unix ms).
    pub since: i64,
    /// Handed out on the owner's daily round, when nobody watches.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Outcome {
    Finished,
    /// The turn was aborted (e.g. by the user).
    Aborted,
    Error,
    /// Blocked on a dialog for the user; the turn goes on.
    Waiting,
    /// A dialog the owner passed on to the user was closed ([`crate::relay`]).
    Closed,
}

/// A report due to the owner.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Report {
    pub agent_id: String,
    pub title: String,
    pub outcome: Outcome,
    /// The final answer; for [`Outcome::Waiting`] what the dialog asks, for
    /// [`Outcome::Closed`] how it ended.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub quiet: bool,
    pub at: i64,
    /// The dialog a [`Outcome::Waiting`] or [`Outcome::Closed`] report is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

impl State {
    /// The reports to deliver now: only between turns, without an open dialog.
    fn take_due_reports(&mut self) -> Vec<Report> {
        let between_turns = !self.busy() && self.requests.is_empty() && matches!(self.life, Life::Live | Life::Hibernated | Life::Crashed);
        if self.deleted || !between_turns {
            return Vec::new();
        }
        std::mem::take(&mut self.reports)
    }

    /// The report of this agent's turn that just ended; `None` when it is not between turns
    /// (another one started meanwhile).
    fn turn_report(&self, agent_id: &str, stop: Option<PromptStatus>) -> Option<Report> {
        let outcome = match self.summary.status {
            AgentStatus::Error => Outcome::Error,
            AgentStatus::Idle | AgentStatus::Hibernated if stop == Some(PromptStatus::Aborted) => Outcome::Aborted,
            AgentStatus::Idle | AgentStatus::Hibernated => Outcome::Finished,
            _ => return None,
        };
        Some(Report {
            agent_id: agent_id.to_owned(),
            title: self.summary.title.clone(),
            outcome,
            text: self.last_output.clone(),
            error: (outcome == Outcome::Error).then(|| self.summary.error.clone()).flatten(),
            quiet: false,
            at: now_ms(),
            request_id: None,
        })
    }
}

/// The message that brings `reports` to their owner; `host` is this host's id.
pub(crate) fn report_message(reports: &[Report], host: &str) -> String {
    let parts: Vec<String> = reports
        .iter()
        .map(|r| {
            let what = match r.outcome {
                Outcome::Finished => "finished its turn",
                Outcome::Aborted => "stopped: its turn was aborted",
                Outcome::Error => "ended with an error",
                Outcome::Waiting => "is waiting for the user",
                Outcome::Closed => "the request you passed on to the user is closed",
            };
            let mut text = format!("[Report from agent “{}” (agentId {}, host {host}) via Coocoo: {what}]", r.title, r.agent_id);
            if let Some(error) = &r.error {
                text.push_str(&format!("\n\nError: {error}"));
            }
            match (r.outcome, &r.text) {
                (Outcome::Waiting, Some(request)) if r.request_id.is_some() => text.push_str(&format!("\n\n{request}\n\n{WAITING_NEXT}")),
                (Outcome::Closed, Some(how)) => text.push_str(&format!("\n\n{how}")),
                (Outcome::Waiting, question) => {
                    if let Some(question) = question {
                        text.push_str(&format!("\n\nIt asks: {question}"));
                    }
                    text.push_str("\n\nThe user answers in its chat; its final answer is reported once it is done.");
                }
                (_, Some(answer)) if !answer.trim().is_empty() => text.push_str(&format!("\n\n{}", answer.trim())),
                (Outcome::Finished | Outcome::Aborted, _) => text.push_str("\n\n(It gave no answer text.)"),
                _ => {}
            }
            if r.quiet {
                text.push_str("\n\n(You handed this out on your daily round: nobody is watching.)");
            }
            text
        })
        .collect();
    parts.join("\n\n")
}

/// What a waiting report says about `request`: the agent's text leading up to it (`lead`) and
/// the request itself.
fn waiting_text(lead: Option<&str>, request: &UiRequest) -> String {
    let mut text = String::new();
    if let Some(lead) = lead {
        text.push_str("Its last text before asking:\n");
        text.push_str(lead);
        text.push_str("\n\n");
    }
    text.push_str("The request:\n");
    text.push_str(&serde_json::to_string_pretty(&crate::relay::request_view(request, true)).unwrap_or_default());
    text
}

impl Agents {
    /// `owner` handed work to `target` (both on this host): it is owed a report when `target`
    /// ends the turn. Returns `false` when nothing is owed: `target` is unknown, is `owner`, or
    /// is itself owed a report by `owner` (the message answers its work).
    pub(crate) fn await_report(&self, owner: &str, target: &str) -> bool {
        if !self.would_await(owner, target) {
            return false;
        }
        let Ok(owner_agent) = self.get(owner) else { return false };
        let quiet = self.on_round(owner);
        {
            let mut st = owner_agent.state.lock();
            if !st.awaiting.iter().any(|a| a.agent_id == target) {
                st.awaiting.push(Awaited { agent_id: target.to_owned(), since: now_ms(), quiet });
                st.sync_awaiting();
            }
        }
        self.changed(&owner_agent);
        true
    }

    /// Whether handing work from `owner` to `target` owes `owner` a report
    /// ([`Agents::await_report`]).
    pub(crate) fn would_await(&self, owner: &str, target: &str) -> bool {
        owner != target
            && self.get(owner).is_ok()
            && self.get(target).is_ok_and(|t| !t.state.lock().awaiting.iter().any(|a| a.agent_id == owner))
    }

    /// `owner` got `target`'s answer with `coocoo_wait`: no report of it any more.
    pub(crate) fn report_collected(&self, owner: &str, target: &str) {
        let Ok(agent) = self.get(owner) else { return };
        let changed = {
            let mut st = agent.state.lock();
            let before = st.awaiting.len() + st.reports.len();
            st.awaiting.retain(|a| a.agent_id != target);
            st.reports.retain(|r| r.agent_id != target);
            st.sync_awaiting();
            st.awaiting.len() + st.reports.len() != before
        };
        if changed {
            self.changed(&agent);
        }
    }

    /// `target` was archived or deleted: nobody waits for it any more.
    pub(crate) fn reports_target_gone(&self, target: &str) {
        for owner in self.owners_of(target) {
            {
                let mut st = owner.state.lock();
                st.awaiting.retain(|a| a.agent_id != target);
                st.sync_awaiting();
            }
            self.changed(&owner);
        }
    }

    /// Agents owed a report by `target`.
    fn owners_of(&self, target: &str) -> Vec<Arc<Agent>> {
        self.agents.read().values().filter(|a| a.state.lock().awaiting.iter().any(|w| w.agent_id == target)).cloned().collect()
    }

    /// `agent` finished its work (turn end, crash, failed start; `stop`: the turn's worst prompt
    /// outcome, if it had one): report it to whoever is owed that, and deliver what is due to
    /// `agent` itself now that it is between turns.
    pub(crate) fn report_turn_end(&self, agent: &Arc<Agent>, stop: Option<PromptStatus>) {
        if self.draining.load(Ordering::Acquire) {
            // The turn a restart paused: it goes on afterwards.
            return;
        }
        self.relay_turn_ended(agent);
        let report = agent.state.lock().turn_report(&agent.id, stop);
        if let Some(report) = report {
            for owner in self.owners_of(&agent.id) {
                {
                    let mut st = owner.state.lock();
                    let quiet = st.awaiting.iter().any(|a| a.agent_id == agent.id && a.quiet);
                    st.awaiting.retain(|a| a.agent_id != agent.id);
                    st.sync_awaiting();
                    st.reports.push(Report { quiet, ..report.clone() });
                }
                self.changed(&owner);
                self.deliver_reports(&owner);
            }
        }
        self.deliver_reports(agent);
    }

    /// `agent` opened `request` for the user: tell its owners, with what it asks.
    pub(crate) fn report_waiting(&self, agent: &Arc<Agent>, request: &UiRequest) {
        if self.draining.load(Ordering::Acquire) {
            return;
        }
        let owners = self.owners_of(&agent.id);
        if owners.is_empty() {
            return;
        }
        let title = agent.summary().title;
        let text = waiting_text(crate::relay::lead_text(agent).as_deref(), request);
        for owner in owners {
            let told = {
                let mut st = owner.state.lock();
                let quiet = st.awaiting.iter().find(|a| a.agent_id == agent.id).map(|a| a.quiet);
                let known = st.reports.iter().any(|r| r.agent_id == agent.id && r.request_id.as_deref() == Some(request.id.as_str()));
                match quiet {
                    Some(quiet) if !known => {
                        st.reports.push(Report {
                            agent_id: agent.id.clone(),
                            title: title.clone(),
                            outcome: Outcome::Waiting,
                            text: Some(text.clone()),
                            error: None,
                            quiet,
                            at: now_ms(),
                            request_id: Some(request.id.clone()),
                        });
                        true
                    }
                    _ => false,
                }
            };
            if told {
                self.changed(&owner);
                self.deliver_reports(&owner);
            }
        }
    }

    /// Take the reports due to `owner` now and the message that carries them. A waiting report
    /// whose dialog closed meanwhile is dropped.
    pub(crate) fn due_reports(&self, owner: &Arc<Agent>) -> Option<(Vec<Report>, String)> {
        if self.draining.load(Ordering::Acquire) {
            return None;
        }
        let taken = owner.state.lock().take_due_reports();
        if taken.is_empty() {
            return None;
        }
        self.changed(owner);
        let reports: Vec<Report> = taken
            .into_iter()
            .filter(|r| match (r.outcome, &r.request_id) {
                (Outcome::Waiting, Some(id)) => self.get(&r.agent_id).is_ok_and(|a| a.state.lock().requests.iter().any(|q| q.id == *id)),
                (Outcome::Waiting, None) => self.summary(&r.agent_id).is_some_and(|s| s.status == AgentStatus::Waiting),
                _ => true,
            })
            .collect();
        if reports.is_empty() {
            return None;
        }
        let message = report_message(&reports, self.host_id());
        Some((reports, message))
    }

    /// Send `owner` its due reports when it is between turns (it starts a turn with them).
    /// Undelivered ones go back and wait for its next turn end or the next start.
    pub(crate) fn deliver_reports(&self, owner: &Arc<Agent>) {
        let Some((reports, message)) = self.due_reports(owner) else { return };
        let Some(me) = self.me.upgrade() else { return };
        let owner = owner.clone();
        self.handle().spawn(async move {
            if let Err(err) = me.prompt_report(&owner.id, message).await {
                tracing::warn!(agent = %owner.id, %err, "cannot deliver reports");
                {
                    let mut st = owner.state.lock();
                    if st.deleted || st.life == Life::Stopped {
                        return;
                    }
                    st.reports.splice(0..0, reports);
                }
                me.changed(&owner);
            }
        });
    }

    /// After a start, before [`Agents::resume_after_restart`] takes the restart marks: settle
    /// what is owed ([`Agents::settle_reports`]) and deliver what is due to agents that are not
    /// going to be resumed (those deliver at the end of their resumed turn).
    pub(crate) fn reports_after_restart(&self) {
        for owner in self.settle_reports() {
            if owner.state.lock().restart.is_none() {
                self.deliver_reports(&owner);
            }
        }
    }

    /// Turn what is owed by agents that ended unseen (the daemon died before it noted their turn
    /// end, or cut their turn off) into reports; drop what is owed by agents that are gone or
    /// archived. Agents a restart paused report once they finish. Returns the agents with
    /// reports due.
    fn settle_reports(&self) -> Vec<Arc<Agent>> {
        let all: Vec<Arc<Agent>> = self.agents.read().values().cloned().collect();
        let mut due = Vec::new();
        for owner in &all {
            let awaiting = owner.state.lock().awaiting.clone();
            let mut settled: Vec<(String, Option<Report>)> = Vec::new();
            for entry in &awaiting {
                let Ok(target) = self.get(&entry.agent_id) else {
                    settled.push((entry.agent_id.clone(), None));
                    continue;
                };
                let st = target.state.lock();
                if st.life == Life::Stopped {
                    settled.push((entry.agent_id.clone(), None));
                } else if st.restart.is_none()
                    && (st.summary.status == AgentStatus::Error || st.summary.last_activity_at >= entry.since)
                    && let Some(report) = st.turn_report(&target.id, None)
                {
                    settled.push((entry.agent_id.clone(), Some(Report { quiet: entry.quiet, ..report })));
                }
            }
            let has_reports = {
                let mut st = owner.state.lock();
                for (id, report) in &settled {
                    st.awaiting.retain(|a| a.agent_id != *id);
                    st.reports.extend(report.clone());
                }
                st.sync_awaiting();
                !st.reports.is_empty()
            };
            if !settled.is_empty() {
                self.changed(owner);
            }
            if has_reports {
                due.push(owner.clone());
            }
        }
        due
    }
}

#[cfg(test)]
mod tests {
    use coocoo_proto::util::new_id;
    use coocoo_proto::{AgentSummary, Emitter, Paths};

    use super::*;
    use crate::AgentsConfig;
    use crate::state::RestartMark;

    fn fleet(root: &std::path::Path) -> Arc<Agents> {
        Agents::new(Emitter::new("h", 16), &Paths::under(root.to_path_buf()), AgentsConfig::default())
    }

    fn add(agents: &Agents, id: &str, life: Life, edit: impl FnOnce(&mut State)) -> Arc<Agent> {
        let mut summary: AgentSummary = crate::state::tests::summary(AgentStatus::Idle);
        (summary.id, summary.title, summary.project_id) = (id.into(), format!("Agent {id}"), Some("p".into()));
        let mut state = State::new(summary, life);
        edit(&mut state);
        state.sync();
        let agent = Arc::new(Agent::new(agents.root.join(id), state));
        agents.agents.write().insert(id.into(), agent.clone());
        agent
    }

    /// A live agent in a turn.
    fn busy(st: &mut State) {
        st.outstanding = 1;
    }

    fn finish(agent: &Agent, answer: &str) {
        let mut st = agent.state.lock();
        st.outstanding = 0;
        st.last_output = Some(answer.to_owned());
        st.summary.last_activity_at = now_ms();
        st.sync();
    }

    fn temp() -> std::path::PathBuf {
        std::env::temp_dir().join(format!("coocoo-report-{}", new_id()))
    }

    #[tokio::test]
    async fn a_finished_turn_is_reported_once_the_owner_is_between_turns() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        let v = add(&agents, "v", Life::Live, busy);
        assert!(agents.await_report("c", "w"));
        assert!(agents.await_report("c", "v"));
        finish(&w, "Implemented and committed.");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        // The coordinator is in a turn: the report waits for its end.
        assert!(agents.due_reports(&c).is_none());
        assert_eq!(c.state.lock().reports.len(), 1);
        assert_eq!(c.state.lock().awaiting.len(), 1, "v still owes its report");
        finish(&v, "Released.");
        agents.report_turn_end(&v, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        let (reports, message) = agents.due_reports(&c).unwrap();
        assert_eq!(reports.len(), 2, "both report, independently of each other");
        assert!(message.starts_with("[Report from agent “Agent w” (agentId w, host h) via Coocoo: finished its turn]\n\nImplemented and committed."));
        assert!(message.contains("(agentId v, host h) via Coocoo: finished its turn]\n\nReleased."));
        // Delivered once.
        assert!(agents.due_reports(&c).is_none());
        // A later turn of w reports nothing: the work was reported.
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert!(c.state.lock().reports.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    /// `awaiting` of the next `agent.updated` event of `owner` on `events`.
    async fn awaiting_event(events: &mut tokio::sync::broadcast::Receiver<Arc<coocoo_proto::bus::BusEvent>>, owner: &str) -> Vec<String> {
        let wait = async {
            loop {
                let event = events.recv().await.unwrap();
                if event.name != coocoo_proto::events::AGENT_UPDATED {
                    continue;
                }
                let envelope: serde_json::Value = serde_json::from_str(&event.json).unwrap();
                let summary: AgentSummary = serde_json::from_value(envelope["data"].clone()).unwrap();
                if summary.id == owner {
                    return summary.awaiting;
                }
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), wait).await.expect("an agent.updated event of the owner")
    }

    #[tokio::test]
    async fn the_summary_lists_who_works_for_the_owner_and_updates_follow_it() {
        let root = temp();
        let agents = fleet(&root);
        let mut events = agents.emitter.subscribe();
        let c = add(&agents, "c", Life::Live, |_| {});
        let w = add(&agents, "w", Life::Live, busy);
        for id in ["v", "u"] {
            add(&agents, id, Life::Live, busy);
        }
        assert!(c.summary().awaiting.is_empty());
        for target in ["w", "v", "u"] {
            agents.await_report("c", target);
        }
        assert_eq!(c.summary().awaiting, ["w", "v", "u"], "in hand-out order");
        assert_eq!(awaiting_event(&mut events, "c").await, ["w", "v", "u"]);
        // A report settles its agent.
        finish(&w, "done");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert_eq!(c.summary().awaiting, ["v", "u"]);
        // So does coocoo_wait taking the answer, and the agent being archived or deleted.
        agents.report_collected("c", "v");
        assert_eq!(c.summary().awaiting, ["u"]);
        agents.reports_target_gone("u");
        assert!(c.summary().awaiting.is_empty());
        // Reported to the clients once the coalesced update goes out (reporting w starts the
        // owner's turn here, which fails without a process: the update is what counts).
        assert!(awaiting_event(&mut events, "c").await.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn an_error_is_reported_with_its_message() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        assert!(agents.await_report("c", "w"));
        {
            let mut st = w.state.lock();
            st.take_process(Life::Crashed);
            st.summary.error = Some("omp exited unexpectedly".into());
            st.sync();
        }
        agents.report_turn_end(&w, None);
        c.state.lock().outstanding = 0;
        let (reports, message) = agents.due_reports(&c).unwrap();
        assert_eq!(reports[0].outcome, Outcome::Error);
        assert!(message.contains("via Coocoo: ended with an error]\n\nError: omp exited unexpectedly"), "{message}");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn collecting_the_answer_with_coocoo_wait_drops_the_report() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        // The agent finished while the coordinator worked on, then it waited for it anyway.
        agents.await_report("c", "w");
        finish(&w, "done");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        agents.report_collected("c", "w");
        assert!(c.state.lock().reports.is_empty());
        // It waited before the agent finished.
        w.state.lock().outstanding = 1;
        agents.await_report("c", "w");
        agents.report_collected("c", "w");
        finish(&w, "done again");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        assert!(agents.due_reports(&c).is_none());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn reports_do_not_ping_pong() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        assert!(agents.await_report("c", "w"));
        // w answers the coordinator with coocoo_send: that is the answer, nothing is owed back.
        assert!(!agents.await_report("w", "c"));
        assert!(!agents.await_report("c", "c"));
        finish(&w, "done");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        assert_eq!(agents.due_reports(&c).unwrap().0.len(), 1);
        // The coordinator's turn on the report ends: nobody is owed anything for it.
        finish(&c, "Merged.");
        agents.report_turn_end(&c, Some(PromptStatus::Completed));
        assert!(w.state.lock().reports.is_empty() && w.state.lock().awaiting.is_empty());
        assert!(c.state.lock().reports.is_empty() && c.state.lock().awaiting.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_dialog_is_reported_once_and_the_answer_still_follows() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        agents.await_report("c", "w");
        let request = UiRequest {
            id: "r".into(),
            agent_id: "w".into(),
            method: "select".into(),
            payload: serde_json::json!({ "title": "Which database?", "options": ["SQLite", "Postgres"] }),
            created_at: 0,
            relay: None,
        };
        w.state.lock().add_request(request.clone());
        agents.report_waiting(&w, &request);
        agents.report_waiting(&w, &request);
        assert_eq!(c.state.lock().reports.len(), 1, "told once per dialog");
        c.state.lock().outstanding = 0;
        let (_, message) = agents.due_reports(&c).unwrap();
        assert!(message.contains("via Coocoo: is waiting for the user]\n\nThe request:\n"), "{message}");
        for part in ["\"requestId\": \"r\"", "\"title\": \"Which database?\"", "\"Postgres\"", "coocoo_request_answer", "coocoo_request_relay"] {
            assert!(message.contains(part), "{part}: {message}");
        }
        w.state.lock().resolve_request("r");
        c.state.lock().outstanding = 1;
        finish(&w, "SQLite it is.");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        c.state.lock().outstanding = 0;
        let (_, message) = agents.due_reports(&c).unwrap();
        assert!(message.contains("finished its turn]\n\nSQLite it is."));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn nothing_is_reported_for_the_turn_a_restart_pauses() {
        let root = temp();
        let agents = fleet(&root);
        let c = add(&agents, "c", Life::Live, busy);
        let w = add(&agents, "w", Life::Live, busy);
        agents.await_report("c", "w");
        agents.draining.store(true, Ordering::Release);
        finish(&w, "Paused at step 2.");
        agents.report_turn_end(&w, Some(PromptStatus::Completed));
        assert!(c.state.lock().reports.is_empty());
        assert_eq!(c.state.lock().awaiting.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn what_is_owed_survives_a_restart_and_is_delivered_once() {
        let root = temp();
        {
            let agents = fleet(&root);
            let c = add(&agents, "c", Life::Live, busy);
            let paused = add(&agents, "paused", Life::Live, busy);
            let unseen = add(&agents, "unseen", Life::Live, busy);
            let cut = add(&agents, "cut", Life::Live, busy);
            let done = add(&agents, "done", Life::Live, busy);
            for target in ["paused", "unseen", "cut", "done"] {
                agents.await_report("c", target);
            }
            // `done` was reported, the daemon stopped before the coordinator's turn ended.
            finish(&done, "Done before the restart.");
            agents.report_turn_end(&done, Some(PromptStatus::Completed));
            // `unseen` finished, but the daemon died before it noted that.
            finish(&unseen, "Finished unseen.");
            // `paused` paused for the restart and is resumed afterwards.
            paused.state.lock().restart = Some(RestartMark::Paused);
            finish(&paused, "Paused.");
            // `cut`'s turn is cut off by the dying daemon: it stays `running` in meta.json.
            c.state.lock().restart = Some(RestartMark::Paused);
            // Let the coalesced writes of the changes above go first.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            for agent in [&c, &paused, &unseen, &cut, &done] {
                crate::write_meta(agent);
            }
        }
        let agents = fleet(&root);
        let c = agents.get("c").unwrap();
        let due = agents.settle_reports();
        assert_eq!(due.len(), 1);
        let mut ids: Vec<(String, Outcome)> = c.state.lock().reports.iter().map(|r| (r.agent_id.clone(), r.outcome)).collect();
        ids.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(
            ids,
            [("cut".into(), Outcome::Error), ("done".into(), Outcome::Finished), ("unseen".into(), Outcome::Finished)]
        );
        let awaiting: Vec<String> = c.state.lock().awaiting.iter().map(|a| a.agent_id.clone()).collect();
        assert_eq!(awaiting, ["paused"]);
        assert_eq!(c.summary().awaiting, ["paused"], "the summary follows the record after a restart");
        // The coordinator is resumed after the restart: the reports go out at the end of that
        // turn, once.
        let (reports, _) = agents.due_reports(&c).unwrap();
        assert_eq!(reports.len(), 3);
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        crate::write_meta(&c);
        let agents = fleet(&root);
        let c = agents.get("c").unwrap();
        agents.settle_reports();
        assert!(c.state.lock().reports.is_empty());
        let _ = std::fs::remove_dir_all(root);
    }
}
