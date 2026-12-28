//! Agent supervisor. Every agent is one `omp --mode rpc-ui` process (the RPC protocol plus
//! omp's tool dialogs such as `ask`) driven through the vendored official client (`omp-rpc`).
//! Handles the `agents.*` methods.
//!
//! - Processes start lazily (on create/prompt) and are hibernated when idle; a hibernated agent
//!   resumes its omp session (`--resume <sessionFile>`) on the next prompt.
//! - Each live process has one dedicated thread that maps its events to timeline items and
//!   status changes ([`mapper`]); nothing polls while agents are idle.
//! - State survives daemon restarts: `<data_dir>/agents/<id>/meta.json` + `timeline.jsonl`,
//!   plus the images of user messages and tool results in `images/` (`<seq>-<index>.<ext>`,
//!   `agents.image`; `agents.images` lists the items that have any).
//!   A restarting daemon lets running agents pause first and tells them when it is back
//!   ([`restart`]).

mod api;
mod attachment;
mod board;
mod branch;
mod coordinator;
mod coworkers;
mod cron;
mod feed;
mod fleet;
mod forum;
mod fresh;
mod handoff;
mod image;
mod improver;
pub mod intros;
mod kept;
mod long_message;
mod mailbox;
mod mapper;
mod needs;
mod outbox;
mod own_name;
mod pages;
mod process;
mod provider_error;
mod quota;
mod refusal;
mod relay;
mod relocate;
mod report;
mod restart;
mod sandbox;
mod schedule;
mod secret;
mod slash;
mod state;
mod timeline;
mod title;
mod tools;
mod transcript;
mod usage;
mod wait;

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::Duration;

use coocoo_proto::insights::{Actor, InsightEvent, InsightsSink, LedgerEntry};
use coocoo_proto::util::{now_ms, read_json, write_json_atomic};
use coocoo_proto::{
    AgentSummary, ApiError, ApiResult, Emitter, ItemKind, Orchestrator, Paths, ProviderUsage, TimelineEvent,
    TimelineItem, UiRequest, events,
};
use parking_lot::RwLock;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::runtime::Handle;

pub use crate::improver::{HandOut, Spending, descends};
use crate::state::{Agent, Life, Meta, RestartMark, State};

/// `[agents]` section of `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct AgentsConfig {
    /// omp executable; default: `omp` on PATH, then `~/.local/bin/omp`, `~/.bun/bin/omp`.
    pub omp_path: Option<String>,
    /// Stop idle agent processes after this many seconds (session kept, resumed on demand).
    /// `0` disables hibernation.
    pub hibernate_after_secs: u64,
    /// Default `provider/modelId` for new agents; `None` = omp's configured default.
    pub default_model: Option<String>,
    pub default_thinking: Option<String>,
    /// Extra CLI args appended to every `omp --mode rpc` invocation.
    pub extra_args: Vec<String>,
    /// On a restart, how long running agents get to pause before their processes are stopped.
    pub restart_grace_secs: u64,
    /// From this many tokens in an agent's context on, a new task should start in a fresh omp
    /// session with a handoff note (`AgentSummary.freshAfter`, `agents.prompt` with `context`).
    /// `0`: never suggested (an explicit `context: "fresh"` still works).
    pub fresh_context_tokens: u64,
    /// How long the agent must have been idle before `context: "auto"` starts fresh: long
    /// enough that the provider's prompt cache of the old context is gone anyway.
    pub fresh_context_idle_secs: u64,
}

impl Default for AgentsConfig {
    fn default() -> Self {
        Self {
            omp_path: None,
            hibernate_after_secs: 900,
            default_model: None,
            default_thinking: None,
            extra_args: Vec::new(),
            restart_grace_secs: 60,
            fresh_context_tokens: 150_000,
            fresh_context_idle_secs: 3600,
        }
    }
}

/// Delay that coalesces bursts of summary changes into one `agent.updated` + `meta.json` write.
const SUMMARY_COALESCE: Duration = Duration::from_millis(80);
/// How often the hibernation sweep runs while at least one process is alive.
const HIBERNATE_TICK: Duration = Duration::from_secs(30);

pub struct Agents {
    me: Weak<Agents>,
    emitter: Emitter,
    /// `<data_dir>/agents`.
    root: PathBuf,
    config: AgentsConfig,
    omp: PathBuf,
    orchestrator: OnceLock<Arc<dyn Orchestrator>>,
    /// Usage log and agent ledger; without one nothing is recorded.
    insights: OnceLock<Arc<dyn InsightsSink>>,
    runtime: OnceLock<Handle>,
    agents: RwLock<HashMap<String, Arc<Agent>>>,
    models: tokio::sync::Mutex<Option<api::CachedModels>>,
    /// `agents.usage` per provider and when it was read (by the clock of the limits); one fetch at
    /// a time so concurrent viewers share it.
    usage: tokio::sync::Mutex<HashMap<String, (i64, ProviderUsage)>>,
    /// The hibernation sweep task is running.
    hibernator: AtomicBool,
    /// A restart is draining the agents ([`Agents::drain`]): new prompts and agents are refused.
    draining: AtomicBool,
    /// `<data_dir>/boards`: one Kanban board per project.
    boards_dir: PathBuf,
    /// Boards loaded so far, by project id.
    boards: parking_lot::Mutex<HashMap<String, coocoo_proto::Board>>,
    /// Every project's scheduled runs (`schedules.*`), persisted in `schedules_file`.
    schedules: parking_lot::Mutex<Vec<coocoo_proto::Schedule>>,
    schedules_file: PathBuf,
    /// The host's Forum ([`forum`]).
    forum: parking_lot::Mutex<forum::Forum>,
    /// What agents need from the user ([`needs`]).
    needs: parking_lot::Mutex<needs::Needs>,
    /// What is finished in the projects ([`feed`]).
    feed: parking_lot::Mutex<feed::Feed>,
    /// One look at a time.
    feed_check: tokio::sync::Mutex<()>,
    /// What runs and can be looked at in a browser ([`pages`]).
    pages: parking_lot::Mutex<pages::Pages>,
    /// One look at a time.
    pages_check: tokio::sync::Mutex<()>,
    /// Limits of the model providers and who waits for their end ([`quota`]).
    quota: Arc<quota::Quota>,
    /// What follows when a model refuses to answer ([`refusal`]).
    refusals: refusal::Refusals,
    /// Wakes the scheduler when the schedules, the coordinators or the Forum change.
    schedule_wake: Arc<tokio::sync::Notify>,
    /// Every project's coordinator (`coordinators.*`), persisted in `coordinators_file`.
    coordinators: parking_lot::Mutex<Vec<coocoo_proto::Coordinator>>,
    coordinators_file: PathBuf,
    /// Serializes `coordinators.set`.
    coordinator_setup: tokio::sync::Mutex<()>,
    /// Serializes changes to the coordinators' rules files.
    rules_io: tokio::sync::Mutex<()>,
    /// The Fleet Coordinator this host follows ([`fleet`]), persisted in `fleet_file`.
    fleet: parking_lot::Mutex<fleet::Fleet>,
    fleet_file: PathBuf,
    /// The Improver this host follows ([`improver`]), persisted in `improver_file`.
    improver: parking_lot::Mutex<fleet::Fleet>,
    improver_file: PathBuf,
    /// What belongs to the Improver of this host, on or off.
    improver_store: parking_lot::Mutex<improver::Store>,
    /// Where it can go, and what is known about that ([`improver`]).
    improver_moving: improver::Moving,
    intros: intros::Intros,
    /// Serializes `fleet.set` and `improver.set`.
    fleet_setup: tokio::sync::Mutex<()>,
    /// What waits here for agents of linked hosts ([`mailbox`]), persisted in `mail_file`.
    mail: parking_lot::Mutex<mailbox::Mailbox>,
    mail_file: PathBuf,
    /// Watch ids of hand-outs to linked hosts that have not returned yet.
    handing_out: parking_lot::Mutex<HashSet<String>>,
    /// One fetch at a time per linked host.
    mail_fetch: parking_lot::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Coordinator agents on their daily round, until it ends or another message reaches them:
    /// nobody is there to answer a dialog.
    rounds: parking_lot::Mutex<HashSet<String>>,
    /// Open confirmations of a coordinator's tools by request id.
    confirmations: parking_lot::Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>,
    /// `<data_dir>/secrets`: one store per project (`<projectId>.json`, 0600).
    secrets_dir: PathBuf,
    /// Secrets loaded so far, by project id.
    secrets: parking_lot::Mutex<HashMap<String, secret::ProjectSecrets>>,
    /// Serializes changes to the stores and the files secrets are written into.
    secret_io: parking_lot::Mutex<()>,
    /// Open `coocoo_secret_request` calls by request id.
    secret_waiters: parking_lot::Mutex<HashMap<String, secret::Waiter>>,
}

impl Agents {
    /// Loads persisted agents from `<data_dir>/agents/`; previously live agents come back as
    /// `hibernated` (no process is spawned until they are prompted), those whose turn a daemon
    /// crash cut off as `error`. Boards of earlier versions, kept per agent, move to their
    /// projects here.
    pub fn new(emitter: Emitter, paths: &Paths, config: AgentsConfig) -> Arc<Self> {
        let root = paths.data_dir.join("agents");
        let agents = load_agents(&root);
        let boards_dir = paths.data_dir.join("boards");
        let schedules_file = paths.data_dir.join("schedules.json");
        let schedules = schedule::load(&schedules_file);
        let coordinators_file = paths.data_dir.join("coordinators.json");
        let coordinators = coordinator::load(&coordinators_file);
        let fleet_file = paths.data_dir.join("fleet.json");
        let improver_file = paths.data_dir.join("improver.json");
        let mail_file = paths.data_dir.join("fleet-mail.json");
        board::migrate_agent_boards(&root, &boards_dir, |id| {
            let summary = agents.get(id)?.summary();
            Some((summary.project_id?, summary.title))
        });
        let omp = process::resolve_omp(config.omp_path.as_deref());
        for agent in agents.values() {
            // Also for agents whose `meta.json` an earlier version wrote.
            let mut st = agent.state.lock();
            st.summary.fresh_after = fresh::fresh_after(&config, &st);
        }
        let host_id = emitter.host_id().to_owned();
        let agents = Arc::new_cyclic(|me| Self {
            me: me.clone(),
            emitter,
            root,
            config,
            omp,
            orchestrator: OnceLock::new(),
            insights: OnceLock::new(),
            runtime: OnceLock::new(),
            agents: RwLock::new(agents),
            models: tokio::sync::Mutex::new(None),
            usage: tokio::sync::Mutex::new(HashMap::new()),
            hibernator: AtomicBool::new(false),
            draining: AtomicBool::new(false),
            boards_dir,
            boards: parking_lot::Mutex::new(HashMap::new()),
            schedules: parking_lot::Mutex::new(schedules),
            schedules_file,
            forum: parking_lot::Mutex::new(forum::Forum::load(&paths.data_dir)),
            needs: parking_lot::Mutex::new(needs::Needs::load(&paths.data_dir)),
            feed: parking_lot::Mutex::new(feed::Feed::load(&paths.data_dir, &host_id)),
            feed_check: tokio::sync::Mutex::new(()),
            pages: parking_lot::Mutex::new(pages::Pages::load(&paths.data_dir)),
            pages_check: tokio::sync::Mutex::new(()),
            quota: Arc::new(quota::Quota::load(&paths.data_dir)),
            refusals: refusal::Refusals::load(&paths.data_dir),
            schedule_wake: Arc::new(tokio::sync::Notify::new()),
            coordinators: parking_lot::Mutex::new(coordinators),
            coordinators_file,
            coordinator_setup: tokio::sync::Mutex::new(()),
            rules_io: tokio::sync::Mutex::new(()),
            fleet: parking_lot::Mutex::new(fleet::load(&fleet_file)),
            fleet_file,
            improver: parking_lot::Mutex::new(fleet::load(&improver_file)),
            improver_file,
            improver_store: parking_lot::Mutex::new(improver::Store::load(&paths.data_dir)),
            improver_moving: improver::Moving::load(&paths.data_dir),
            intros: intros::Intros::load(&paths.data_dir),
            fleet_setup: tokio::sync::Mutex::new(()),
            mail: parking_lot::Mutex::new(mailbox::load(&mail_file)),
            mail_file,
            handing_out: parking_lot::Mutex::new(HashSet::new()),
            mail_fetch: parking_lot::Mutex::new(HashMap::new()),
            rounds: parking_lot::Mutex::new(HashSet::new()),
            confirmations: parking_lot::Mutex::new(HashMap::new()),
            secrets_dir: paths.data_dir.join("secrets"),
            secrets: parking_lot::Mutex::new(HashMap::new()),
            secret_io: parking_lot::Mutex::new(()),
            secret_waiters: parking_lot::Mutex::new(HashMap::new()),
        });
        for agent in agents.agents.read().values() {
            let (fleet, improver) = (agents.is_fleet_coordinator(&agent.id), agents.is_improver(&agent.id));
            let mut st = agent.state.lock();
            (st.summary.fleet, st.summary.improver) = (fleet, improver);
        }
        agents.hold_unused_rounds();
        agents.forum_after_start();
        agents
    }

    /// Must be called once before the first `dispatch`, inside the runtime. Also starts the
    /// board source poller and the scheduler.
    pub fn set_orchestrator(self: &Arc<Self>, orchestrator: Arc<dyn Orchestrator>) {
        let _ = self.orchestrator.set(orchestrator);
        if let Ok(handle) = Handle::try_current() {
            let _ = self.runtime.set(handle);
            self.start_board_poller();
            self.name_coordinators();
            self.start_scheduler();
            self.start_quota();
            self.start_fleet();
            self.start_improver();
            self.start_feed();
        }
    }

    /// Where domain events and agent identity changes are reported; set once at startup.
    pub fn set_insights(&self, sink: Arc<dyn InsightsSink>) {
        let _ = self.insights.set(sink);
    }

    /// The omp executable agents run (its `stats` subcommand feeds the usage statistics).
    pub fn omp_path(&self) -> &Path {
        &self.omp
    }

    /// Summaries of every agent on this host.
    pub fn summaries(&self) -> Vec<AgentSummary> {
        self.agents.read().values().map(|agent| agent.summary()).collect()
    }

    /// Summary of agent `id`, if this host has it.
    pub fn summary(&self, id: &str) -> Option<AgentSummary> {
        self.agents.read().get(id).map(|agent| agent.summary())
    }

    /// `agents.*`, `boards.*`, `schedules.*`, `forum.*`, `needs.*`, `feed.*`, `pages.*`, `coordinators.*`, `fleet.*`, `improver.*` and `secrets.*`.
    pub async fn dispatch(self: &Arc<Self>, method: &str, params: Value) -> ApiResult<Value> {
        self.runtime.get_or_init(Handle::current);
        self.handle_method(method, params).await
    }

    /// `(agent id, omp pid)` for every live process.
    pub fn pids(&self) -> Vec<(String, u32)> {
        self.agents
            .read()
            .values()
            .filter_map(|agent| agent.state.lock().proc.as_ref().map(|p| (agent.id.clone(), p.pid)))
            .collect()
    }

    /// Persist state and stop every omp process (sessions stay resumable). Open dialogs are kept
    /// ([`kept`]). After [`Agents::drain`], agents still in a turn are marked to be told on the
    /// next start that the restart cut them off; so are, in any case, those whose dialog goes.
    pub async fn shutdown(&self) {
        let draining = self.draining.load(Ordering::Acquire);
        let agents: Vec<Arc<Agent>> = self.agents.read().values().cloned().collect();
        let mut teardown = Vec::new();
        let mut at_rest = Vec::new();
        for agent in agents {
            let (proc, requests) = {
                let mut st = agent.state.lock();
                let resting = !matches!(st.life, Life::Live | Life::Starting);
                if resting && !st.continues {
                    drop(st);
                    at_rest.push(agent);
                    continue;
                }
                st.goes_on_after_restart();
                let (busy, asked) = (st.busy(), !st.requests.is_empty());
                let (proc, requests) = st.take_process(Life::Hibernated);
                let gone = st.keep_dialogs(requests);
                // One that only waits for the user goes on with the answer.
                if !gone.is_empty() || (draining && busy && !asked) {
                    st.restart = Some(RestartMark::Interrupted);
                }
                (proc, gone)
            };
            for request in &requests {
                self.request_closed(&agent, request, relay::End::Shutdown);
            }
            teardown.push(tokio::task::spawn_blocking(move || {
                drop(proc);
                write_meta(&agent);
            }));
        }
        // What changed just now is not written yet, as when a paused agent went to sleep.
        teardown.push(tokio::task::spawn_blocking(move || at_rest.iter().for_each(|agent| write_unsaved_meta(agent))));
        for task in teardown {
            let _ = task.await;
        }
    }

    // ─── shared plumbing ──────────────────────────────────────────────────────────────────

    fn handle(&self) -> Handle {
        self.runtime.get_or_init(Handle::current).clone()
    }

    fn orch(&self) -> ApiResult<Arc<dyn Orchestrator>> {
        self.orchestrator.get().cloned().ok_or_else(|| ApiError::unavailable("orchestrator not initialized"))
    }

    fn get(&self, id: &str) -> ApiResult<Arc<Agent>> {
        self.agents.read().get(id).cloned().ok_or_else(|| ApiError::not_found(format_args!("agent {id}")))
    }

    fn host_id(&self) -> &str {
        self.emitter.host_id()
    }

    /// The agent's summary changed: emit `agent.updated`, persist `meta.json` and report its
    /// identity to the agent ledger, coalesced.
    fn changed(&self, agent: &Arc<Agent>) {
        agent.meta_unsaved.store(true, Ordering::Release);
        if agent.flush_scheduled.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        let agent = agent.clone();
        self.handle().spawn(async move {
            tokio::time::sleep(SUMMARY_COALESCE).await;
            agent.flush_scheduled.store(false, Ordering::Release);
            let summary = {
                let st = agent.state.lock();
                if st.deleted {
                    return;
                }
                st.summary.clone()
            };
            me.emitter.emit(events::AGENT_UPDATED, &summary);
            me.record_ledger(&summary, None);
            // Not after a shutdown, which wrote everything: the file is the next daemon's then.
            let _ = tokio::task::spawn_blocking(move || write_unsaved_meta(&agent)).await;
        });
    }

    fn emit_item(&self, agent_id: &str, item: TimelineItem) {
        self.emitter.emit(events::AGENT_TIMELINE, &TimelineEvent { agent_id: agent_id.to_owned(), item });
    }

    /// Report a usage-log event (no-op without a sink).
    fn record(&self, build: impl FnOnce() -> InsightEvent) {
        if let Some(sink) = self.insights.get() {
            sink.event(build());
        }
    }

    /// Report a domain event about `agent`, tagged with its id and project. Locks the agent's
    /// state, so never call it while holding that lock.
    fn record_agent(&self, agent: &Agent, kind: &str, build: impl FnOnce(InsightEvent) -> InsightEvent) {
        self.record(|| {
            let project = agent.state.lock().summary.project_id.clone();
            build(InsightEvent::new(kind).agent(agent.id.as_str()).project(project))
        });
    }

    /// Tell the usage log that the daemon itself (not a person or an agent, whose `agents.prompt`
    /// is recorded) sends agent `id` this prompt: the statistics tell them apart by it.
    fn record_own_prompt(&self, id: &str, message: &str) {
        if let Ok(agent) = self.get(id) {
            self.record_agent(&agent, "prompt.daemon", |event| InsightEvent { actor: Actor::Daemon, ..event }.meta("chars", message.chars().count()));
        }
    }

    /// Report the agent's identity to the ledger, which skips entries that did not change.
    fn record_ledger(&self, summary: &AgentSummary, deleted_at: Option<i64>) {
        if let Some(sink) = self.insights.get() {
            sink.agent(LedgerEntry {
                ts: now_ms(),
                agent_id: summary.id.clone(),
                title: summary.title.clone(),
                project_id: summary.project_id.clone(),
                cwd: summary.cwd.clone(),
                worktree: summary.worktree.as_ref().map(|w| w.path.clone()),
                session_file: summary.session_file.clone(),
                parent_id: summary.parent_id.clone(),
                created_at: summary.created_at,
                deleted_at,
            });
        }
    }

    /// Dialogs dropped with the agent's process: gone for the clients, cancelled in the log.
    fn requests_dropped(&self, agent: &Agent, requests: &[UiRequest]) {
        for request in requests {
            self.emit_resolved(&agent.id, &request.id);
            self.request_closed(agent, request, relay::End::Gone);
        }
    }

    /// Report a model change (`cause`: user, switch, fallback, respawn, refusal); `from` is `None` when
    /// the previous model was not known.
    fn record_model_change(&self, agent: &Agent, from: Option<&str>, to: &str, cause: &'static str) {
        self.record_agent(agent, "model.change", |event| {
            let event = event.meta("to", to).meta("cause", cause);
            match from {
                Some(from) => event.meta("from", from),
                None => event,
            }
        });
    }

    fn emit_resolved(&self, agent_id: &str, request_id: &str) {
        self.emitter.emit(events::AGENT_REQUEST_RESOLVED, &json!({ "agentId": agent_id, "requestId": request_id }));
    }

    /// Append a finished notice/error item and return its `seq`. Blocking (file append): call
    /// off the async runtime.
    fn push_item_blocking(&self, agent: &Agent, kind: ItemKind, text: String) -> u64 {
        let live = agent.state.lock().is_live();
        let item = {
            let mut tl = agent.timeline.lock();
            let seq = tl.alloc();
            let item = TimelineItem { seq, id: seq.to_string(), ts: now_ms(), kind, text: Some(text), tool: None, partial: false, images: Vec::new(), from: Vec::new(), quiet: None };
            if let Err(err) = tl.upsert(&item) {
                tracing::warn!(agent = %agent.id, %err, "timeline write failed");
            }
            if !live {
                // No more writes expected until the next spawn; don't hold the descriptor.
                tl.close();
            }
            item
        };
        let seq = item.seq;
        self.emit_item(&agent.id, item);
        seq
    }

    /// [`Agents::push_item_blocking`] off the runtime; `None` when the daemon is going down.
    async fn push_item(&self, agent: &Arc<Agent>, kind: ItemKind, text: String) -> Option<u64> {
        let me = self.me.upgrade()?;
        let agent = agent.clone();
        tokio::task::spawn_blocking(move || me.push_item_blocking(&agent, kind, text)).await.ok()
    }

    /// Start the hibernation sweep unless it runs already (or hibernation is disabled). The
    /// sweep ends by itself once no process is alive.
    fn ensure_hibernator(&self) {
        if self.config.hibernate_after_secs == 0 || self.hibernator.swap(true, Ordering::AcqRel) {
            return;
        }
        let me = self.me.clone();
        self.handle().spawn(async move {
            let mut tick = tokio::time::interval(HIBERNATE_TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            tick.tick().await;
            loop {
                tick.tick().await;
                let Some(this) = me.upgrade() else { return };
                this.sweep().await;
                if !this.any_live() {
                    this.hibernator.store(false, Ordering::Release);
                    // A process may have started between the check and the store.
                    if !this.any_live() || this.hibernator.swap(true, Ordering::AcqRel) {
                        return;
                    }
                }
            }
        });
    }

    fn any_live(&self) -> bool {
        self.agents.read().values().any(|a| matches!(a.state.lock().life, Life::Live | Life::Starting))
    }

    async fn sweep(&self) {
        let after = Duration::from_secs(self.config.hibernate_after_secs);
        let idle = |keep_awake: &HashSet<String>| -> Vec<Arc<Agent>> {
            self.agents.read().values().filter(|agent| agent.state.lock().hibernatable(after, keep_awake)).cloned().collect()
        };
        let mut agents = idle(&HashSet::new());
        if agents.is_empty() {
            return;
        }
        // Only now ask which projects keep their agents awake; without an answer, nothing
        // sleeps this round.
        let Some(keep_awake) = self.keep_awake_projects().await else { return };
        if !keep_awake.is_empty() {
            agents = idle(&keep_awake);
        }
        for agent in agents {
            let minutes = after.as_secs().div_ceil(60);
            let when = if agent.state.lock().summary.paused.is_some() { "when the limit is over" } else { "on the next message" };
            let note = format!("Hibernated after {minutes} min idle; the session resumes {when}");
            if let Err(err) = self.hibernate(&agent, note).await {
                tracing::warn!(agent = %agent.id, %err, "hibernation failed");
            }
        }
    }

    /// Ids of this host's projects whose persona (`.coocoo/persona.toml`) sets `keepAwake`;
    /// `None` when the projects cannot be read.
    async fn keep_awake_projects(&self) -> Option<HashSet<String>> {
        let listed = match self.orch() {
            Ok(orch) => orch.call(None, "projects.list".to_owned(), Value::Null).await,
            Err(err) => Err(err),
        };
        let list = listed.and_then(|v| serde_json::from_value::<Vec<coocoo_proto::Project>>(v).map_err(ApiError::from));
        match list {
            Ok(list) => Some(list.into_iter().filter(|p| p.persona.as_ref().is_some_and(|persona| persona.keep_awake)).map(|p| p.id).collect()),
            Err(err) => {
                tracing::warn!(%err, "cannot list projects for the idle sweep");
                None
            }
        }
    }

    /// Hibernate a live agent (idle sweep, `agents.hibernate`).
    async fn hibernate(&self, agent: &Arc<Agent>, note: String) -> ApiResult<()> {
        if self.stop_process(agent, Life::Hibernated, Some(note)).await? {
            self.record_agent(agent, "agent.hibernate", |event| event);
        }
        Ok(())
    }

    /// Stop the agent's process (if any) and move it to `life`. Pending dialogs are resolved.
    /// Returns `false` when the agent was in that state already.
    async fn stop_process(&self, agent: &Arc<Agent>, life: Life, note: Option<String>) -> ApiResult<bool> {
        let _lifecycle = agent.lifecycle.lock().await;
        self.hold_outbox(agent).await;
        let (proc, requests) = {
            let mut st = agent.state.lock();
            if st.deleted {
                return Err(ApiError::not_found(format_args!("agent {}", agent.id)));
            }
            if st.life == life || (life == Life::Hibernated && !st.is_live()) {
                return Ok(false);
            }
            st.take_process(life)
        };
        self.requests_dropped(agent, &requests);
        if let Some(proc) = proc {
            // Teardown (SIGTERM, wait, SIGKILL) blocks for up to ~2 s.
            let _ = tokio::task::spawn_blocking(move || drop(proc)).await;
        }
        if let Some(note) = note {
            self.push_item(agent, ItemKind::Notice, note).await;
        }
        self.changed(agent);
        Ok(true)
    }
}

/// Write `meta.json` from the current state (blocking).
fn write_meta(agent: &Agent) {
    let guard = agent.meta_write.lock();
    write_meta_locked(agent, &guard);
}

/// [`write_meta`] unless the file has everything already; waits for a write under way.
fn write_unsaved_meta(agent: &Agent) {
    let guard = agent.meta_write.lock();
    if agent.meta_unsaved.load(Ordering::Acquire) {
        write_meta_locked(agent, &guard);
    }
}

fn write_meta_locked(agent: &Agent, _guard: &parking_lot::MutexGuard<'_, ()>) {
    // Before the state is read: a change after that is written once more.
    agent.meta_unsaved.store(false, Ordering::Release);
    let meta = {
        let st = agent.state.lock();
        if st.deleted {
            return;
        }
        st.meta()
    };
    if let Err(err) = write_json_atomic(&agent.dir.join("meta.json"), &meta) {
        tracing::warn!(agent = %agent.id, %err, "failed to persist agent state");
    }
}

fn load_agents(root: &Path) -> HashMap<String, Arc<Agent>> {
    let mut agents = HashMap::new();
    let Ok(entries) = std::fs::read_dir(root) else { return agents };
    for entry in entries.flatten() {
        let dir = entry.path();
        let meta = match read_json::<Meta>(&dir.join("meta.json")) {
            Ok(Some(meta)) => meta,
            Ok(None) => continue,
            Err(err) => {
                tracing::warn!(dir = %dir.display(), %err, "skipping unreadable agent");
                continue;
            }
        };
        let before = meta.summary.status;
        let mut state = State::from_meta(meta);
        state.outbox = outbox::load(&dir);
        state.drop_answered();
        // An agent that waits may have been stopped in order or not; its `ask` call is over.
        let rewrite = state.summary.status != before || before == coocoo_proto::AgentStatus::Waiting;
        let cut_off = state.life == Life::Crashed && state::cut_off(before);
        let agent = Arc::new(Agent::new(dir, state));
        if rewrite {
            // The previous daemon died with this agent's process: nothing finished its items.
            settle_after_crash(&agent, cut_off);
            write_meta(&agent);
        }
        agents.insert(agent.id.clone(), agent);
    }
    agents
}

/// Persist the items the dead process left streaming as finished and, when the crash cut off a
/// turn, say so in the timeline (startup, blocking).
fn settle_after_crash(agent: &Agent, cut_off: bool) {
    let mut tl = agent.timeline.lock();
    if let Err(err) = tl.settle_leftovers() {
        tracing::warn!(agent = %agent.id, %err, "cannot settle the timeline");
    }
    if cut_off {
        let seq = tl.alloc();
        let text = format!("{}. Send a message to resume the session.", state::CUT_OFF);
        let item = TimelineItem { seq, id: seq.to_string(), ts: now_ms(), kind: ItemKind::Error, text: Some(text), tool: None, partial: false, images: Vec::new(), from: Vec::new(), quiet: None };
        if let Err(err) = tl.upsert(&item) {
            tracing::warn!(agent = %agent.id, %err, "timeline write failed");
        }
    }
    tl.close();
}
