//! omp process lifecycle: spawn (with the browser overlay and host tools), the per-process
//! event thread, post-turn state refresh, and crash handling.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Instant;

use coocoo_proto::cgroup::Leaf;
use coocoo_proto::util::{now_ms, preview};
use coocoo_proto::{
    AgentRole, ApiError, ApiResult, CommandsEvent, DiffStat, FromAgent, ItemKind, Orchestrator, TimelineDelta, TimelineImage, TimelineItem, TodoPhase,
    TodoTask, UiRequest, events,
};
use omp_rpc::{
    Client, ClientOptions, Command, ContextUsage, Event, GetSessionStatsCommand, GetStateCommand, ImageContent, PromptAck, PromptStatus,
    SessionState, SessionStats, SetAskDialogCommand, SetSubagentSubscriptionCommand, SubagentSubscriptionLevel,
};
use serde::Serialize;
use serde_json::{Value, json};

use crate::Agents;
use crate::mapper::{Effect, Mapper, Sink};
use crate::transcript::{FoundImage, ImageScan};
use crate::secret::Redactor;
use crate::outbox::{self, Outgoing};
use crate::state::{Agent, Delivery, Life, PendingPrompt, Proc, State, Turn};
use crate::title::TitleFrom;

/// Session events the supervisor consumes; everything else (`agent_end` with the whole
/// transcript, turn markers) stays inside omp.
const EVENTS: &[&str] = &[
    "agent_start",
    "message_update",
    "message_end",
    "tool_execution_start",
    // For `wait` only, see `unread_frame`.
    "tool_execution_update",
    "tool_execution_end",
    "auto_compaction_start",
    "auto_compaction_end",
    "auto_retry_start",
    "auto_retry_end",
    "retry_fallback_applied",
    "model_changed",
    "thinking_level_changed",
    "notice",
    "queue_update",
    "todo_auto_clear",
    "irc_message",
];

/// Frames dropped before they are parsed: updates of other tools than `wait` repeat all output
/// so far several times a second (over 1 MB/s for a chatty command), and omp cannot filter by
/// tool. The names come first in the frame, before the arguments.
fn unread_frame(line: &[u8]) -> bool {
    line.starts_with(br#"{"type":"tool_execution_update""#) && {
        let head = &line[..line.len().min(1024)];
        let wait = br#""toolName":"wait""#;
        !head.windows(wait.len()).any(|w| w == wait)
    }
}

/// `set_event_filter` with `messageUpdates: "delta"`; the generated command lacks the field.
#[derive(Serialize)]
struct SetEventFilter {
    events: &'static [&'static str],
    #[serde(rename = "messageUpdates")]
    message_updates: &'static str,
}

impl Command for SetEventFilter {
    const NAME: &'static str = "set_event_filter";
    const TIMEOUT_MS: Option<u64> = None;
    type Output = Value;

    fn decode(data: Option<Value>) -> Result<Value, serde_json::Error> {
        Ok(data.unwrap_or(Value::Null))
    }
}

/// `prompt` with [`Delivery`]: the generated command's `StreamingBehavior` lacks `aside`.
#[derive(Serialize)]
pub(crate) struct Prompt {
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<ImageContent>>,
    #[serde(rename = "streamingBehavior")]
    pub delivery: Delivery,
}

impl Command for Prompt {
    const NAME: &'static str = "prompt";
    const TIMEOUT_MS: Option<u64> = None;
    type Output = PromptAck;

    fn decode(data: Option<Value>) -> Result<PromptAck, serde_json::Error> {
        serde_json::from_value(data.unwrap_or_else(|| json!({})))
    }
}

/// omp executable: explicit config, then `PATH`, then the usual install locations.
pub(crate) fn resolve_omp(configured: Option<&str>) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if let Some(path) = configured.filter(|p| !p.is_empty()) {
        return match (path.strip_prefix("~/"), &home) {
            (Some(rest), Some(home)) => home.join(rest),
            _ => PathBuf::from(path),
        };
    }
    let on_path = std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .map(|dir| dir.join("omp"));
    let fallbacks = home.iter().flat_map(|h| [h.join(".local/bin/omp"), h.join(".bun/bin/omp")]);
    on_path.chain(fallbacks).find(|p| is_executable(p)).unwrap_or_else(|| PathBuf::from("omp"))
}

/// Identity of the omp binary at a path: where it resolves to (an update may retarget a symlink),
/// its modification time and size. Two stamps differ after the binary was replaced. `None` when
/// the path cannot be read, which never equals a stamp.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct OmpStamp {
    path: PathBuf,
    modified: std::time::SystemTime,
    len: u64,
}

impl OmpStamp {
    pub(crate) fn of(omp: &Path) -> Option<Self> {
        let path = std::fs::canonicalize(omp).ok()?;
        let meta = path.metadata().ok()?;
        Some(Self { modified: meta.modified().ok()?, len: meta.len(), path })
    }
}

fn is_executable(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    {
        path.is_file()
    }
}

pub(crate) fn client_error(err: omp_rpc::Error) -> ApiError {
    match err {
        omp_rpc::Error::Command { error, .. } => ApiError::conflict(error),
        omp_rpc::Error::Closed => ApiError::unavailable("the agent process exited"),
        omp_rpc::Error::Timeout { command } => ApiError::unavailable(format!("omp did not answer `{command}` in time")),
        other => ApiError::internal(other),
    }
}

fn join_error(err: tokio::task::JoinError) -> ApiError {
    ApiError::internal(format!("background task failed: {err}"))
}

/// Run a blocking omp call off the async runtime.
pub(crate) async fn call<C>(client: Arc<Client>, command: C) -> ApiResult<C::Output>
where
    C: Command + Send + 'static,
    C::Output: Send + 'static,
{
    tokio::task::spawn_blocking(move || client.call(&command)).await.map_err(join_error)?.map_err(client_error)
}

/// Everything needed to start one omp process.
struct SpawnSpec {
    omp: PathBuf,
    dir: PathBuf,
    cwd: String,
    resume: Option<String>,
    model: Option<String>,
    thinking: Option<String>,
    extra_args: Vec<String>,
    cdp_url: String,
    agent_id: String,
    host_id: String,
    tools: Vec<omp_rpc::HostTool>,
    /// The project's secrets (and their shadow variables, [`crate::secret::SHADOW_PREFIX`]).
    env: Vec<(String, String)>,
    /// `--append-system-prompt`: Coocoo's rules, plus who else works in `cwd`.
    appendix: String,
}

struct Spawned {
    client: Client,
    /// The binary as it was right before the start; an update during the start leaves a stamp
    /// that no longer matches, so the process counts as running the old binary.
    stamp: Option<OmpStamp>,
    events: Receiver<Event>,
    state: Option<SessionState>,
    /// The recorded session file was gone, so a fresh session was started.
    lost_session: Option<String>,
    cgroup: Option<Leaf>,
}

const STDERR_LOG: &str = "omp-stderr.log";

/// Last non-empty lines of the process's stderr, for crash reports.
fn stderr_tail(dir: &Path) -> Option<String> {
    let mut file = std::fs::File::open(dir.join(STDERR_LOG)).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(2048))).ok()?;
    let mut buf = Vec::new();
    file.read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let lines: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let tail = lines[lines.len().saturating_sub(3)..].join(" | ");
    (!tail.is_empty()).then(|| preview(&tail, 600))
}

/// Write the extension that has the agent say why it waits. Without it agents work just as well,
/// so nothing about it stops one from starting.
fn wait_extension(spec: &SpawnSpec) -> Option<PathBuf> {
    // omp refuses to combine it with other kinds of extension flags.
    if spec.extra_args.iter().any(|arg| arg.starts_with("--trusted-extension")) {
        return None;
    }
    let path = spec.dir.join("wait-reason.js");
    match std::fs::write(&path, crate::wait::EXTENSION) {
        Ok(()) => Some(path),
        Err(err) => {
            tracing::warn!(agent = %spec.agent_id, %err, "cannot write {}", path.display());
            None
        }
    }
}

fn spawn_omp(spec: SpawnSpec) -> Result<Spawned, String> {
    if !Path::new(&spec.cwd).is_dir() {
        return Err(format!("the agent's directory {} no longer exists", spec.cwd));
    }
    std::fs::create_dir_all(&spec.dir).map_err(|e| format!("cannot create {}: {e}", spec.dir.display()))?;
    let overlay = spec.dir.join("omp-overlay.yml");
    // A JSON string is a valid YAML double-quoted scalar.
    let mut yaml = format!("browser:\n  cdpUrl: {}\n", serde_json::Value::String(spec.cdp_url.clone()));
    if !spec.env.is_empty() {
        // omp then replaces the values (collected from the env at startup) with placeholders in
        // everything it sends to the model.
        yaml.push_str("secrets:\n  enabled: true\n");
    }
    std::fs::write(&overlay, yaml).map_err(|e| format!("cannot write {}: {e}", overlay.display()))?;

    let stamp = OmpStamp::of(&spec.omp);
    let mut lost_session = None;
    let resume = spec.resume.as_ref().filter(|session| {
        let there = Path::new(session).is_file();
        if !there {
            lost_session = Some((*session).clone());
        }
        there
    });
    // Its own cgroup: under memory pressure oomd kills this agent and what it started, not the
    // daemon with every other agent.
    let cgroup = coocoo_proto::cgroup::leaf(&format!("agent-{}", spec.agent_id));
    let extension = wait_extension(&spec);
    let mut spawned = start_omp(&spec, &overlay, extension.as_deref(), resume, cgroup.as_ref())?;
    // An omp that ends at once may not know the flag (any more).
    if extension.is_some()
        && let Err(omp_rpc::Error::Closed | omp_rpc::Error::Io(_)) = &spawned
        && !matches!(&spawned, Err(omp_rpc::Error::Io(io)) if io.kind() == std::io::ErrorKind::NotFound)
    {
        let detail = stderr_tail(&spec.dir).unwrap_or_default();
        spawned = start_omp(&spec, &overlay, None, resume, cgroup.as_ref())?;
        if spawned.is_ok() {
            tracing::warn!(agent = %spec.agent_id, "omp starts only without Coocoo's extension, so `wait` has no reason: {detail}");
        }
    }
    let (client, events) = spawned.map_err(|err| {
        let detail = stderr_tail(&spec.dir).map(|t| format!(" ({t})")).unwrap_or_default();
        match err {
            omp_rpc::Error::Io(io) if io.kind() == std::io::ErrorKind::NotFound => {
                format!("omp not found at `{}`; install omp or set agents.ompPath", spec.omp.display())
            }
            other => format!("failed to start omp: {other}{detail}"),
        }
    })?;
    // Optional capabilities: older omp builds answer with an error, which is fine.
    for (what, result) in [
        ("set_ask_dialog", client.call(&SetAskDialogCommand { enabled: true }).map(drop)),
        (
            "set_subagent_subscription",
            client.call(&SetSubagentSubscriptionCommand { level: SubagentSubscriptionLevel::Progress }).map(drop),
        ),
        ("set_event_filter", client.call(&SetEventFilter { events: EVENTS, message_updates: "delta" }).map(drop)),
    ] {
        if let Err(err) = result {
            tracing::debug!(agent = %spec.agent_id, %err, "{what} unsupported");
        }
    }
    let state = client.call(&GetStateCommand {}).map_err(|e| tracing::debug!(%e, "get_state failed")).ok();
    Ok(Spawned { client, stamp, events, state, lost_session, cgroup })
}

/// Start the process and wait until it is ready.
fn start_omp(
    spec: &SpawnSpec,
    overlay: &Path,
    extension: Option<&Path>,
    resume: Option<&String>,
    cgroup: Option<&Leaf>,
) -> Result<Result<(Client, Receiver<Event>), omp_rpc::Error>, String> {
    let stderr = std::fs::File::create(spec.dir.join(STDERR_LOG)).map_err(|e| format!("cannot create stderr log: {e}"))?;
    let mut process = Process::new(&spec.omp);
    // `rpc-ui` (same wire protocol as `rpc`) additionally enables the tool UI context, so the
    // `ask` tool and tool dialogs reach the user as `extension_ui_request`s.
    process
        .args(["--mode", "rpc-ui", "--allow-home", "--cwd"])
        .arg(&spec.cwd)
        .arg("--config")
        .arg(overlay)
        .arg("--append-system-prompt")
        .arg(&spec.appendix)
        .current_dir(&spec.cwd)
        .env("COOCOO_AGENT_ID", &spec.agent_id)
        .env("COOCOO_HOST_ID", &spec.host_id)
        .stderr(stderr);
    for (name, value) in &spec.env {
        process.env(name, value);
    }
    if let Some(extension) = extension {
        process.arg("--extension").arg(extension);
    }
    if let Some(session) = resume {
        process.arg("--resume").arg(session);
    }
    if let Some(model) = &spec.model {
        process.arg("--model").arg(model);
    }
    if let Some(thinking) = &spec.thinking {
        process.arg("--thinking").arg(thinking);
    }
    process.args(&spec.extra_args);
    #[cfg(unix)]
    if let Some(leaf) = cgroup {
        // SAFETY: the hook only makes async-signal-safe syscalls.
        unsafe { std::os::unix::process::CommandExt::pre_exec(&mut process, leaf.joiner()) };
    }

    let options = ClientOptions { tools: spec.tools.clone(), skip_frame: Some(unread_frame), ..ClientOptions::default() };
    Ok(Client::spawn(process, options))
}

/// Fold `get_state` into the agent state. Returns the previous and the new model when it changed.
fn apply_session_state(st: &mut State, state: SessionState) -> Option<(String, String)> {
    let mut model_change = None;
    if let Some(model) = state.model {
        let model = format!("{}/{}", model.provider, model.id);
        if let Some(previous) = st.summary.model.as_ref().filter(|m| **m != model) {
            model_change = Some((previous.clone(), model.clone()));
        }
        st.summary.model = Some(model);
    }
    if let Some(level) = state.thinking_level {
        st.summary.thinking = Some(level.as_str().to_owned());
    }
    if let Some(file) = state.session_file {
        st.summary.session_file = Some(file);
    }
    if let Some(usage) = state.context_usage {
        apply_context(st, usage);
    }
    st.queued_steering = state.queued_messages.steering;
    st.queued_follow_up = state.queued_messages.follow_up;
    st.queued_live_steered = usize::try_from(state.queued_messages.live_steered).unwrap_or(0);
    st.todos = state
        .todo_phases
        .into_iter()
        .map(|phase| TodoPhase {
            name: phase.name,
            tasks: phase
                .tasks
                .into_iter()
                .map(|t| TodoTask { content: t.content, status: t.status.as_str().to_owned() })
                .collect(),
        })
        .collect();
    st.sync();
    model_change
}

fn apply_context(st: &mut State, usage: ContextUsage) {
    st.summary.context_percent = Some(usage.percent as f32);
    st.summary.context_tokens = u64::try_from(usage.tokens).ok();
    st.context_window = u64::try_from(usage.context_window).ok();
}

/// Fold `get_session_stats` in: the summary counts this session on top of the ones the agent
/// left for a fresh one.
fn apply_stats(st: &mut State, stats: SessionStats) {
    let (past_cost, past_tokens) = st.past_totals();
    st.summary.cost_usd = Some(past_cost + stats.cost);
    st.summary.tokens = u64::try_from(stats.tokens.total).ok().map(|tokens| past_tokens + tokens);
    if let Some(usage) = stats.context_usage {
        apply_context(st, usage);
    }
    if st.summary.session_file.is_none() {
        st.summary.session_file = stats.session_file;
    }
}

/// The daemon's CDP discovery URL for `profile` (`browser.cdpEndpoint`), handed to omp as
/// `browser.cdpUrl`.
async fn cdp_endpoint(orchestrator: &dyn Orchestrator, profile: &str) -> Result<String, String> {
    let fail = |e: &dyn std::fmt::Display| format!("cannot get the browser CDP endpoint for profile `{profile}`: {e}");
    let res = orchestrator
        .call(None, "browser.cdpEndpoint".into(), json!({ "profile": profile }))
        .await
        .map_err(|e| fail(&e.message))?;
    res["url"].as_str().map(str::to_owned).ok_or_else(|| fail(&"response has no `url`"))
}

impl Agents {
    /// The agent's client, spawning (or resuming) its process first when needed.
    pub(crate) async fn ensure_live(self: &Arc<Self>, agent: &Arc<Agent>) -> ApiResult<Arc<Client>> {
        let _lifecycle = agent.lifecycle.lock().await;
        {
            let st = agent.state.lock();
            if st.deleted {
                return Err(ApiError::not_found(format_args!("agent {}", agent.id)));
            }
            if let Some(proc) = &st.proc {
                return Ok(proc.client.clone());
            }
            if st.life == Life::Stopped {
                return Err(ApiError::conflict("the agent is archived"));
            }
        }
        self.spawn_locked(agent).await
    }

    /// Spawn the process. Caller holds `agent.lifecycle`.
    async fn spawn_locked(self: &Arc<Self>, agent: &Arc<Agent>) -> ApiResult<Arc<Client>> {
        let orchestrator = self.orch()?;
        let project_id = agent.state.lock().summary.project_id.clone();
        let secrets = self.spawn_secrets(project_id.as_deref());
        let profile = project_id.unwrap_or_else(|| "default".to_owned());
        let cdp_url = match cdp_endpoint(orchestrator.as_ref(), &profile).await {
            Ok(url) => url,
            Err(message) => return Err(self.spawn_failed(agent, message).await),
        };
        let summary = agent.summary();
        let coordinator = summary.role == Some(AgentRole::Coordinator);
        let mut appendix = crate::tools::system_appendix(!coordinator);
        let fleet = self.is_fleet_coordinator(&agent.id);
        let improver = self.improver_allowed(&agent.id);
        let knows_orders = coordinator && improver.is_none() && self.improver_orders();
        let tools = self.tools_of(agent).await?;
        for part in [
            coordinator.then(|| {
                let role = match improver {
                    Some(mode) => crate::improver::role_prompt(mode),
                    None if knows_orders => format!("{}\n{}", crate::coordinator::ROLE_APPENDIX, crate::improver::COORDINATOR_APPENDIX),
                    None => crate::coordinator::ROLE_APPENDIX.to_owned(),
                };
                format!("{role}\n- Name: {}", self.name_prompt(agent))
            }),
            fleet.then(|| crate::fleet::ROLE_APPENDIX.to_owned()),
            // Coordinators read it in their role.
            (!coordinator).then(|| crate::needs::SYSTEM_APPENDIX.to_owned()),
            (improver.is_none() && summary.project_id.is_some()).then(|| crate::feed::SYSTEM_APPENDIX.to_owned()),
            (improver.is_none() && summary.project_id.is_some()).then(|| crate::pages::SYSTEM_APPENDIX.to_owned()),
            self.forum_on(summary.project_id.as_deref()).then(|| crate::forum::SYSTEM_APPENDIX.to_owned()),
            improver.is_none().then(|| self.improver_rule()).flatten(),
            // As of this start: a resumed agent gets the current list, so notices queued while it
            // slept are covered.
            self.coworker_prompt(agent),
        ].into_iter().flatten() {
            appendix.push_str("\n\n");
            appendix.push_str(&part);
        }
        let spec = {
            let mut st = agent.state.lock();
            st.life = Life::Starting;
            st.summary.error = None;
            st.spawn_versions = secrets.versions;
            // This process gets every secret saved so far.
            st.secret_restart.clear();
            st.notices.clear();
            st.knows_orders = knows_orders;
            st.sync();
            SpawnSpec {
                omp: self.omp.clone(),
                dir: agent.dir.clone(),
                cwd: st.summary.cwd.clone(),
                resume: st.summary.session_file.clone(),
                model: st.summary.model.clone(),
                thinking: st.summary.thinking.clone(),
                extra_args: self.config.extra_args.clone(),
                cdp_url,
                agent_id: agent.id.clone(),
                host_id: self.host_id().to_owned(),
                tools,
                env: secrets.env,
                appendix,
            }
        };
        let resume = spec.resume.is_some();
        self.changed(agent);

        let spawned = tokio::task::spawn_blocking(move || spawn_omp(spec)).await.map_err(join_error)?;
        let spawned = match spawned {
            Ok(spawned) => spawned,
            Err(message) => return Err(self.spawn_failed(agent, message).await),
        };

        let client = Arc::new(spawned.client);
        self.name_fresh_session(agent, &client, resume).await;
        let (generation, waiting, model_change) = {
            let mut st = agent.state.lock();
            st.generation += 1;
            st.proc = Some(Proc { client: client.clone(), pid: client.pid().unwrap_or(0), redactor: secrets.redactor.clone(), stamp: spawned.stamp, _cgroup: spawned.cgroup });
            st.life = Life::Live;
            st.idle_since = Instant::now();
            if spawned.lost_session.is_some() {
                st.summary.session_file = None;
            }
            let model_change = spawned.state.map(|s| apply_session_state(&mut st, s)).unwrap_or_default();
            st.sync();
            (st.generation, st.outbox.due(), model_change)
        };
        let me = self.clone();
        let thread_agent = agent.clone();
        let events = spawned.events;
        let spawn_redactor = secrets.redactor;
        let started = std::thread::Builder::new()
            .name(format!("omp-{}", agent.id))
            .spawn(move || me.run_events(&thread_agent, generation, events, spawn_redactor));
        if let Err(err) = started {
            // Without its event thread the process is unusable; tear it down again.
            let (proc, _) = agent.state.lock().take_process(Life::Crashed);
            let _ = tokio::task::spawn_blocking(move || drop(proc)).await;
            return Err(ApiError::internal(format!("cannot start event thread: {err}")));
        }
        let resumed = resume && spawned.lost_session.is_none();
        if let Some(lost) = spawned.lost_session {
            self.push_item(agent, ItemKind::Notice, format!("Session file {lost} is gone; started a new session")).await;
        }
        if resumed {
            self.record_agent(agent, "agent.resume", |event| event);
        }
        if let Some((from, to)) = model_change {
            self.record_model_change(agent, Some(&from), &to, "respawn");
            self.push_item(agent, ItemKind::Notice, format!("Model: {to}")).await;
        }
        self.changed(agent);
        self.ensure_hibernator();

        if waiting {
            // Unless whoever started the process sends it, holding `agent.sending`.
            self.wake_waiting(agent, false);
        }
        Ok(client)
    }

    /// The tools `agent` has as of now.
    async fn tools_of(self: &Arc<Self>, agent: &Agent) -> ApiResult<Vec<omp_rpc::HostTool>> {
        let summary = agent.summary();
        // Told to the agent in the `kanban_done` description.
        let done_action =
            summary.project_id.as_deref().and_then(|pid| self.edit_board(pid, |b| Ok((b.done_action, false))).ok()).unwrap_or_default();
        // A coordinator and a persona's assistant get the tools to tidy up after other agents.
        let manages = self.manages(&summary).await;
        let offer = crate::tools::Offer {
            done_action,
            manages,
            titles: summary.role.is_none(),
            fleet: self.is_fleet_coordinator(&agent.id),
            improver: self.improver_allowed(&agent.id),
            forum: self.forum_on(summary.project_id.as_deref()),
        };
        Ok(crate::tools::host_tools(self, &agent.id, self.orch()?, offer))
    }

    /// Give `agent`'s running process, if it has one, the tools as of now.
    pub(crate) fn renew_tools(self: &Arc<Self>, agent: &Arc<Agent>) {
        let Some(client) = agent.client() else { return };
        let (me, agent) = (self.clone(), agent.clone());
        self.handle().spawn(async move {
            let result = match me.tools_of(&agent).await {
                Ok(tools) => tokio::task::spawn_blocking(move || client.set_custom_tools(tools)).await.map_err(join_error).and_then(|r| r.map_err(client_error)),
                Err(err) => Err(err),
            };
            if let Err(err) = result {
                tracing::warn!(agent = %agent.id, %err, "the agent keeps its old tools until it starts again");
            }
        });
    }

    /// Record a failed start: the agent shows as crashed with `message`.
    async fn spawn_failed(self: &Arc<Self>, agent: &Arc<Agent>, message: String) -> ApiError {
        tracing::warn!(agent = %agent.id, %message, "omp failed to start");
        {
            let mut st = agent.state.lock();
            st.take_process(Life::Crashed);
            st.summary.error = Some(message.clone());
            // Nobody may be there: it was a schedule, or an answer that woke it.
            st.summary.unread = true;
            st.sync();
        }
        self.run_ended(agent);
        self.report_turn_end(agent, None);
        self.push_item(agent, ItemKind::Error, message.clone()).await;
        self.changed(agent);
        ApiError::unavailable(message)
    }

    /// Send one prompt whose `outstanding` slot was already reserved (`State::begin_prompt`).
    ///
    /// A slash command omp runs itself (`/context`) never reaches the transcript as a user
    /// message, so it is echoed here; its seq is reserved before sending so the echo sorts before
    /// the `command_output` that arrives ahead of the response.
    ///
    /// The first prompt of a fresh session carries the handoff note in front
    /// ([`crate::handoff`]), and any prompt what mentions the agent in the Forum and
    /// what became of entries in “Needs you” ([`State::settled`]); all of it stays for
    /// the next prompt when this one does not reach the agent.
    ///
    /// `entry`: its place in the outbox ([`crate::outbox`]), which then follows it; one that was
    /// sent before goes out as it did then.
    pub(crate) async fn send_prompt(&self, agent: &Arc<Agent>, client: Arc<Client>, prompt: PendingPrompt, entry: Option<&Outgoing>) -> ApiResult<()> {
        let slash = prompt.message.trim_start().starts_with('/').then(|| (agent.timeline.lock().alloc(), prompt.message.trim().to_owned()));
        let earlier = entry.and_then(|entry| entry.sent.as_ref()).map(|sent| sent.text.clone());
        let repeated = earlier.is_some();
        let message = match earlier {
            Some(text) => Ok(text),
            None => self.shorten_long_message(agent, prompt.message).await,
        };
        let message = match message {
            Ok(message) => message,
            Err(err) => {
                agent.state.lock().cancel_prompt();
                self.changed(agent);
                return Err(err);
            }
        };
        let (note, mentions, settled, renamed, open) = if slash.is_none() && !repeated {
            let mut st = agent.state.lock();
            let renamed = std::mem::take(&mut st.renamed).then(|| st.summary.title.clone());
            (st.handoff.take(), std::mem::take(&mut st.mentions), std::mem::take(&mut st.settled), renamed, st.still_open())
        } else {
            (None, Vec::new(), Vec::new(), None, None)
        };
        let message = match &open {
            Some(open) => crate::kept::wrap(open, &message),
            None => message,
        };
        let message = match &renamed {
            Some(title) => crate::own_name::wrap(title, &message),
            None => message,
        };
        let message = if settled.is_empty() { message } else { crate::needs::wrap(&settled, &message) };
        let message = if mentions.is_empty() { message } else { crate::forum::wrap(&mentions, &message) };
        let message = match &note {
            Some(note) => crate::handoff::wrap(note, &message),
            None => message,
        };
        let request = client.next_id();
        if let Some(entry) = entry {
            // Written down first: omp may start on it before it answers, and the daemon may die.
            {
                let mut st = agent.state.lock();
                let opening = !st.streaming;
                st.outbox.launch(&entry.id, &message, &request, opening);
            }
            let persisted = agent.clone();
            let _ = tokio::task::spawn_blocking(move || outbox::save(&persisted)).await;
        }
        let command = Prompt { message, images: prompt.images, delivery: prompt.delivery };
        let sent = tokio::task::spawn_blocking(move || client.call_as(&request, &command)).await.map_err(join_error);
        let result = match sent {
            // omp has it and is slow to say so; the outbox learns what becomes of it.
            Ok(Err(omp_rpc::Error::Timeout { .. })) if entry.is_some() && slash.is_none() => {
                tracing::warn!(agent = %agent.id, "omp has not acknowledged a prompt in time");
                Ok(PromptAck { agent_invoked: None })
            }
            Ok(sent) => sent.map_err(client_error),
            Err(err) => Err(err),
        };
        if matches!(&result, Ok(ack) if ack.agent_invoked != Some(false)) {
            if !mentions.is_empty() {
                let told = format!("With this message the agent learned of its mentions in the Forum:\n{}", mentions.join("\n"));
                self.push_item(agent, ItemKind::Notice, told).await;
            }
            if !settled.is_empty() {
                let told = format!("With this message the agent learned what became of entries in “Needs you”:\n{}", settled.join("\n"));
                self.push_item(agent, ItemKind::Notice, told).await;
            }
        } else {
            let mut st = agent.state.lock();
            if let Some(note) = note {
                st.handoff.get_or_insert(note);
            }
            st.mentions.splice(0..0, mentions);
            st.settled.splice(0..0, settled);
            st.renamed |= renamed.is_some();
        }
        match &result {
            Ok(ack) if ack.agent_invoked == Some(false) => {
                {
                    let mut st = agent.state.lock();
                    st.cancel_prompt();
                    if let Some(entry) = entry {
                        st.outbox.take(&entry.id);
                    }
                }
                if entry.is_some() {
                    let persisted = agent.clone();
                    let _ = tokio::task::spawn_blocking(move || outbox::save(&persisted)).await;
                }
                if let Some((seq, text)) = slash {
                    let item = TimelineItem {
                        seq,
                        id: seq.to_string(),
                        ts: now_ms(),
                        kind: ItemKind::User,
                        text: Some(text),
                        tool: None,
                        partial: false,
                        images: Vec::new(),
                        from: Vec::new(),
                        quiet: None,
                    };
                    if let Err(err) = agent.timeline.lock().upsert(&item) {
                        tracing::warn!(agent = %agent.id, %err, "timeline write failed");
                    }
                    self.emit_item(&agent.id, item);
                }
            }
            Ok(_) => {}
            Err(_) => agent.state.lock().cancel_prompt(),
        }
        self.changed(agent);
        result.map(drop)
    }

    /// Body of the per-process event thread: map frames until the process is gone.
    /// `spawn_redactor` covers the secrets the process started with (also once they are
    /// deleted or replaced, as its env still has them).
    fn run_events(self: Arc<Self>, agent: &Arc<Agent>, generation: u64, events: Receiver<Event>, spawn_redactor: Arc<Redactor>) {
        let mut mapper = Mapper::new();
        let secrets = SinkSecrets { project_id: agent.summary().project_id, spawn: spawn_redactor, cached: None, held: None };
        let mut sink = LiveSink { agents: &self, agent, generation, unsaved: Vec::new(), secrets, subagent_images: SubagentImages::default(), from: Vec::new() };
        loop {
            let event = match mapper.deadline() {
                Some(deadline) => match events.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
                    Ok(event) => event,
                    Err(RecvTimeoutError::Timeout) => {
                        mapper.flush(&mut sink);
                        continue;
                    }
                    Err(RecvTimeoutError::Disconnected) => break,
                },
                None => match events.recv() {
                    Ok(event) => event,
                    Err(_) => break,
                },
            };
            match event {
                Event::Notification(notification) => mapper.handle(notification, &mut sink),
                Event::Undecodable { raw, error } => {
                    let kind = raw.get("type").and_then(Value::as_str).unwrap_or("?").to_owned();
                    tracing::debug!(agent = %agent.id, kind, error, "undecodable omp frame");
                }
                Event::UnmatchedResponse(_) => {}
            }
        }
        mapper.finish(&mut sink);
        agent.timeline.lock().close();
        self.on_process_exit(agent, generation);
    }

    /// The event stream ended. Unless the process was stopped on purpose, it crashed.
    fn on_process_exit(&self, agent: &Arc<Agent>, generation: u64) {
        let detail = stderr_tail(&agent.dir);
        let message = match &detail {
            Some(detail) => format!("omp exited unexpectedly: {detail}"),
            None => "omp exited unexpectedly".to_owned(),
        };
        let (proc, requests, waiting, cut) = {
            let mut st = agent.state.lock();
            if st.generation != generation || st.deleted {
                return;
            }
            if st.summary.paused.is_some() {
                // The next process goes on once the limit is over, as after hibernation.
                let (proc, requests) = st.take_process(Life::Hibernated);
                drop(st);
                tracing::warn!(agent = %agent.id, %message, "process of a paused agent ended");
                drop(proc);
                self.requests_dropped(agent, &requests);
                return self.changed(agent);
            }
            let taken = st.take_process(Life::Crashed);
            st.summary.error = Some(message.clone());
            st.summary.unread = true;
            st.summary.last_activity_at = now_ms();
            st.sync();
            let waiting = st.outbox.due();
            // The next process gets only what this one had not read.
            let cut = if waiting && !self.draining.load(Ordering::Acquire) { st.turn_ended(&agent.id, None) } else { None };
            (taken.0, taken.1, waiting, cut)
        };
        tracing::warn!(agent = %agent.id, %message, "agent process crashed");
        // Reaps the process group; this is a plain thread, so blocking is fine.
        drop(proc);
        self.record_agent(agent, "agent.crash", |event| event);
        self.requests_dropped(agent, &requests);
        let next = if waiting { "Starting it again for what it had not read yet." } else { "Send a message to resume the session." };
        self.push_item_blocking(agent, ItemKind::Error, format!("{message}. {next}"));
        self.changed(agent);
        if waiting {
            if let Some(mut cut) = cut {
                cut.last = false;
                self.hand_in(agent, &cut);
            }
            // The rest is reported there if nothing is left to send.
            self.wake_waiting(agent, true);
            return;
        }
        self.run_ended(agent);
        self.report_turn_end(agent, None);
    }

    /// Re-read session state after a turn (or a todo/model change). Coalesced per agent.
    pub(crate) fn schedule_refresh(&self, agent: &Arc<Agent>, full: bool) {
        agent.refresh_pending.fetch_or(if full { REFRESH_FULL } else { REFRESH_STATE }, Ordering::AcqRel);
        if agent.refresh_running.swap(true, Ordering::AcqRel) {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        let agent = agent.clone();
        self.handle().spawn(async move {
            loop {
                let bits = agent.refresh_pending.swap(0, Ordering::AcqRel);
                if bits == 0 {
                    agent.refresh_running.store(false, Ordering::Release);
                    if agent.refresh_pending.load(Ordering::Acquire) != 0
                        && !agent.refresh_running.swap(true, Ordering::AcqRel)
                    {
                        continue;
                    }
                    return;
                }
                me.refresh(&agent, bits & REFRESH_FULL == REFRESH_FULL).await;
            }
        });
    }

    pub(crate) async fn refresh(&self, agent: &Arc<Agent>, full: bool) {
        if let Some(client) = agent.client() {
            let snapshot = tokio::task::spawn_blocking(move || {
                (client.call(&GetStateCommand {}).ok(), client.call(&GetSessionStatsCommand {}).ok())
            })
            .await;
            if let Ok((state, stats)) = snapshot {
                let (model_change, fallback) = {
                    let mut st = agent.state.lock();
                    if !st.is_live() {
                        return;
                    }
                    let change = state.and_then(|s| apply_session_state(&mut st, s));
                    if change.is_some() {
                        // Chosen in omp: that one is no stand-in.
                        st.summary.stand_in = None;
                    }
                    let fallback = change.is_some() && std::mem::take(&mut st.fallback_pending);
                    if let Some(stats) = stats {
                        apply_stats(&mut st, stats);
                    }
                    st.summary.fresh_after = self.fresh_after(&st);
                    st.sync();
                    (change, fallback)
                };
                if let Some((from, to)) = model_change {
                    self.record_model_change(agent, Some(&from), &to, if fallback { "fallback" } else { "switch" });
                    self.push_item(agent, ItemKind::Notice, format!("Model: {to}")).await;
                }
                self.changed(agent);
            }
        }
        if !full {
            return;
        }
        let Ok(orchestrator) = self.orch() else { return };
        let (cwd, base, project_id) = {
            let st = agent.state.lock();
            (st.summary.cwd.clone(), st.summary.worktree.as_ref().map(|w| w.base.clone()), st.summary.project_id.clone())
        };
        let mut params = json!({ "cwd": cwd });
        if let Some(base) = base {
            params["base"] = Value::String(base);
        }
        match orchestrator.call(None, "git.diffStat".to_owned(), params).await {
            Ok(value) => {
                if let Ok(diff) = serde_json::from_value::<DiffStat>(value) {
                    agent.state.lock().summary.diff = Some(diff);
                    self.changed(agent);
                }
            }
            Err(err) => tracing::debug!(agent = %agent.id, %err, "diff stat unavailable"),
        }
        if let Some(project_id) = project_id
            && let Err(err) = orchestrator.call(None, "projects.refresh".to_owned(), json!({ "id": project_id })).await
        {
            tracing::debug!(agent = %agent.id, %err, "project refresh failed");
        }
    }
}

pub(crate) const REFRESH_STATE: u8 = 1;
pub(crate) const REFRESH_FULL: u8 = 3;

/// Applies mapper output to a live agent (on its event thread).
struct LiveSink<'a> {
    agents: &'a Agents,
    agent: &'a Arc<Agent>,
    generation: u64,
    /// Images whose `SaveImage` failed; their item is upserted without them.
    unsaved: Vec<String>,
    secrets: SinkSecrets,
    subagent_images: SubagentImages,
    /// The agents that wrote the message just read, for its item, which comes next.
    from: Vec<FromAgent>,
}

/// The images subagents' tool calls returned, shown on the tool item that started them. omp
/// sends no subagent tool results at the `progress` subscription level, so each update of such
/// an item reads what the subagents' session files gained since the last one.
#[derive(Default)]
struct SubagentImages {
    /// Session file → scan state.
    scans: HashMap<String, ImageScan>,
    /// Tool item id → its subagents' images so far, stored as `<seq>-s<n>.<ext>`.
    found: HashMap<String, Vec<TimelineImage>>,
}

impl SubagentImages {
    /// Appends the images `item`'s subagents returned so far to its own.
    fn attach(&mut self, agent: &Agent, item: &mut TimelineItem) {
        let Some(tool) = &item.tool else { return };
        for sub in &tool.subagents {
            let Some(file) = &sub.session_file else { continue };
            let scan = self.scans.entry(file.clone()).or_default();
            let found = match scan.scan(Path::new(file)) {
                Ok(found) => found,
                Err(err) => {
                    tracing::debug!(agent = %agent.id, file, %err, "subagent session unreadable");
                    continue;
                }
            };
            if found.is_empty() {
                continue;
            }
            let list = self.found.entry(item.id.clone()).or_default();
            let dir = agent.dir.join(crate::image::DIR);
            for FoundImage { tool_call, title, image: (mime, ext, bytes) } in found {
                let name = format!("{}-s{}.{ext}", item.seq, list.len());
                if let Err(err) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(&name), &bytes)) {
                    tracing::warn!(agent = %agent.id, image = %name, %err, "image write failed");
                    continue;
                }
                let (width, height) = crate::image::dimensions(&bytes).unzip();
                list.push(TimelineImage {
                    name,
                    mime,
                    size: bytes.len() as u64,
                    width,
                    height,
                    subagent: Some(sub.id.clone()),
                    tool_call: Some(tool_call),
                    title: Some(title),
                });
            }
        }
        if let Some(list) = self.found.get(&item.id) {
            item.images.extend(list.iter().cloned());
        }
    }
}

/// Keeps secret values out of what the event thread stores and sends ([`crate::secret`]).
struct SinkSecrets {
    project_id: Option<String>,
    /// The secrets the process started with.
    spawn: Arc<Redactor>,
    /// The project's redactor seen last, and its union with `spawn`.
    cached: Option<(Arc<Redactor>, Arc<Redactor>)>,
    /// Streaming text held back as it may be the start of a value: `(item id, text)`.
    held: Option<(String, String)>,
}

impl SinkSecrets {
    /// The project's current secrets plus those the process started with.
    fn redactor(&mut self, agents: &Agents) -> Arc<Redactor> {
        let current = agents.project_redactor(self.project_id.as_deref());
        if let Some((seen, merged)) = &self.cached
            && Arc::ptr_eq(seen, &current)
        {
            return merged.clone();
        }
        let merged = match (current.is_empty(), self.spawn.is_empty()) {
            (_, true) => current.clone(),
            (true, false) => self.spawn.clone(),
            (false, false) => Arc::new(Redactor::merged(&current, &self.spawn)),
        };
        self.cached = Some((current, merged.clone()));
        merged
    }
}

impl LiveSink<'_> {
    /// Mutate state only while this thread's process is still the agent's current one; frames
    /// still queued from a stopped process must not leak into its successor.
    fn update(&self, f: impl FnOnce(&mut State) -> bool) -> bool {
        let mut st = self.agent.state.lock();
        if st.generation != self.generation {
            return false;
        }
        f(&mut st)
    }

    /// Mirror a wait call into the agent's summary.
    fn sync_wait(&self, item: &TimelineItem) {
        if item.tool.as_ref().is_some_and(|t| t.wait.is_some()) && self.update(|st| st.set_wait(&item.id, crate::wait::brief(item))) {
            self.agents.changed(self.agent);
        }
    }

    /// The turn, or a part of it, ended: at a limit whose end is known the agent pauses. `failed`:
    /// with an error, which `error` says if omp's own did not.
    fn pause_at_limit(&self, failed: bool, error: Option<&str>) {
        let mut known = None;
        if !failed || !self.update(|st| {
            known = st.limit.take();
            true
        }) {
            return;
        }
        match known.or_else(|| self.agents.limit_in(error?)) {
            Some(until) => {
                self.agents.limit_hit(self.agent, until);
            }
            // Something else went wrong: that is no pause any more.
            None if error.is_some() => {
                self.update(|st| st.summary.paused.take().is_some());
            }
            None => {}
        }
    }

    /// The turn, or a part of it, ended, `failed` or not: what to say of the error when the model
    /// refused to answer, else `error`.
    fn refused(&self, failed: bool, error: Option<String>) -> Option<String> {
        let mut seen = None;
        if !failed || !self.update(|st| {
            seen = st.refusal.take();
            if seen.is_none() && error.is_some() && st.summary.paused.is_none() {
                // The model that took over failed in another way.
                st.refusal_over();
            }
            true
        }) {
            return error;
        }
        match seen {
            Some(seen) => Some(self.agents.refused(self.agent, seen)),
            None => error,
        }
    }

    /// The turn is over: what is due then. A paused one is not, nor is a refused one.
    fn turn_over(&self, due: Option<crate::report::Ended>) {
        let (agents, agent) = (self.agents, self.agent);
        agents.schedule_refresh(agent, true);
        let (paused, refused) = {
            let st = agent.state.lock();
            (st.summary.paused.is_some(), st.summary.refused.is_some())
        };
        if refused && !paused {
            agents.wake_late_runs();
            agents.refusal_stands(agent);
        } else if !paused {
            agents.run_ended(agent);
            agents.round_ended(agent);
            agents.report_turn_over(agent, due);
            agents.restart_for_secrets_when_idle(agent);
            agents.wake_late_runs();
        }
    }

    fn turn_ended(&self, turn: Turn) {
        self.agents.record_agent(self.agent, "turn.end", |event| {
            event.ms(now_ms() - turn.started_at).meta("stop", turn.stop.as_str()).meta("tools", turn.tools)
        });
    }
}

impl Sink for LiveSink<'_> {
    fn seq(&mut self) -> u64 {
        self.agent.timeline.lock().alloc()
    }

    fn effect(&mut self, effect: Effect) {
        let (agents, agent) = (self.agents, self.agent);
        match effect {
            Effect::SaveImage { name, bytes } => {
                let dir = agent.dir.join(crate::image::DIR);
                if let Err(err) = std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(dir.join(&name), bytes)) {
                    tracing::warn!(agent = %agent.id, image = %name, %err, "image write failed");
                    self.unsaved.push(name);
                }
            }
            Effect::Upsert(mut item) => {
                self.subagent_images.attach(agent, &mut item);
                if !self.unsaved.is_empty() {
                    item.images.retain(|image| !self.unsaved.contains(&image.name));
                    self.unsaved.clear();
                }
                if item.kind == ItemKind::User {
                    item.from = std::mem::take(&mut self.from);
                }
                // The item carries the whole text; anything held back from its stream is in it.
                if self.secrets.held.as_ref().is_some_and(|(id, _)| *id == item.id) {
                    self.secrets.held = None;
                }
                crate::wait::name_agents(&mut item, agents.host_id(), |id| agents.summary(id).map(|s| s.title));
                self.secrets.redactor(agents).redact_item(&mut item);
                self.sync_wait(&item);
                if let Err(err) = agent.timeline.lock().upsert(&item) {
                    tracing::warn!(agent = %agent.id, %err, "timeline write failed");
                }
                match item.kind {
                    ItemKind::User => {
                        self.update(|st| {
                            if let Some(stretch) = &mut st.stretch {
                                stretch.from.get_or_insert((item.seq, item.ts));
                            }
                            false
                        });
                        if let Some(text) = &item.text {
                            agents.improver_got(&agent.id, text);
                        }
                    }
                    ItemKind::Error => {
                        self.update(|st| {
                            st.stretch = None;
                            false
                        });
                    }
                    _ => {}
                }
                agents.emit_item(&agent.id, item);
            }
            Effect::Progress(mut item) => {
                self.subagent_images.attach(agent, &mut item);
                self.secrets.redactor(agents).redact_item(&mut item);
                self.sync_wait(&item);
                agent.timeline.lock().overlay(item.clone());
                agents.emit_item(&agent.id, item);
            }
            Effect::Delta { item_id, mut text } => {
                let redactor = self.secrets.redactor(agents);
                if !redactor.is_empty() || self.secrets.held.is_some() {
                    match self.secrets.held.take() {
                        Some((id, held)) if id == item_id => text.insert_str(0, &held),
                        Some((id, held)) => {
                            let held = redactor.redact(&held).unwrap_or(held);
                            agent.timeline.lock().append_text(&id, &held);
                            agents.emitter.emit(events::AGENT_DELTA, &TimelineDelta { agent_id: agent.id.clone(), item_id: id, text: held });
                        }
                        None => {}
                    }
                    // A value split across chunks must not go out half by half.
                    let rest = text.split_off(text.len() - redactor.held_len(&text));
                    if !rest.is_empty() {
                        self.secrets.held = Some((item_id.clone(), rest));
                    }
                    redactor.redact_string(&mut text);
                    if text.is_empty() {
                        return;
                    }
                }
                agent.timeline.lock().append_text(&item_id, &text);
                agents.emitter.emit(events::AGENT_DELTA, &TimelineDelta { agent_id: agent.id.clone(), item_id, text });
            }
            Effect::AgentStart => {
                let mut started = false;
                if self.update(|st| {
                    started = st.on_agent_start();
                    st.run_since = agents.quota.now();
                    st.outbox.turn_began();
                    true
                }) {
                    agents.wake_if_due(agent);
                    if started {
                        agents.record_agent(agent, "turn.start", |event| event);
                    }
                    agents.changed(agent);
                    agents.deliver_notices(agent);
                }
            }
            Effect::Read(text) => {
                // Read after an answer, in a turn that goes on: that answer belongs to the
                // messages before this one, and nothing else reports it.
                let mut client = None;
                self.update(|st| {
                    client = st.proc.as_ref().filter(|_| st.answered.is_some() && !st.working.is_empty()).map(|p| p.client.clone());
                    false
                });
                let background = client.is_some_and(|c| c.call(&GetStateCommand {}).is_ok_and(|s| s.has_pending_async_work));
                let (mut ours, mut ended, mut quiet, mut from) = (false, None, None, Vec::new());
                self.update(|st| {
                    ended = st.answer_ended(&agent.id, background);
                    quiet = st.quiet_answer.take();
                    if let Some(seen) = st.outbox.seen(&text) {
                        ours = seen.sure;
                        from = seen.from;
                        st.has_read(seen.watch, seen.goes_on, seen.topic, seen.reports);
                    }
                    true
                });
                self.from = from;
                agents.note_quiet(agent, quiet);
                if let Some(ended) = ended {
                    agents.hand_in(agent, &ended);
                }
                if ours {
                    outbox::save(agent);
                    // It may have opened its turn inside a run that was going on.
                    agents.wake_if_due(agent);
                }
            }
            Effect::PromptResult { request, status, settled, error } => {
                self.pause_at_limit(status == PromptStatus::Error, error.as_deref());
                let error = self.refused(status == PromptStatus::Error, error);
                // Dropped by omp and sent again: that is no outcome of the turn.
                let again = self.update(|_| true) && agents.prompt_over(agent, request.as_deref(), Some(status), settled, error.as_deref());
                let status = if again { PromptStatus::Completed } else { status };
                let (mut started, mut finished, mut ended, mut due, mut quiet) = (false, false, None, None, None);
                if self.update(|st| {
                    // A prompt that failed before the agent started opens (and ends) its turn here.
                    started = st.turn.is_none();
                    finished = st.on_prompt_result(status, settled, error);
                    ended = if finished { st.turn.take() } else { None };
                    due = agents.turn_over(agent, st, finished, ended.as_ref());
                    quiet = st.quiet_answer.take();
                    true
                }) {
                    if started {
                        agents.record_agent(agent, "turn.start", |event| event);
                    }
                    if let Some(turn) = ended {
                        self.turn_ended(turn);
                    }
                    agents.note_quiet(agent, quiet);
                    if finished {
                        self.turn_over(due);
                    }
                    agents.changed(agent);
                }
            }
            Effect::Settled => {
                // A run its own job began has no prompt whose result would say so.
                self.pause_at_limit(true, None);
                self.refused(true, None);
                if self.update(|_| true) {
                    agents.prompt_over(agent, None, None, true, None);
                }
                let (mut finished, mut ended, mut due, mut quiet) = (false, None, None, None);
                if self.update(|st| {
                    finished = st.on_settled();
                    ended = if finished { st.turn.take() } else { None };
                    due = agents.turn_over(agent, st, finished, ended.as_ref());
                    quiet = st.quiet_answer.take();
                    true
                }) {
                    if let Some(turn) = ended {
                        self.turn_ended(turn);
                    }
                    agents.note_quiet(agent, quiet);
                    if finished {
                        self.turn_over(due);
                    }
                    agents.changed(agent);
                }
            }
            Effect::Request { id, method, mut payload } => {
                self.secrets.redactor(agents).redact_value(&mut payload);
                let questions = payload.get("questions").and_then(Value::as_array).map_or(1, Vec::len);
                let request = UiRequest { id, agent_id: agent.id.clone(), method, payload, created_at: now_ms(), relay: None };
                let added = self.update(|st| {
                    st.add_request(request.clone());
                    true
                });
                if added {
                    agents.emitter.emit(events::AGENT_REQUEST, &request);
                    agents.record_agent(agent, "request.ask", |event| {
                        event.meta("method", request.method.as_str()).meta("questions", questions)
                    });
                    agents.changed(agent);
                    agents.request_opened(agent, &request);
                }
            }
            Effect::Resolve { id } => {
                let mut resolved = None;
                if self.update(|st| {
                    resolved = st.resolve_request(&id);
                    resolved.is_some()
                }) {
                    agents.emit_resolved(&agent.id, &id);
                    if let Some(request) = &resolved {
                        agents.request_closed(agent, request, crate::relay::End::Withdrawn);
                    }
                    agents.changed(agent);
                }
            }
            Effect::SubagentStarted(id) => {
                if self.update(|st| {
                    let added = st.subagents.insert(id);
                    st.sync();
                    added
                }) {
                    agents.changed(agent);
                }
            }
            Effect::SubagentEnded(id) => {
                if self.update(|st| {
                    let removed = st.subagents.remove(&id);
                    st.sync();
                    removed
                }) {
                    agents.changed(agent);
                    agents.restart_for_secrets_when_idle(agent);
                }
            }
            Effect::Queue { steering, follow_up, live_steered } => {
                if self.update(|st| {
                    st.queued_steering = steering;
                    st.queued_follow_up = follow_up;
                    st.queued_live_steered = live_steered;
                    true
                }) {
                    agents.changed(agent);
                }
            }
            Effect::Thinking(level) => {
                if self.update(|st| {
                    let changed = st.summary.thinking.as_deref() != Some(level.as_str());
                    st.summary.thinking = Some(level);
                    changed
                }) {
                    agents.changed(agent);
                }
            }
            Effect::Output(mut text) => {
                self.secrets.redactor(agents).redact_string(&mut text);
                if self.update(|st| {
                    st.summary.preview = Some(preview(&text, 240));
                    if crate::report::asks(&text) {
                        st.stretch = None;
                    }
                    st.last_output = Some(text);
                    st.silent = false;
                    true
                }) {
                    agents.changed(agent);
                }
            }
            Effect::Answer(answer) => {
                let limit = match &answer {
                    Some((PromptStatus::Error, Some(error))) => agents.limit_in(error),
                    _ => None,
                };
                self.update(|st| {
                    st.limit = limit;
                    // At a limit nothing was answered.
                    st.answered = answer.filter(|_| limit.is_none());
                    false
                });
            }
            Effect::Refused(refused) => {
                self.update(|st| {
                    st.refusal = Some(refused);
                    false
                });
            }
            Effect::Responded => {
                let mut over = false;
                if self.update(|st| {
                    over = st.refusal_over();
                    true
                }) {
                    if over {
                        agents.changed(agent);
                        agents.wake_if_due(agent);
                        agents.deliver_notices(agent);
                    }
                    agents.model_answered(agent);
                }
            }
            Effect::Refresh => agents.schedule_refresh(agent, false),
            Effect::TodosCleared => {
                if self.update(|st| {
                    st.todos.clear();
                    st.sync();
                    true
                }) {
                    agents.changed(agent);
                }
            }
            Effect::Title(title) => {
                if self.update(|st| {
                    // A fresh session of the same chat does not rename the agent.
                    let changed = st.past_sessions.is_empty() && st.summary.title != title;
                    if changed {
                        st.summary.title = title;
                        st.title_from = Some(TitleFrom::Given);
                    }
                    changed
                }) {
                    agents.changed(agent);
                }
            }
            Effect::Commands(commands) => {
                if self.update(|st| {
                    st.commands = Some(commands.clone());
                    true
                }) {
                    agents.emitter.emit(events::AGENT_COMMANDS, &CommandsEvent { agent_id: agent.id.clone(), commands });
                    agents.changed(agent);
                }
            }
            Effect::ToolStarted => {
                self.update(|st| {
                    if let Some(turn) = st.turn.as_mut() {
                        turn.tools += 1;
                    }
                    false
                });
            }
            Effect::RetryStart { attempt } => {
                if self.update(|st| {
                    (st.answered, st.limit, st.refusal) = (None, None, None);
                    true
                }) {
                    agents.record_agent(agent, "retry.start", |event| event.meta("attempt", attempt));
                }
            }
            Effect::RetryEnd { ok, error } => {
                let limit = error.filter(|_| !ok).and_then(|error| agents.limit_in(&error));
                if self.update(|st| {
                    // More exact than the failed request: another login may be free earlier.
                    st.limit = limit;
                    true
                }) {
                    agents.record_agent(agent, "retry.end", |event| event.meta("ok", ok));
                }
            }
            Effect::Compaction { ok } => {
                if self.update(|_| true) {
                    agents.record_agent(agent, "compaction", |event| event.meta("ok", ok));
                }
            }
            Effect::ModelFallback => {
                self.update(|st| {
                    st.fallback_pending = true;
                    false
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An omp that ends at once when it is given an extension, and otherwise answers everything.
    #[cfg(unix)]
    #[test]
    fn an_omp_that_refuses_the_extension_starts_without_it() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("coocoo-spawn-{}", coocoo_proto::util::new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let omp = root.join("omp");
        let script = format!(
            r#"#!/bin/sh
echo "$*" >> "{}"
case "$*" in *--extension*) echo "unknown flag: --extension" >&2; exit 2;; esac
echo '{{"type":"ready"}}'
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  echo '{{"type":"response","command":"x","success":true,"id":"'"$id"'"}}'
done
"#,
            root.join("starts").display()
        );
        std::fs::write(&omp, script).unwrap();
        std::fs::set_permissions(&omp, std::fs::Permissions::from_mode(0o755)).unwrap();
        let spec = SpawnSpec {
            omp,
            dir: root.join("agent"),
            cwd: root.to_string_lossy().into_owned(),
            resume: None,
            model: None,
            thinking: None,
            extra_args: Vec::new(),
            cdp_url: String::new(),
            agent_id: "a".into(),
            host_id: "h".into(),
            tools: Vec::new(),
            env: Vec::new(),
            appendix: String::new(),
        };
        let spawned = spawn_omp(spec).map_err(|e| panic!("{e}")).unwrap();
        let starts = std::fs::read_to_string(root.join("starts")).unwrap();
        let with: Vec<bool> = starts.lines().filter(|l| l.contains("--mode")).map(|l| l.contains("--extension")).collect();
        assert_eq!(with, [true, false]);
        drop(spawned);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn only_waits_pass_among_tool_updates() {
        let update = |tool: &str| format!(r#"{{"type":"tool_execution_update","toolCallId":"c1","toolName":"{tool}","args":{{"command":"echo '\"toolName\":\"wait\"'"}}}}"#);
        assert!(unread_frame(update("bash").as_bytes()));
        assert!(!unread_frame(update("wait").as_bytes()));
        assert!(!unread_frame(br#"{"type":"tool_execution_end","toolCallId":"c1","toolName":"bash"}"#));
    }
}
