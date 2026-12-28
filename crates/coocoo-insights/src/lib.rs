//! Usage statistics and workflow insights (`insights.*`), used only by `coocoo-core`.
//!
//! - [`log`]: the usage log, `<data_dir>/events/YYYY-MM.jsonl` (content-free events).
//! - [`ledger`]: `<data_dir>/insights/ledger.jsonl`, so deleted agents stay in the statistics.
//! - [`omp`]: omp's `~/.omp/stats.db` (tokens, cost, tool calls, prompts), read-only.
//! - [`tools`]: tool calls and errors by omp version, with what only the session files know.
//! - [`decisions`]: questions the user only nods through, and what they take back.
//! - [`intro`]: the example from the user's own numbers with which the Improver is introduced.
//! - [`git`]: commits per project, attributed to agents by [`usage`].
//! - [`prompts`]: which of omp's user messages a person wrote.
//! - [`usage`]: one host's part of the Stats tab ([`UsageReport`]).
//! - [`swarm`]: one host's part of the Swarm view.
//! - [`reconstruct`], [`workflows`]: the Workflows tab, mined once over every host's raw facts.
//!
//! Every host answers for its own data; the home daemon merges ([`UsageReport::merge`],
//! [`workflows::mine`]) so the UI and the agent tool get the same numbers.

pub mod decisions;
pub mod git;
pub mod intro;
pub mod ledger;
pub mod log;
pub mod omp;
pub mod prompts;
pub mod reconstruct;
pub mod report;
pub mod swarm;
pub mod time;
pub mod tools;
pub mod usage;
pub mod workflows;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use coocoo_proto::AgentSummary;
use coocoo_proto::insights::{InsightEvent, LedgerEntry};
use coocoo_proto::util::{read_json, write_json_atomic};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use tokio::runtime::Handle;

pub use report::*;
pub use tools::ToolReport;

use crate::ledger::Ledger;
use crate::log::EventLog;
use crate::omp::OmpStats;

/// `[insights]` section of `config.toml`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct InsightsConfig {
    /// Record the usage log (local only).
    pub enabled: bool,
    /// Delete log months older than this many days (`0` = keep everything).
    pub retention_days: u32,
}

impl Default for InsightsConfig {
    fn default() -> Self {
        Self { enabled: true, retention_days: 365 }
    }
}

/// `insights.settings` result.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsInfo {
    pub enabled: bool,
    pub retention_days: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_since: Option<i64>,
    pub bytes: u64,
}

/// A project as the queries need it.
#[derive(Debug, Clone)]
pub struct ProjectRef {
    pub id: String,
    pub name: String,
    pub path: String,
}

/// What the daemon knows that the queries need: this host and its live state.
#[derive(Debug, Clone)]
pub struct LocalContext {
    pub host_id: String,
    pub host_name: String,
    pub projects: Vec<ProjectRef>,
    /// Agents that exist now (deleted ones come from the ledger).
    pub agents: Vec<AgentSummary>,
}

/// The last pattern-analysis agent started on this host (`insights/analyze.json`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnalyzeRecord {
    pub project_id: String,
    pub agent_id: String,
    pub at: i64,
}

pub struct Insights {
    data_dir: PathBuf,
    log: Arc<EventLog>,
    ledger: Ledger,
    stats: Arc<OmpStats>,
    analyze: Mutex<Option<AnalyzeRecord>>,
    tool_facts: tools::Facts,
    handle: Handle,
}

impl Insights {
    /// Must be called inside the tokio runtime. `omp` is the omp executable (for `omp stats`).
    pub fn new(data_dir: &Path, omp: PathBuf, config: &InsightsConfig) -> Arc<Self> {
        let handle = Handle::current();
        let analyze = read_json::<AnalyzeRecord>(&data_dir.join("insights").join("analyze.json")).ok().flatten();
        Arc::new(Self {
            data_dir: data_dir.to_owned(),
            log: EventLog::new(data_dir.join("events"), config.enabled, config.retention_days, handle.clone()),
            ledger: Ledger::open(data_dir.join("insights").join("ledger.jsonl")),
            stats: Arc::new(OmpStats::new(omp)),
            analyze: Mutex::new(analyze),
            tool_facts: tools::Facts::new(data_dir.join("insights").join("tool-facts.json")),
            handle,
        })
    }

    pub fn log_enabled(&self) -> bool {
        self.log.enabled()
    }

    /// Queue an event for the usage log (dropped while it is off).
    pub fn record(&self, event: InsightEvent) {
        self.log.record(event);
    }

    /// Fold an agent identity change into the ledger; unchanged entries (most calls) cost a
    /// lookup, changes are written off the async runtime.
    pub fn ledger(self: &Arc<Self>, entry: LedgerEntry) {
        if !self.ledger.changes(&entry) {
            return;
        }
        let me = self.clone();
        self.handle.spawn_blocking(move || me.ledger.record(entry));
    }

    /// Record every existing agent the ledger does not know yet (or knows differently). Blocking.
    pub fn backfill(&self, agents: &[AgentSummary]) {
        for a in agents {
            self.ledger.record(entry_of(a, a.last_activity_at, None));
        }
    }

    /// Write buffered events (shutdown). Blocking.
    pub fn flush(&self) {
        self.log.flush();
    }

    pub fn settings(&self, retention_days: u32) -> SettingsInfo {
        SettingsInfo { enabled: self.log.enabled(), retention_days, log_since: self.log.since(), bytes: self.log.bytes() }
    }

    pub fn configure(&self, config: &InsightsConfig) {
        self.log.set_enabled(config.enabled);
        self.log.set_retention(config.retention_days);
    }

    /// Delete the usage log.
    pub fn clear(&self) -> std::io::Result<()> {
        self.log.clear()
    }

    /// Recorded events in `[from, to)` (this host), oldest first, at most `limit` (newest kept).
    pub fn events(&self, from: i64, to: i64, limit: usize) -> (Vec<InsightEvent>, bool) {
        let mut events = self.log.read(from, to);
        let truncated = events.len() > limit;
        if truncated {
            events.drain(..events.len() - limit);
        }
        (events, truncated)
    }

    /// This host's part of the Swarm view for the last `days` days. Blocking.
    pub fn swarm(&self, days: u32, live: &[AgentSummary]) -> swarm::SwarmPart {
        // Events logged in this very millisecond are part of it.
        let to = coocoo_proto::util::now_ms() + 1;
        let from = to - i64::from(days.clamp(1, swarm::MAX_DAYS)) * 86_400_000;
        let events = self.log.read_kinds(swarm::read_from(from, to), to, Some(swarm::KINDS));
        let part = swarm::count(&events, &self.ledger.agents(), live, from, to);
        swarm::SwarmPart { log_since: self.log.since(), log_enabled: self.log.enabled(), ..part }
    }

    pub fn set_analyze(&self, record: AnalyzeRecord) {
        let path = self.data_dir.join("insights").join("analyze.json");
        if let Err(err) = write_json_atomic(&path, &record) {
            tracing::warn!(%err, "cannot persist the analysis run");
        }
        *self.analyze.lock() = Some(record);
    }

    /// This host's part of the Stats tab (merge with the others, then [`UsageReport::finish`]).
    pub async fn usage(self: &Arc<Self>, q: Query, ctx: LocalContext, force_sync: bool) -> UsageReport {
        let synced = self.stats.sync(force_sync).await;
        let me = self.clone();
        let (report, _) = tokio::task::spawn_blocking(move || usage::collect(&me.inputs(&ctx, &q), &q, synced))
            .await
            .unwrap_or_default();
        report
    }

    /// This host's raw material for the Workflows tab (mine with [`workflows::mine`]).
    pub async fn workflow_partial(self: &Arc<Self>, q: Query, ctx: LocalContext, force_sync: bool) -> WorkflowPartial {
        let synced = self.stats.sync(force_sync).await;
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let inputs = me.inputs(&ctx, &q);
            let (report, agents) = usage::collect(&inputs, &q, synced);
            let log_since = me.log.since();
            let mut events: Vec<InsightEvent> = inputs.events.iter().filter(|e| e.ts >= q.prev_from()).cloned().collect();
            for e in &mut events {
                e.host = Some(ctx.host_id.clone());
            }
            let cards = workflows::card_facts(&ctx.host_id, &inputs.boards, &events);
            let before = log_since.unwrap_or(i64::MAX);
            events.extend(reconstruct::events(&reconstruct::Input {
                host_id: &ctx.host_id,
                agents_dir: &me.data_dir.join("agents"),
                agents: &agents,
                boards: &inputs.boards,
                before,
                from: q.prev_from(),
                to: q.to,
            }));
            events.sort_by_key(|e| e.ts);
            let analyze = me.analyze.lock().clone().map(|r| {
                let cards = inputs.boards.iter().filter(|(p, _)| *p == r.project_id).flat_map(|(_, b)| &b.cards);
                let (mut added, mut accepted) = (0, 0);
                for c in cards.filter(|c| c.added_by.as_ref().is_some_and(|a| a.id == r.agent_id)) {
                    added += 1;
                    accepted += u64::from(c.column != coocoo_proto::CardColumn::Inbox);
                }
                AnalyzeRun { host_id: ctx.host_id.clone(), project_id: r.project_id, agent_id: r.agent_id, at: r.at, cards: added, accepted }
            });
            let host = report.hosts.into_iter().next().unwrap_or_default();
            WorkflowPartial { host, events, agents, cards, analyze }
        })
        .await
        .unwrap_or_default()
    }

    /// This host's part of `insights.tools` (merge with the others, then [`ToolReport::finish`]).
    pub async fn tools(self: &Arc<Self>, q: Query, ctx: LocalContext) -> ToolReport {
        let started = Instant::now();
        let synced = self.stats.sync(false).await;
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let input = tools::Input {
                ctx: &ctx,
                ledger: &me.ledger.agents(),
                db: me.stats.open(),
                stats: &me.stats.path,
                facts: &me.tool_facts,
                deadline: started + tools::ANSWER_WITHIN,
            };
            tools::collect(input, &q, synced)
        })
        .await
        .unwrap_or_default()
    }

    /// This host's part of `insights.decisions` (merge with the others, then
    /// [`decisions::DecisionReport::finish`]).
    pub async fn decisions(self: &Arc<Self>, q: Query, ctx: LocalContext) -> decisions::DecisionReport {
        let me = self.clone();
        tokio::task::spawn_blocking(move || {
            let from = if q.compare { q.prev_from() } else { q.from };
            let input = decisions::Input {
                host: HostSource {
                    host_id: ctx.host_id,
                    name: ctx.host_name,
                    ok: true,
                    log_since: me.log.since(),
                    log_enabled: me.log.enabled(),
                    ..HostSource::default()
                },
                agents_dir: &me.data_dir.join("agents"),
                ledger: &me.ledger.agents(),
                events: &me.log.read(from.saturating_sub(prompts::QUEUED_MS), q.to),
            };
            decisions::collect(input, &q)
        })
        .await
        .unwrap_or_default()
    }

    /// Ledger agents merged with the live ones, plus the boards of this host's projects and the
    /// usage log of the period (with what may have caused its first prompts).
    fn inputs(&self, ctx: &LocalContext, q: &Query) -> usage::Inputs {
        let boards = ctx
            .projects
            .iter()
            .filter_map(|p| {
                let board = read_json::<coocoo_proto::Board>(&self.data_dir.join("boards").join(format!("{}.json", p.id))).ok()??;
                Some((p.id.clone(), board))
            })
            .collect();
        usage::Inputs {
            ctx: ctx.clone(),
            ledger: self.ledger.agents(),
            boards,
            stats: self.stats.path.clone(),
            db: self.stats.open(),
            events: self.log.read(q.prev_from().saturating_sub(prompts::QUEUED_MS), q.to),
            log_since: self.log.since(),
            log_enabled: self.log.enabled(),
        }
    }
}

/// The ledger entry describing `a` now.
pub fn entry_of(a: &AgentSummary, ts: i64, deleted_at: Option<i64>) -> LedgerEntry {
    LedgerEntry {
        ts,
        agent_id: a.id.clone(),
        title: a.title.clone(),
        project_id: a.project_id.clone(),
        cwd: a.cwd.clone(),
        worktree: a.worktree.as_ref().map(|w| w.path.clone()),
        session_file: a.session_file.clone(),
        parent_id: a.parent_id.clone(),
        created_at: a.created_at,
        deleted_at,
    }
}
