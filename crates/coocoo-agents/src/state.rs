//! In-memory agent state and the status machine.
//!
//! `AgentSummary.status` is never set directly: it is derived from the process lifecycle
//! ([`Life`]), outstanding prompts, the streaming flag, pending dialogs and the last turn's
//! error, so concurrent updates from the event thread and API calls cannot disagree.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8};
use std::time::{Duration, Instant};

use coocoo_proto::util::now_ms;
use coocoo_proto::{AgentDetail, AgentStatus, AgentSummary, ApiError, ApiResult, FromAgent, Quiet, SessionCut, SlashCommand, TodoPhase, TodoSummary, ToolWait, UiRequest};
use omp_rpc::{Client, ImageContent, PromptStatus};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::outbox::Outbox;
use crate::relay::RelayAgain;
use crate::report::{About, Awaited, Entered, Report, Stretch, Topic};
use crate::timeline::Timeline;
use crate::title::TitleFrom;

/// Process lifecycle of an agent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Life {
    /// No process; resumes on the next prompt.
    Hibernated,
    /// Archived: no process, read-only.
    Stopped,
    /// The process exited unexpectedly or failed to start; resumable.
    Crashed,
    Starting,
    Live,
}

/// The running omp process of an agent.
pub(crate) struct Proc {
    pub client: Arc<Client>,
    pub pid: u32,
    /// Masks the secrets it was started with (also once they are deleted or replaced).
    pub redactor: Arc<crate::secret::Redactor>,
    /// The omp binary it was started from.
    pub stamp: Option<crate::process::OmpStamp>,
    /// Its workload cgroup; dropped after `client`, so it is removed once the process is gone.
    pub _cgroup: Option<coocoo_proto::cgroup::Leaf>,
}

/// How a prompt reaches an agent that is in a turn; an idle agent starts a turn either way.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Delivery {
    /// After the current turn ends.
    #[serde(rename = "followUp")]
    FollowUp,
    /// After the running tool call; the step's remaining tool calls are skipped.
    #[serde(rename = "steer")]
    Steer,
    /// At the next step boundary; nothing is interrupted or skipped. omp's RPC schema lists only
    /// `steer`/`followUp`, but its `prompt` hands `streamingBehavior` to `AgentSession.prompt`
    /// unchecked, which takes `aside` (omp ≥ 18.12.3).
    #[serde(rename = "aside")]
    Aside,
}

/// A prompt for an agent.
pub(crate) struct PendingPrompt {
    pub message: String,
    pub images: Option<Vec<ImageContent>>,
    pub delivery: Delivery,
    /// Whoever sent it is owed a report under this id ([`crate::report::Awaited::watch`]).
    pub watch: Option<String>,
    /// It brings reports or the end of a restart, nothing of its own.
    pub goes_on: bool,
    /// What it is about when it is no message of its own.
    pub topic: Option<Topic>,
    /// How many reports it brings when all are of finished work, else 0.
    pub reports: u32,
    /// `TimelineItem.from` of its item.
    pub from: Vec<FromAgent>,
    /// [`crate::outbox::Outgoing::waits`]; it then has no `outstanding` slot.
    pub waits: bool,
}

impl PendingPrompt {
    pub fn new(message: String, images: Option<Vec<ImageContent>>, delivery: Delivery) -> Self {
        Self { message, images, delivery, watch: None, goes_on: false, topic: None, reports: 0, from: Vec::new(), waits: false }
    }
}

/// The turn being worked on, for the usage log: from the first `agent_start` (or a prompt that
/// failed before the agent started) until the agent finished its work.
pub(crate) struct Turn {
    pub started_at: i64,
    pub tools: u32,
    /// The worst outcome of its prompts (error over aborted over completed).
    pub stop: PromptStatus,
    /// The same since its latest answer that was reported ([`State::answer_ended`]).
    pub since_answer: PromptStatus,
}

impl Turn {
    fn new() -> Self {
        Self { started_at: now_ms(), tools: 0, stop: PromptStatus::Completed, since_answer: PromptStatus::Completed }
    }

    fn note(&mut self, status: PromptStatus) {
        let rank = |s: PromptStatus| match s {
            PromptStatus::Completed => 0,
            PromptStatus::Aborted => 1,
            PromptStatus::Error => 2,
        };
        for worst in [&mut self.stop, &mut self.since_answer] {
            if rank(status) > rank(*worst) {
                *worst = status;
            }
        }
    }
}

/// Why an agent is told that the daemon is back once it starts again (`meta.json`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum RestartMark {
    /// Asked to pause before a restart; it ended its turn in time.
    Paused,
    /// Its turn (or open dialog) was cut off by the restart.
    Interrupted,
}

/// What a prompt asks for when it may start a new task (`agents.prompt.context`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ContextMode {
    /// Go on in the agent's omp session.
    Keep,
    /// A fresh session once [`AgentSummary::fresh_after`] has passed.
    Auto,
    /// A fresh session.
    Fresh,
    /// A coordinator's first prompt of a day: a fresh session when the agent is between turns,
    /// else the prompt joins the running one.
    NewDay,
}

/// An omp session the agent left for a fresh one (`meta.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PastSession {
    pub file: String,
    /// What it cost and the tokens it used, as omp last reported them.
    pub cost_usd: f64,
    pub tokens: u64,
    pub ended_at: i64,
}

/// A fresh start `agents.keepContext` can still take back (`meta.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Cut {
    /// `seq` of its `contextCut` timeline item.
    pub seq: u64,
    /// The prompt that started the fresh session; the way back sends it to the earlier one.
    pub prompt: String,
    /// The session file the agent left.
    pub previous: String,
    /// Where that session began ([`AgentSummary::session_cut`] before this fresh start).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<SessionCut>,
}

/// `meta.json`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Meta {
    pub summary: AgentSummary,
    /// Full text of the last assistant message (`agents.output`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_output: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub todos: Vec<TodoPhase>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    /// Last slash-command catalog omp reported (offered while the agent sleeps).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commands: Option<Vec<SlashCommand>>,
    /// Set by a draining shutdown; consumed by the next start ([`crate::Agents::resume_after_restart`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub restart: Option<RestartMark>,
    /// Sessions left for a fresh one, oldest first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub past_sessions: Vec<PastSession>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cut: Option<Cut>,
    /// Handoff note the current session has not got yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handoff: Option<String>,
    /// Agents this one handed work to and is owed a report by ([`crate::report`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting: Vec<Awaited>,
    /// Reports due to this agent that it has not got yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub reports: Vec<Report>,
    /// [`State::working`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub working: Vec<String>,
    /// [`State::about`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub about: Option<About>,
    /// Other agents' requests this one passed on to the user ([`crate::relay`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub relays: Vec<UiRequest>,
    /// The agent's own dialogs that outlive the daemon ([`crate::kept`]).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dialogs: Vec<UiRequest>,
    /// One entry per agent that passed the cut-off request on (a single object in files written
    /// before several could).
    #[serde(default, deserialize_with = "one_or_many", skip_serializing_if = "Vec::is_empty")]
    pub relay_again: Vec<RelayAgain>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settled: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub entered: Vec<Entered>,
    #[serde(default)]
    pub forum_seen: i64,
    /// Absent in files of versions up to 0.25.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title_from: Option<TitleFrom>,
    /// What 0.25 wrote instead of `title_from` when the title was given on purpose (read only).
    #[serde(default, skip_serializing)]
    pub named: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub renamed: bool,
}

fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<RelayAgain>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Stored {
        Many(Vec<RelayAgain>),
        One(RelayAgain),
    }
    Ok(match Stored::deserialize(d)? {
        Stored::Many(list) => list,
        Stored::One(one) => vec![one],
    })
}

/// Error of an agent whose process died with the daemon in the middle of a turn.
pub(crate) const CUT_OFF: &str = "Coocoo stopped unexpectedly (e.g. killed for lack of memory) and cut off this turn";

/// A clean shutdown persists every live agent as `hibernated`; one of these statuses in
/// `meta.json` means the daemon died while the agent was in a turn or dialog.
pub(crate) fn cut_off(status: AgentStatus) -> bool {
    matches!(status, AgentStatus::Running | AgentStatus::Starting | AgentStatus::Waiting)
}

pub(crate) struct State {
    pub summary: AgentSummary,
    pub last_output: Option<String>,
    pub todos: Vec<TodoPhase>,
    pub queued_steering: Vec<String>,
    pub queued_follow_up: Vec<String>,
    /// Leading `queued_steering` entries omp already sent into the running response.
    pub queued_live_steered: usize,
    /// Messages for the agent sent at its next step in a turn ([`crate::Agents::deliver_notices`]).
    pub notices: Vec<String>,
    /// Forum posts that mention this agent and that it was not told about yet, one line each
    /// ([`crate::forum`]): sent with [`State::notices`], or in front of its next prompt.
    pub mentions: Vec<String>,
    /// What became of entries of “Needs you” that others added while they worked for this agent,
    /// one line each: in front of its next prompt ([`crate::needs`]).
    pub settled: Vec<String>,
    /// What it did in “Needs you” since its latest answer ([`State::enter`]).
    pub entered: Vec<Entered>,
    /// Up to when its current session knows what is new in the Forum.
    pub forum_seen: i64,
    /// Where its title comes from ([`crate::title`]); `None`: not known, from an earlier version.
    pub title_from: Option<TitleFrom>,
    /// It was renamed since its last prompt: the next one says so.
    pub renamed: bool,
    /// Its process was told that the Improver may give it orders ([`crate::improver`]).
    pub knows_orders: bool,
    pub requests: Vec<UiRequest>,
    /// Dialogs of a process that ended with the daemon, still open for the user: the answer
    /// comes as a message ([`crate::kept`]).
    pub kept: Vec<UiRequest>,
    pub context_window: Option<u64>,
    pub commands: Option<Vec<SlashCommand>>,
    pub life: Life,
    pub proc: Option<Proc>,
    /// Incremented per spawn; the event thread of an older process must not touch the state.
    pub generation: u64,
    /// Prompts sent (or queued for sending) whose `prompt_result` has not arrived.
    pub outstanding: u32,
    /// Between `agent_start` and the end of the run.
    pub streaming: bool,
    pub subagents: HashSet<String>,
    /// Running wait calls by timeline item id, short ([`crate::wait::brief`]).
    pub waits: BTreeMap<String, ToolWait>,
    pub idle_since: Instant,
    /// Messages accepted for the agent that it has not read yet.
    pub outbox: Outbox,
    pub deleted: bool,
    pub restart: Option<RestartMark>,
    pub turn: Option<Turn>,
    /// omp switched to its fallback model; the refresh that sees the new model reports why.
    pub fallback_pending: bool,
    /// Secrets the running process got (name → `updatedAt` when it started).
    pub spawn_versions: HashMap<String, i64>,
    /// Secrets saved for this agent that its process does not have yet: it is restarted once
    /// it is idle ([`crate::Agents::restart_for_secrets_when_idle`]).
    pub secret_restart: Vec<String>,
    /// Coocoo restarts its session for them and tells it to go on: until then its turn is not over,
    /// and nobody takes its last words for the answer ([`crate::report`]).
    pub continues: bool,
    /// Sessions left for a fresh one, oldest first. `summary.cost_usd` and `summary.tokens`
    /// count them and the current session.
    pub past_sessions: Vec<PastSession>,
    /// The latest fresh start, while it can be taken back.
    pub cut: Option<Cut>,
    /// The images of `cut.prompt` (memory only: after a daemon restart the way back sends the
    /// text alone).
    pub cut_images: Option<Vec<ImageContent>>,
    /// Handoff note for the current session, sent in front of its first prompt
    /// ([`crate::Agents::send_prompt`]).
    pub handoff: Option<String>,
    /// Agents this one handed work to and is owed a report by ([`crate::report`]).
    pub awaiting: Vec<Awaited>,
    /// Reports due to this agent, delivered once it is between turns.
    pub reports: Vec<Report>,
    /// What reports are for that are being handed to it, until they are in the outbox.
    pub handing: Vec<Option<Vec<String>>>,
    /// The messages with a report owed that it has read and not answered finally
    /// ([`crate::report::Awaited::watch`]): its next answer is about them.
    pub working: Vec<String>,
    /// What it has read since its latest answer; `None`: not known.
    pub about: Option<About>,
    /// What it does since its latest answer may be quiet ([`State::judge_quiet`]). Memory only: in
    /// doubt it is for the user.
    pub stretch: Option<Stretch>,
    /// Its latest answer was; taken by [`crate::Agents::note_quiet`].
    pub quiet_answer: Option<Quiet>,
    /// The orders its own background jobs may be for; `None`: not known. Memory only, as the jobs
    /// end with the process.
    pub jobs: Option<Vec<String>>,
    /// The same id of a message that is being accepted, until it is in the outbox.
    pub arriving: Option<String>,
    /// Its latest message ended an answer (how, and the error); it has read and done nothing since.
    pub answered: Option<(PromptStatus, Option<String>)>,
    /// It has said nothing since its last answer: `last_output` belongs to that one.
    pub silent: bool,
    /// Its turn goes on with what a restart of the daemon cut off.
    pub resuming: bool,
    /// The end of the provider's limit its latest request failed at ([`crate::quota`]).
    pub limit: Option<i64>,
    /// The model refused its latest request; decided when the turn ends ([`crate::refusal`]).
    pub refusal: Option<crate::mapper::Refused>,
    /// When its run began, by the clock of the limits.
    pub run_since: i64,
    /// The user has it go on now, whatever is known of a limit; until it is done.
    pub push_on: bool,
    /// Copies of other agents' requests this one passed on to the user: shown in its chat
    /// (`AgentDetail.requests`, counted in `pendingRequests`) but not its own dialogs, so they
    /// neither block its turns nor go with its process ([`crate::relay`]).
    pub relays: Vec<UiRequest>,
    /// The relay of this agent's request was cut off (restart, crash): its next request is
    /// passed on to the same agents again.
    pub relay_again: Vec<RelayAgain>,
}

impl State {
    pub fn new(summary: AgentSummary, life: Life) -> Self {
        let mut state = Self {
            summary,
            last_output: None,
            todos: Vec::new(),
            queued_steering: Vec::new(),
            queued_follow_up: Vec::new(),
            queued_live_steered: 0,
            notices: Vec::new(),
            mentions: Vec::new(),
            settled: Vec::new(),
            entered: Vec::new(),
            forum_seen: 0,
            title_from: None,
            renamed: false,
            knows_orders: false,
            requests: Vec::new(),
            kept: Vec::new(),
            context_window: None,
            commands: None,
            life,
            proc: None,
            generation: 0,
            outstanding: 0,
            streaming: false,
            subagents: HashSet::new(),
            waits: BTreeMap::new(),
            idle_since: Instant::now(),
            outbox: Outbox::default(),
            deleted: false,
            restart: None,
            turn: None,
            fallback_pending: false,
            spawn_versions: HashMap::new(),
            secret_restart: Vec::new(),
            continues: false,
            past_sessions: Vec::new(),
            cut: None,
            cut_images: None,
            handoff: None,
            awaiting: Vec::new(),
            reports: Vec::new(),
            handing: Vec::new(),
            relays: Vec::new(),
            relay_again: Vec::new(),
            working: Vec::new(),
            about: Some(About::default()),
            stretch: None,
            quiet_answer: None,
            jobs: Some(Vec::new()),
            arriving: None,
            answered: None,
            silent: false,
            resuming: false,
            limit: None,
            refusal: None,
            run_since: 0,
            push_on: false,
        };
        state.sync();
        state
    }

    /// Restore from `meta.json`: anything that had a process comes back hibernated, except an
    /// agent whose turn or dialog a daemon crash cut off ([`cut_off`]): it comes back as
    /// crashed, so it does not look finished. One that only waited for the user goes on waiting:
    /// its dialogs are kept. So does one that a limit paused.
    pub fn from_meta(meta: Meta) -> Self {
        let waited = meta.summary.status == AgentStatus::Waiting && !meta.dialogs.is_empty();
        let cut = cut_off(meta.summary.status) && !waited && meta.summary.paused.is_none();
        let life = match meta.summary.status {
            AgentStatus::Stopped => Life::Stopped,
            AgentStatus::Error => Life::Crashed,
            _ if cut => Life::Crashed,
            _ => Life::Hibernated,
        };
        let mut state = Self::new(meta.summary, life);
        state.last_output = meta.last_output;
        state.todos = meta.todos;
        state.context_window = meta.context_window;
        state.commands = meta.commands;
        state.restart = meta.restart;
        state.past_sessions = meta.past_sessions;
        state.cut = meta.cut;
        state.handoff = meta.handoff;
        state.awaiting = meta.awaiting;
        state.reports = meta.reports;
        state.working = meta.working;
        state.about = meta.about;
        state.relays = meta.relays;
        if state.life != Life::Stopped {
            state.kept = meta.dialogs;
        }
        state.relay_again = meta.relay_again;
        state.mentions = meta.mentions;
        state.settled = meta.settled;
        state.entered = meta.entered;
        state.forum_seen = meta.forum_seen;
        state.title_from = meta.title_from.or(meta.named.then_some(TitleFrom::Given));
        state.renamed = meta.renamed;
        if state.summary.context_tokens.is_none()
            && let (Some(percent), Some(window)) = (state.summary.context_percent, state.context_window)
        {
            // Written before the summary had the token count.
            state.summary.context_tokens = Some((f64::from(percent) / 100.0 * window as f64) as u64);
        }
        if cut {
            state.summary.error = Some(CUT_OFF.to_owned());
            state.summary.unread = true;
        }
        state.sync();
        state
    }

    pub fn meta(&self) -> Meta {
        Meta {
            summary: self.summary.clone(),
            last_output: self.last_output.clone(),
            todos: self.todos.clone(),
            context_window: self.context_window,
            commands: self.commands.clone(),
            restart: self.restart,
            past_sessions: self.past_sessions.clone(),
            cut: self.cut.clone(),
            handoff: self.handoff.clone(),
            awaiting: self.awaiting.clone(),
            reports: self.reports.clone(),
            working: self.working.clone(),
            about: self.about.clone(),
            relays: self.relays.clone(),
            dialogs: self.dialogs().filter(|r| crate::kept::keepable(r)).cloned().collect(),
            relay_again: self.relay_again.clone(),
            mentions: self.mentions.clone(),
            settled: self.settled.clone(),
            entered: self.entered.clone(),
            forum_seen: self.forum_seen,
            title_from: self.title_from,
            named: false,
            renamed: self.renamed,
        }
    }

    /// What the sessions the agent left cost and used: `summary.cost_usd` and `summary.tokens`
    /// are these plus the current session's.
    pub fn past_totals(&self) -> (f64, u64) {
        self.past_sessions.iter().fold((0.0, 0), |(cost, tokens), s| (cost + s.cost_usd, tokens + s.tokens))
    }

    /// The agent's own open dialogs: of its process, and those kept over a restart.
    pub fn dialogs(&self) -> impl Iterator<Item = &UiRequest> {
        self.kept.iter().chain(&self.requests)
    }

    /// Between turns: no prompt on its way, no dialog open, no subagent running.
    pub fn quiet(&self) -> bool {
        !self.busy() && !self.summary.paused.as_ref().is_some_and(|p| p.turn) && self.requests.is_empty() && self.subagents.is_empty() && self.life != Life::Starting
    }

    /// It never had a session, and no message waits for one.
    pub fn unused(&self) -> bool {
        self.summary.session_file.is_none() && self.past_sessions.is_empty() && self.outbox.is_empty() && !self.busy()
    }

    /// Where a message sent to the agent may have ended up: its session, and the one before.
    pub fn session_files(&self) -> Vec<PathBuf> {
        self.summary.session_file.iter().chain(self.past_sessions.last().map(|s| &s.file)).map(PathBuf::from).collect()
    }

    /// Whether a prompt asking for `mode` starts a fresh session now. Never while the agent is
    /// in a turn, has a dialog open or runs subagents (asking for it then is an error), never
    /// for a slash command, and never before the agent has a session to leave.
    pub fn fresh_start(&self, mode: ContextMode, slash: bool, now: i64) -> ApiResult<bool> {
        let quiet = self.quiet();
        let possible = self.summary.session_file.is_some() && !slash;
        match mode {
            ContextMode::Keep => Ok(false),
            ContextMode::Auto => Ok(possible && quiet && self.summary.fresh_after.is_some_and(|at| at <= now)),
            ContextMode::NewDay => Ok(possible && quiet),
            ContextMode::Fresh if !quiet => Err(ApiError::conflict("the agent is in a turn; a fresh context starts between turns")),
            ContextMode::Fresh => Ok(possible),
        }
    }

    /// Leave the current omp session for a fresh one: the next start begins a new session.
    /// Returns the file of the session left; `None` when the agent has none.
    pub fn leave_session(&mut self, now: i64) -> Option<String> {
        let file = self.summary.session_file.take()?;
        self.archive_session(file.clone(), now);
        // What the model refused is not in the next session.
        self.refusal_over();
        if let Some(stand_in) = self.summary.stand_in.take() {
            self.summary.model = Some(stand_in.instead_of);
        }
        self.summary.context_percent = None;
        self.summary.context_tokens = None;
        self.summary.fresh_after = None;
        self.forum_seen = 0;
        self.renamed = false;
        self.todos.clear();
        self.sync();
        Some(file)
    }

    /// Record the session `file` that just stopped being the current one with what it cost.
    fn archive_session(&mut self, file: String, now: i64) {
        let (past_cost, past_tokens) = self.past_totals();
        let cost_usd = (self.summary.cost_usd.unwrap_or(past_cost) - past_cost).max(0.0);
        let tokens = self.summary.tokens.unwrap_or(past_tokens).saturating_sub(past_tokens);
        self.past_sessions.push(PastSession { file, cost_usd, tokens, ended_at: now });
    }

    /// Take the latest fresh start back: the session it left is the current one again, and the
    /// fresh one is kept as a past session (its cost stays counted). Returns the cut; `None`
    /// when there is none to take back.
    pub fn rejoin_session(&mut self, now: i64) -> Option<Cut> {
        let cut = self.cut.take()?;
        self.cut_images = None;
        self.summary.fresh_undo = None;
        let at = self.past_sessions.iter().rposition(|s| s.file == cut.previous)?;
        self.summary.session_cut = cut.before;
        if let Some(fresh) = self.summary.session_file.take() {
            self.archive_session(fresh, now);
        }
        // Current again: no longer past, so its cost counts once.
        let previous = self.past_sessions.remove(at);
        self.summary.session_file = Some(previous.file);
        self.summary.context_percent = None;
        self.summary.context_tokens = None;
        self.summary.fresh_after = None;
        self.handoff = None;
        self.todos.clear();
        self.sync();
        Some(cut)
    }

    pub fn detail(&self) -> AgentDetail {
        // What omp has queued, and what waits here: for a turn to begin, or for the next process.
        let (mut queued_steering, mut queued_follow_up) = (self.queued_steering.clone(), self.queued_follow_up.clone());
        if self.life != Life::Starting {
            let (steering, follow_up) = self.outbox.waiting(self.is_live() && self.summary.paused.is_none() && self.summary.refused.is_none());
            queued_steering.extend(steering);
            queued_follow_up.extend(follow_up);
        }
        AgentDetail {
            summary: self.summary.clone(),
            todos: self.todos.clone(),
            queued_steering,
            queued_follow_up,
            queued_live_steered: self.queued_live_steered,
            requests: self.dialogs().chain(&self.relays).cloned().collect(),
            context_window: self.context_window,
        }
    }

    pub fn busy(&self) -> bool {
        self.outstanding > 0 || self.streaming
    }

    pub fn is_live(&self) -> bool {
        self.life == Life::Live
    }

    /// The idle sweep may stop this agent's process: live, idle for `after` with nothing
    /// pending, and not in the project directory of a project in `keep_awake` (ids of projects
    /// whose persona sets `keepAwake`; agents in their worktrees are not kept awake).
    pub fn hibernatable(&self, after: Duration, keep_awake: &HashSet<String>) -> bool {
        let kept = self.summary.worktree.is_none() && self.summary.project_id.as_ref().is_some_and(|p| keep_awake.contains(p));
        self.is_live()
            && !self.busy()
            && self.requests.is_empty()
            && self.subagents.is_empty()
            && self.idle_since.elapsed() >= after
            && !kept
    }

    fn derive(&self) -> AgentStatus {
        match self.life {
            Life::Stopped => AgentStatus::Stopped,
            Life::Hibernated if !self.kept.is_empty() => AgentStatus::Waiting,
            Life::Hibernated if self.continues || self.summary.paused.is_some() => AgentStatus::Starting,
            Life::Hibernated if self.summary.refused.is_some() => AgentStatus::Error,
            Life::Hibernated => AgentStatus::Hibernated,
            Life::Crashed => AgentStatus::Error,
            Life::Starting => AgentStatus::Starting,
            Life::Live if !self.requests.is_empty() => AgentStatus::Waiting,
            Life::Live if self.busy() || self.continues || self.summary.paused.is_some() => AgentStatus::Running,
            Life::Live if self.summary.error.is_some() || self.summary.refused.is_some() => AgentStatus::Error,
            Life::Live if !self.kept.is_empty() => AgentStatus::Waiting,
            Life::Live => AgentStatus::Idle,
        }
    }

    /// Recompute derived summary fields.
    pub fn sync(&mut self) {
        self.summary.status = self.derive();
        self.summary.pending_requests = (self.dialogs().count() + self.relays.len()) as u32;
        self.summary.subagents = self.subagents.len() as u32;
        self.summary.todos = todo_summary(&self.todos);
        self.summary.wait = self.waits.values().map(|w| w.since).min().map(|since| ToolWait {
            reason: self.waits.values().filter_map(|w| w.reason.clone()).reduce(|all, reason| format!("{all} · {reason}")),
            since,
            targets: self.waits.values().flat_map(|w| w.targets.iter().cloned()).collect(),
        });
        self.sync_awaiting();
    }

    /// The wait call of timeline item `id` runs with `wait`, or ended (`None`). Returns whether
    /// that changed the summary.
    pub fn set_wait(&mut self, id: &str, wait: Option<ToolWait>) -> bool {
        if self.waits.get(id) == wait.as_ref() {
            return false;
        }
        match wait {
            Some(wait) => self.waits.insert(id.to_owned(), wait),
            None => self.waits.remove(id),
        };
        self.sync();
        true
    }

    /// Mirror [`State::awaiting`] into the summary, each agent once; call after changing it.
    pub fn sync_awaiting(&mut self) {
        let mut ids: Vec<&String> = Vec::with_capacity(self.awaiting.len());
        for a in &self.awaiting {
            if !ids.contains(&&a.agent_id) {
                ids.push(&a.agent_id);
            }
        }
        if !self.summary.awaiting.iter().eq(ids.iter().copied()) {
            self.summary.awaiting = ids.into_iter().cloned().collect();
        }
    }

    pub fn touch(&mut self) {
        self.summary.last_activity_at = now_ms();
        self.idle_since = Instant::now();
    }

    /// Returns `true` when this run starts a new turn.
    pub fn on_agent_start(&mut self) -> bool {
        self.streaming = true;
        self.continues = false;
        (self.summary.error, self.summary.paused, self.limit, self.refusal) = (None, None, None, None);
        let started = self.turn.is_none();
        self.silent |= started;
        self.turn.get_or_insert_with(Turn::new);
        self.touch();
        self.sync();
        started
    }

    /// Returns `true` when the agent finished its work (turn end); the ended turn stays in
    /// [`State::turn`] for the caller to take.
    pub fn on_prompt_result(&mut self, status: PromptStatus, settled: bool, error: Option<String>) -> bool {
        self.outstanding = self.outstanding.saturating_sub(1);
        self.turn.get_or_insert_with(Turn::new).note(status);
        if settled {
            self.streaming = false;
        }
        if status == PromptStatus::Error && self.summary.paused.is_none() {
            self.summary.error = Some(error.unwrap_or_else(|| "the turn failed".to_owned()));
        }
        let finished = !self.busy();
        if finished {
            self.finish_turn();
        }
        self.sync();
        finished
    }

    /// Returns `true` when the agent finished its work (turn end); the ended turn stays in
    /// [`State::turn`] for the caller to take.
    pub fn on_settled(&mut self) -> bool {
        let was_streaming = self.streaming;
        self.streaming = false;
        let finished = was_streaming && !self.busy();
        if finished {
            self.finish_turn();
        }
        self.sync();
        finished
    }

    fn finish_turn(&mut self) {
        // A paused turn is not over: nothing to read yet.
        self.summary.unread |= self.summary.paused.is_none();
        self.push_on = false;
        self.waits.clear();
        self.touch();
    }

    /// A prompt that will produce exactly one `prompt_result` is about to be sent.
    pub fn begin_prompt(&mut self) {
        self.outstanding += 1;
        self.touch();
        self.sync();
    }

    /// A prompt failed to send or finished without invoking the agent (no `prompt_result`).
    pub fn cancel_prompt(&mut self) {
        self.outstanding = self.outstanding.saturating_sub(1);
        self.sync();
    }

    pub fn add_request(&mut self, request: UiRequest) {
        self.requests.retain(|r| r.id != request.id);
        self.requests.push(request);
        self.stretch = None;
        self.sync();
    }

    pub fn resolve_request(&mut self, id: &str) -> Option<UiRequest> {
        let at = self.requests.iter().position(|r| r.id == id)?;
        let request = self.requests.remove(at);
        self.sync();
        Some(request)
    }

    /// [`State::resolve_request`] for a dialog kept over a restart.
    pub fn resolve_kept(&mut self, id: &str) -> Option<UiRequest> {
        let at = self.kept.iter().position(|r| r.id == id)?;
        let request = self.kept.remove(at);
        self.sync();
        Some(request)
    }

    /// Process gone (hibernate, archive, crash, shutdown): drop everything tied to it.
    /// Returns the process (to tear down off the async runtime) and the dropped dialogs.
    pub fn take_process(&mut self, life: Life) -> (Option<Proc>, Vec<UiRequest>) {
        self.generation += 1;
        self.life = life;
        self.outstanding = 0;
        self.streaming = false;
        self.continues &= life == Life::Hibernated;
        if life != Life::Hibernated {
            self.summary.paused = None;
        }
        (self.limit, self.refusal) = (None, None);
        self.subagents.clear();
        self.waits.clear();
        self.turn = None;
        self.answered = None;
        self.resuming = false;
        self.fallback_pending = false;
        self.spawn_versions.clear();
        self.outbox.landed();
        self.queued_steering.clear();
        self.queued_follow_up.clear();
        self.queued_live_steered = 0;
        let mut requests = std::mem::take(&mut self.requests);
        if life == Life::Stopped {
            requests.append(&mut self.kept);
        }
        let proc = self.proc.take();
        self.sync();
        (proc, requests)
    }
}

fn todo_summary(phases: &[TodoPhase]) -> Option<TodoSummary> {
    let tasks = phases.iter().flat_map(|p| p.tasks.iter());
    let mut total = 0;
    let mut done = 0;
    let mut current = None;
    for task in tasks {
        match task.status.as_str() {
            "abandoned" => continue,
            "completed" => done += 1,
            "in_progress" if current.is_none() => current = Some(task.content.clone()),
            _ => {}
        }
        total += 1;
    }
    (total > 0).then_some(TodoSummary { done, total, current })
}

/// One agent: state, timeline, and the locks that serialize process lifecycle and persistence.
pub(crate) struct Agent {
    pub id: String,
    pub dir: PathBuf,
    pub state: Mutex<State>,
    pub timeline: Mutex<Timeline>,
    /// Serializes spawn / hibernate / archive / delete.
    pub lifecycle: tokio::sync::Mutex<()>,
    /// Held while a prompt is accepted, and through a switch to a fresh session, so no other
    /// prompt lands between the sessions.
    pub prompt_gate: tokio::sync::Mutex<()>,
    /// Held from accepting a prompt until omp has it (taken before `prompt_gate`), so prompts
    /// reach omp in the order they were accepted.
    pub sending: tokio::sync::Mutex<()>,
    /// An `agent.updated` emit + `meta.json` write is scheduled.
    pub flush_scheduled: AtomicBool,
    /// `meta.json` lacks a change.
    pub meta_unsaved: AtomicBool,
    /// Serializes `meta.json` writes against each other and against deletion.
    pub meta_write: Mutex<()>,
    /// The same for `outbox.json`.
    pub outbox_write: Mutex<()>,
    /// A state refresh task is running.
    pub refresh_running: AtomicBool,
    /// Requested refresh kinds (`process::REFRESH_*` bits) not yet picked up by that task.
    pub refresh_pending: AtomicU8,
}

impl Agent {
    pub fn new(dir: PathBuf, state: State) -> Self {
        Self {
            id: state.summary.id.clone(),
            timeline: Mutex::new(Timeline::new(dir.join("timeline.jsonl"))),
            dir,
            state: Mutex::new(state),
            lifecycle: tokio::sync::Mutex::new(()),
            prompt_gate: tokio::sync::Mutex::new(()),
            sending: tokio::sync::Mutex::new(()),
            flush_scheduled: AtomicBool::new(false),
            meta_unsaved: AtomicBool::new(false),
            meta_write: Mutex::new(()),
            outbox_write: Mutex::new(()),
            refresh_running: AtomicBool::new(false),
            refresh_pending: AtomicU8::new(0),
        }
    }

    pub fn summary(&self) -> AgentSummary {
        self.state.lock().summary.clone()
    }

    /// It by name, for what outlives it.
    pub fn reference(&self) -> coocoo_proto::AgentRef {
        coocoo_proto::AgentRef { id: self.id.clone(), title: self.state.lock().summary.title.clone(), host_id: None }
    }

    pub fn client(&self) -> Option<Arc<Client>> {
        self.state.lock().proc.as_ref().map(|p| p.client.clone())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use coocoo_proto::{TodoTask, WaitKind, WaitTarget};

    use super::*;

    pub(crate) fn summary(status: AgentStatus) -> AgentSummary {
        AgentSummary {
            pinned_at: None,
            role: None,
            session_cut: None,
            awaiting: Vec::new(),
            wait: None,
            paused: None,
            refused: None,
            stand_in: None,
            id: "a1".into(),
            host_id: "h".into(),
            project_id: None,
            title: "t".into(),
            cwd: "/tmp".into(),
            worktree: None,
            status,
            model: None,
            thinking: None,
            created_at: 0,
            last_activity_at: 0,
            preview: None,
            unread: false,
            context_percent: None,
            context_tokens: None,
            fresh_after: None,
            fresh_undo: None,
            cost_usd: None,
            tokens: None,
            pending_requests: 0,
            parent_id: None,
            error: None,
            todos: None,
            task: None,
            session_file: None,
            diff: None,
            subagents: 0,
            fleet: false,
            improver: false,
        }
    }

    fn meta(summary: AgentSummary) -> Meta {
        Meta {
            summary,
            last_output: None,
            todos: Vec::new(),
            context_window: None,
            commands: None,
            restart: None,
            past_sessions: Vec::new(),
            cut: None,
            handoff: None,
            awaiting: Vec::new(),
            reports: Vec::new(),
            working: Vec::new(),
            about: None,
            relays: Vec::new(),
            dialogs: Vec::new(),
            relay_again: Vec::new(),
            mentions: Vec::new(),
            settled: Vec::new(),
            entered: Vec::new(),
            forum_seen: 0,
            title_from: None,
            named: false,
            renamed: false,
        }
    }

    fn request(id: &str) -> UiRequest {
        UiRequest {
            id: id.into(),
            agent_id: "a1".into(),
            method: "confirm".into(),
            payload: serde_json::Value::Null,
            created_at: 0,
            relay: None,
        }
    }

    #[test]
    fn prompt_lifecycle() {
        let mut st = State::new(summary(AgentStatus::Starting), Life::Starting);
        st.begin_prompt();
        assert_eq!(st.summary.status, AgentStatus::Starting, "still spawning");
        st.life = Life::Live;
        st.sync();
        assert_eq!(st.summary.status, AgentStatus::Running, "a sent prompt counts as running before agent_start");
        st.on_agent_start();
        assert_eq!(st.summary.status, AgentStatus::Running);
        st.add_request(request("ui1"));
        assert_eq!(st.summary.status, AgentStatus::Waiting);
        assert_eq!(st.summary.pending_requests, 1);
        assert!(st.resolve_request("ui1").is_some());
        assert_eq!(st.summary.status, AgentStatus::Running);
        assert!(!st.summary.unread);
        assert!(st.on_prompt_result(PromptStatus::Completed, true, None));
        assert_eq!(st.summary.status, AgentStatus::Idle);
        assert!(st.summary.unread);
        // The trailing session_settled of the same run is not a second turn end.
        assert!(!st.on_settled());
    }

    #[test]
    fn idle_only_after_settled_when_background_work_remains() {
        let mut st = State::new(summary(AgentStatus::Idle), Life::Live);
        st.begin_prompt();
        st.on_agent_start();
        assert!(!st.on_prompt_result(PromptStatus::Completed, false, None));
        assert_eq!(st.summary.status, AgentStatus::Running, "agent_end/prompt_result alone is not idle");
        assert!(st.on_settled());
        assert_eq!(st.summary.status, AgentStatus::Idle);

        // A background job wakes the agent without a prompt.
        st.summary.unread = false;
        st.on_agent_start();
        assert_eq!(st.summary.status, AgentStatus::Running);
        assert!(st.on_settled());
        assert!(st.summary.unread);
    }

    #[test]
    fn failed_turn_then_recovery_and_crash() {
        let mut st = State::new(summary(AgentStatus::Idle), Life::Live);
        st.begin_prompt();
        st.on_agent_start();
        st.on_prompt_result(PromptStatus::Error, true, Some("rate limited".into()));
        assert_eq!(st.summary.status, AgentStatus::Error);
        assert_eq!(st.summary.error.as_deref(), Some("rate limited"));
        st.begin_prompt();
        st.on_agent_start();
        assert_eq!(st.summary.status, AgentStatus::Running);
        assert!(st.summary.error.is_none());

        st.add_request(request("ui9"));
        st.subagents.insert("Sub".into());
        let (_, dropped) = st.take_process(Life::Crashed);
        assert_eq!(dropped.len(), 1);
        assert_eq!(st.summary.status, AgentStatus::Error);
        assert_eq!((st.summary.pending_requests, st.summary.subagents, st.outstanding), (0, 0, 0));
    }

    #[test]
    fn turn_keeps_its_worst_outcome() {
        let mut st = State::new(summary(AgentStatus::Idle), Life::Live);
        st.begin_prompt();
        st.begin_prompt();
        assert!(st.on_agent_start(), "the first run opens the turn");
        st.turn.as_mut().unwrap().tools += 2;
        assert!(!st.on_prompt_result(PromptStatus::Aborted, false, None));
        assert!(!st.on_agent_start(), "a follow-up run continues it");
        assert!(st.on_prompt_result(PromptStatus::Completed, true, None));
        let turn = st.turn.take().unwrap();
        assert_eq!((turn.stop, turn.tools), (PromptStatus::Aborted, 2));
        // A prompt that fails before the agent starts still makes a turn.
        st.begin_prompt();
        assert!(st.on_prompt_result(PromptStatus::Error, true, None));
        assert_eq!(st.turn.take().map(|t| t.stop), Some(PromptStatus::Error));
    }

    #[test]
    fn restored_agents_come_back_hibernated_unless_cut_off() {
        // A clean shutdown persists `hibernated`; a turn or dialog in `meta.json` means the
        // daemon died during it.
        for (before, after, error) in [
            (AgentStatus::Running, AgentStatus::Error, Some(CUT_OFF)),
            (AgentStatus::Waiting, AgentStatus::Error, Some(CUT_OFF)),
            (AgentStatus::Starting, AgentStatus::Error, Some(CUT_OFF)),
            (AgentStatus::Idle, AgentStatus::Hibernated, None),
            (AgentStatus::Hibernated, AgentStatus::Hibernated, None),
            (AgentStatus::Error, AgentStatus::Error, None),
            (AgentStatus::Stopped, AgentStatus::Stopped, None),
        ] {
            let mut s = summary(before);
            s.pending_requests = 2;
            let st = State::from_meta(meta(s));
            assert_eq!(st.summary.status, after, "{before:?}");
            assert_eq!(st.summary.error.as_deref(), error, "{before:?}");
            assert_eq!(st.summary.unread, error.is_some(), "{before:?}");
            assert_eq!(st.summary.pending_requests, 0);
        }
    }

    #[test]
    fn keep_awake_projects_are_never_hibernated() {
        let idle_in = |project: Option<&str>, worktree: bool| {
            let mut s = summary(AgentStatus::Idle);
            s.project_id = project.map(str::to_owned);
            s.worktree = worktree.then(|| coocoo_proto::WorktreeRef { path: "/wt".into(), branch: "b".into(), base: "main".into() });
            State::new(s, Life::Live)
        };
        let keep: HashSet<String> = ["orlando".to_owned()].into();
        let none = HashSet::new();
        assert!(idle_in(Some("orlando"), false).hibernatable(Duration::ZERO, &none));
        assert!(!idle_in(Some("orlando"), false).hibernatable(Duration::ZERO, &keep));
        // Other projects, loose agents and the project's worktrees still sleep.
        assert!(idle_in(Some("other"), false).hibernatable(Duration::ZERO, &keep));
        assert!(idle_in(None, false).hibernatable(Duration::ZERO, &keep));
        assert!(idle_in(Some("orlando"), true).hibernatable(Duration::ZERO, &keep));
        // Not idle long enough, or not live: never, with or without keepAwake.
        assert!(!idle_in(Some("other"), false).hibernatable(Duration::from_secs(3600), &keep));
        let mut busy = idle_in(Some("other"), false);
        busy.begin_prompt();
        assert!(!busy.hibernatable(Duration::ZERO, &none));
    }

    /// An idle agent with a session that cost `cost` so far.
    fn with_session(file: &str, cost: f64, tokens: u64) -> State {
        let mut s = summary(AgentStatus::Idle);
        s.session_file = Some(file.into());
        (s.cost_usd, s.tokens, s.context_tokens, s.fresh_after) = (Some(cost), Some(tokens), Some(200_000), Some(1_000));
        State::new(s, Life::Live)
    }

    #[test]
    fn a_fresh_start_needs_a_quiet_agent_with_a_session() {
        let st = with_session("/s/a.jsonl", 1.0, 10);
        assert!(!st.fresh_start(ContextMode::Keep, false, 5_000).unwrap());
        assert!(st.fresh_start(ContextMode::Fresh, false, 0).unwrap());
        // `auto` waits for `fresh_after`.
        assert!(!st.fresh_start(ContextMode::Auto, false, 999).unwrap());
        assert!(st.fresh_start(ContextMode::Auto, false, 1_000).unwrap());
        // A slash command never starts a task.
        assert!(!st.fresh_start(ContextMode::Auto, true, 5_000).unwrap());
        assert!(!st.fresh_start(ContextMode::Fresh, true, 5_000).unwrap());

        // In a turn, with an open dialog or a running subagent: `auto` keeps the context and an
        // explicit fresh start is refused.
        let mut in_turn = with_session("/s/a.jsonl", 1.0, 10);
        in_turn.begin_prompt();
        let mut asked = with_session("/s/a.jsonl", 1.0, 10);
        asked.add_request(request("ui1"));
        let mut delegating = with_session("/s/a.jsonl", 1.0, 10);
        delegating.subagents.insert("Sub".into());
        for st in [in_turn, asked, delegating] {
            assert!(!st.fresh_start(ContextMode::Auto, false, 5_000).unwrap());
            assert!(!st.fresh_start(ContextMode::NewDay, false, 5_000).unwrap());
            assert_eq!(st.fresh_start(ContextMode::Fresh, false, 5_000).unwrap_err().code, "conflict");
        }

        // Nothing to leave: a small context has no `fresh_after`, a new agent no session.
        let mut small = with_session("/s/a.jsonl", 1.0, 10);
        small.summary.fresh_after = None;
        assert!(!small.fresh_start(ContextMode::Auto, false, 5_000).unwrap());
        // A coordinator's new day does not wait for a large context, only for a quiet agent.
        assert!(small.fresh_start(ContextMode::NewDay, false, 0).unwrap());
        assert!(!small.fresh_start(ContextMode::NewDay, true, 0).unwrap());
        let unstarted = State::new(summary(AgentStatus::Hibernated), Life::Hibernated);
        assert!(!unstarted.fresh_start(ContextMode::Fresh, false, 5_000).unwrap());
        assert!(!unstarted.fresh_start(ContextMode::NewDay, false, 5_000).unwrap());
    }

    #[test]
    fn leaving_a_session_and_going_back_keeps_the_cost_of_both() {
        let mut st = with_session("/s/old.jsonl", 4.0, 400);
        st.todos = vec![TodoPhase { name: "P".into(), tasks: vec![TodoTask { content: "a".into(), status: "pending".into() }] }];
        assert_eq!(st.leave_session(7).as_deref(), Some("/s/old.jsonl"));
        assert_eq!(st.past_sessions, [PastSession { file: "/s/old.jsonl".into(), cost_usd: 4.0, tokens: 400, ended_at: 7 }]);
        assert_eq!((st.summary.session_file.as_deref(), st.summary.context_tokens, st.summary.fresh_after), (None, None, None));
        assert!(st.todos.is_empty() && st.summary.todos.is_none());
        assert_eq!(st.leave_session(8), None, "no session, nothing to leave");

        // The fresh session ran for 1.5: the total is 5.5.
        st.cut = Some(Cut { seq: 12, prompt: "next task".into(), previous: "/s/old.jsonl".into(), before: Some(SessionCut { seq: 3, at: 5 }) });
        st.summary.session_cut = Some(SessionCut { seq: 12, at: 9 });
        st.summary.fresh_undo = Some(12);
        st.handoff = Some("note".into());
        st.summary.session_file = Some("/s/fresh.jsonl".into());
        (st.summary.cost_usd, st.summary.tokens) = (Some(5.5), Some(550));

        let cut = st.rejoin_session(9).unwrap();
        assert_eq!((cut.seq, cut.prompt.as_str()), (12, "next task"));
        assert_eq!(st.summary.session_file.as_deref(), Some("/s/old.jsonl"));
        assert_eq!(st.past_sessions, [PastSession { file: "/s/fresh.jsonl".into(), cost_usd: 1.5, tokens: 150, ended_at: 9 }]);
        // omp reports 4.0 for the old session again: 1.5 + 4.0, as before.
        assert_eq!(st.past_totals(), (1.5, 150));
        assert_eq!((st.summary.fresh_undo, st.handoff.as_deref(), st.cut.as_ref()), (None, None, None));
        // The session it is back in began at the cut before.
        assert_eq!(st.summary.session_cut, Some(SessionCut { seq: 3, at: 5 }));
        assert!(st.rejoin_session(10).is_none(), "taken back once");
    }

    #[test]
    fn meta_of_an_older_version_gets_its_context_size_from_the_percentage() {
        let mut s = summary(AgentStatus::Hibernated);
        s.context_percent = Some(37.5);
        let mut m = meta(s);
        m.context_window = Some(1_000_000);
        assert_eq!(State::from_meta(m).summary.context_tokens, Some(375_000));
    }

    #[test]
    fn todo_summary_counts() {
        let task = |content: &str, status: &str| TodoTask { content: content.into(), status: status.into() };
        let phases = vec![TodoPhase {
            name: "P".into(),
            tasks: vec![task("a", "completed"), task("b", "in_progress"), task("c", "pending"), task("d", "abandoned")],
        }];
        let s = todo_summary(&phases).unwrap();
        assert_eq!((s.done, s.total, s.current.as_deref()), (1, 3, Some("b")));
        assert!(todo_summary(&[]).is_none());
    }

    #[test]
    fn a_wait_is_in_the_summary_while_it_runs() {
        let mut st = State::new(summary(AgentStatus::Idle), Life::Live);
        st.begin_prompt();
        let target = |id: &str| WaitTarget::new(WaitKind::Command, id.into(), id.into());
        let wait = |since, id: &str| Some(ToolWait { reason: Some(format!("why {id}")), since, targets: vec![target(id)] });
        assert!(st.set_wait("1", wait(20, "a")));
        assert!(!st.set_wait("1", wait(20, "a")), "unchanged");
        assert!(st.set_wait("2", wait(10, "b")));
        assert_eq!(st.summary.wait, Some(ToolWait { reason: Some("why a · why b".into()), since: 10, targets: vec![target("a"), target("b")] }));
        assert_eq!(st.summary.status, AgentStatus::Running, "not waiting for the user");
        assert!(st.set_wait("1", None));
        assert_eq!(st.summary.wait, wait(10, "b"));
        // A daemon that died in the middle does not come back waiting.
        assert_eq!(State::from_meta(st.meta()).summary.wait, None);
        st.on_prompt_result(PromptStatus::Aborted, true, None);
        assert_eq!(st.summary.wait, None);
    }
}
