//! On which host the Improver runs, and its way from one to another.
//!
//! **Never two at once**, whatever breaks on the way:
//!
//! - A move needs both hosts. The old one ends it first: that it is over here and on its way there
//!   ([`Handover`], with all that belongs to it) is one write to one file. Only then the new one is
//!   told to start it (`improver.start`), again and again until it confirms; meanwhile it pauses.
//!   The new host never starts it by itself. The old one deletes its entries once the new one has
//!   named every one of them as its own.
//! - Its host out of reach: it pauses, as nobody can tell whether it still runs there. Every linked
//!   host has a copy of what belongs to it ([`Copy`]), with which the user can have one take over
//!   (`improver.take`).
//! - Every start on a host raises the [`ImproverSeat`]'s term. Before the Improver begins a turn or
//!   hands work out ([`Agents::improver_may_run`]), its host asks the linked ones whether it went on
//!   with a higher one there. If so it ends here, and what this host has goes there
//!   (`improver.merge`).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use coocoo_proto::util::{new_id, read_json, write_json_atomic};
use coocoo_proto::{
    AUTOMATIC, HostChoice, HostInfo, ImproverHost, ImproverHosts, ImproverMove, ImproverMoveState, ImproverNext, ImproverFeed, FeedCopy, ImproverSeat, ImproverVisit, LoadHistory,
};
use serde::{Deserialize, Serialize};
use tokio::sync::RwLockReadGuard;

use super::choice::{self, Candidate};
use super::store::Entries;
use super::*;

/// How long a host is asked whether the Improver went on there.
const ASK: Duration = Duration::from_secs(10);
/// A host that has not answered this long after a start (or a sleep) is not waited for any more:
/// links come up within half a minute.
const GRACE: Duration = Duration::from_secs(120);
/// How often something that is under way is tried again.
const RETRY: Duration = Duration::from_secs(5);
/// How often the copies on the linked hosts are brought up to date, besides after changes.
const REFRESH: Duration = Duration::from_secs(300);
/// How often [`AUTOMATIC`] looks at the hosts' values.
const LOOK: Duration = Duration::from_secs(3600);
/// How long another host may take for its part of a move.
const PART: Duration = Duration::from_secs(100);

/// All that belongs to an Improver, as it goes to another host.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Bundle {
    seat: ImproverSeat,
    mode: ImproverMode,
    #[serde(default)]
    host: Option<String>,
    agent_ids: Vec<String>,
    #[serde(default)]
    round: Option<ImproverRound>,
    #[serde(default)]
    visit: Option<ImproverVisit>,
    times: Vec<String>,
    timezone: String,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    thinking: Option<String>,
    /// The name it gave itself.
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    rules: String,
    /// Its last answer.
    #[serde(default)]
    said: Option<String>,
    entries: Entries,
}

/// It ended here and goes to another host, or that one took over and gets what is here.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Handover {
    id: String,
    host_id: String,
    host_name: String,
    /// Set until the other host started it; without it, the other host had started it before.
    bundle: Option<Bundle>,
}

impl Handover {
    /// The other host's.
    pub(super) fn name(&self) -> &str {
        &self.host_name
    }
}

/// `<data_dir>/improver-copy.json`: what belongs to the Improver of a linked host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Copy {
    host_id: String,
    host_name: String,
    at: i64,
    bundle: Bundle,
}

/// The linked hosts that said, since this one started or woke up, whether they took over.
struct Heard {
    since: Instant,
    /// The time of day then.
    clock: i64,
    hosts: HashSet<String>,
}

impl Heard {
    /// [`Instant`] stands still while the machine sleeps, the time of day does not: whatever was
    /// heard before is out of date then.
    fn check(&mut self, now: i64) {
        let slept = now - self.clock - i64::try_from(self.since.elapsed().as_millis()).unwrap_or(i64::MAX);
        if slept.abs() > 30_000 {
            *self = Heard { since: Instant::now(), clock: now, hosts: HashSet::new() };
        }
    }

    fn waits_for(&self, host: &str) -> bool {
        !self.hosts.contains(host) && self.since.elapsed() < GRACE
    }
}

pub(crate) struct Moving {
    /// Read while it begins something, written while it leaves.
    gate: tokio::sync::RwLock<()>,
    wake: Arc<tokio::sync::Notify>,
    copy_file: PathBuf,
    /// `at` of the copy and the host it is of.
    copy: parking_lot::Mutex<Option<(String, i64)>>,
    heard: parking_lot::Mutex<Heard>,
    /// What each host's copy was made of.
    sent: parking_lot::Mutex<HashMap<String, Bundle>>,
    looked: parking_lot::Mutex<Option<Instant>>,
    /// What keeps the move that is under way.
    error: parking_lot::Mutex<Option<String>>,
}

impl Moving {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let copy_file = data_dir.join("improver-copy.json");
        let copy = read_copy(&copy_file).map(|c| (c.host_id, c.at));
        Self {
            gate: tokio::sync::RwLock::new(()),
            wake: Arc::default(),
            copy_file,
            copy: parking_lot::Mutex::new(copy),
            heard: parking_lot::Mutex::new(Heard { since: Instant::now(), clock: now_ms(), hosts: HashSet::new() }),
            sent: parking_lot::Mutex::new(HashMap::new()),
            looked: parking_lot::Mutex::new(None),
            error: parking_lot::Mutex::new(None),
        }
    }

    /// While the result is kept it does not leave.
    pub(super) async fn stay(&self) -> RwLockReadGuard<'_, ()> {
        self.gate.read().await
    }
}

fn read_copy(file: &Path) -> Option<Copy> {
    read_json(file).unwrap_or_else(|err| {
        tracing::warn!(file = %file.display(), %err, "unreadable copy of the Improver's data");
        None
    })
}

/// How an agent that comes from another host is set up.
#[derive(Default)]
pub(super) struct Arrival {
    pub id: String,
    pub agent_ids: Vec<String>,
    pub round: Option<ImproverRound>,
    pub visit: Option<ImproverVisit>,
    pub name: Option<String>,
    /// For the chat, and for its first prompt.
    pub notice: String,
    pub note: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartParams {
    id: String,
    /// Of the host it comes from.
    host_name: String,
    bundle: Bundle,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct BundleParams {
    host_name: String,
    bundle: Bundle,
}

#[derive(Deserialize)]
struct HostsParams {
    model: Option<String>,
}

/// What a host says about itself (`improver.candidate`).
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CandidateState {
    /// Its linked hosts.
    linked: Vec<String>,
    #[serde(default)]
    unavailable: Option<String>,
    history: LoadHistory,
}

/// `improver.start`, `improver.merge`: what the host has now.
#[derive(Serialize, Deserialize)]
struct Has {
    ids: Vec<String>,
    /// The Improver there, which this host follows from now on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    role: Option<FleetRole>,
}

/// `text` with a full stop.
fn sentence(text: &str) -> String {
    if text.ends_with('.') { text.to_owned() } else { format!("{text}.") }
}

fn unreachable(err: &ApiError) -> bool {
    matches!(err.code.as_str(), "unavailable" | "not_found")
}

fn too_old(err: &ApiError) -> bool {
    err.code == "unknown_method"
}

impl Agents {
    pub(super) async fn improver_moving_method(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        match method {
            "improver.hosts" => {
                let HostsParams { model } = params(if p.is_null() { json!({}) } else { p })?;
                ok(self.improver_hosts(model).await?)
            }
            "improver.take" => {
                self.require_user(Lead::Improver)?;
                self.improver_take().await?;
                ok(self.improver_state())
            }
            "improver.candidate" => {
                self.calling_peer()?;
                let HostsParams { model } = params(p)?;
                ok(self.improver_candidate(model.as_deref()).await?)
            }
            "improver.keep" => {
                self.improver_keep(params(p)?)?;
                Ok(json!({}))
            }
            "improver.start" => ok(self.improver_started_here(params(p)?).await?),
            _ => ok(self.improver_merge(params(p)?).await?),
        }
    }

    // ─── what is known ────────────────────────────────────────────────────────────────────

    pub(super) fn improver_move(&self) -> Option<ImproverMove> {
        let error = self.improver_moving.error.lock().clone();
        if let Some(h) = self.improver.lock().handover() {
            let state = if h.bundle.is_some() { ImproverMoveState::Paused } else { ImproverMoveState::Returning };
            return Some(ImproverMove { host_id: h.host_id.clone(), host_name: h.host_name.clone(), state, error });
        }
        let next = self.improver_store.lock().present()?.next.clone()?;
        Some(ImproverMove { host_id: next.host_id, host_name: next.host_name, state: ImproverMoveState::Waiting, error })
    }

    /// The host whose Improver this host has a copy of, and when it got it.
    pub(crate) fn improver_copy_from(&self) -> Option<(String, i64)> {
        self.improver_moving.copy.lock().clone()
    }

    pub(crate) fn improver_drop_copy(&self) {
        if self.improver_moving.copy.lock().take().is_some()
            && let Err(err) = std::fs::remove_file(&self.improver_moving.copy_file)
        {
            tracing::warn!(%err, "could not delete the copy of the Improver's data");
        }
    }

    /// The feed as this host has it: its own, else the copy of one that is on another host.
    pub(super) fn improver_feed(&self, limit: usize, until: Option<&str>) -> ImproverFeed {
        {
            let store = self.improver_store.lock();
            if let Some(home) = store.present() {
                return super::store::feed(store.entries(), home.visit, limit, until, now_ms());
            }
        }
        match read_copy(&self.improver_moving.copy_file) {
            Some(c) => ImproverFeed {
                copy: Some(FeedCopy { host_id: c.host_id, host_name: c.host_name, at: c.at }),
                ..super::store::feed(c.bundle.entries, c.bundle.visit, limit, until, now_ms())
            },
            None => super::store::feed(Entries::default(), None, limit, until, now_ms()),
        }
    }

    /// What the costs of an Improver elsewhere are added up from, as the copy knows it.
    pub(super) fn improver_copied(&self) -> Option<Spent> {
        let Bundle { agent_ids, round, entries, .. } = read_copy(&self.improver_moving.copy_file)?.bundle;
        // The round may have been on yet another host.
        Some(Spent { agent_ids, round, moved_at: Some(i64::MAX), findings: entries.into_findings() })
    }

    fn improver_problem(&self, error: Option<String>) {
        let changed = std::mem::replace(&mut *self.improver_moving.error.lock(), error.clone()) != error;
        if changed {
            self.emitter.emit(events::IMPROVER_UPDATED, &self.improver_state());
        }
    }

    pub(crate) fn improver_wake(&self) {
        self.improver_moving.wake.notify_one();
    }

    /// The Improver this host has, on or off: the term it has here.
    fn improver_seat(&self) -> Option<ImproverSeat> {
        self.improver_store.lock().present()?.seat.clone()
    }

    /// The highest term this host has heard of for `line`.
    fn improver_term(&self, line: &str) -> u32 {
        let role = self.improver.lock().role().and_then(|r| r.seat.clone());
        let handover = self.improver.lock().handover().and_then(|h| h.bundle.as_ref().map(|b| b.seat.clone()));
        let home = self.improver_store.lock().home.as_ref().and_then(|h| h.seat.clone());
        [role, handover, home].into_iter().flatten().filter(|s| s.line == line).map(|s| s.term).max().unwrap_or_default()
    }

    /// The link to `host` changed.
    pub(crate) fn improver_link(&self, host: &HostInfo) {
        if host.online {
            self.improver_wake();
        }
    }

    // ─── before it begins anything ────────────────────────────────────────────────────────

    /// Before agent `id` begins something, if it is an Improver of this host: whether it still is
    /// the one. Every linked host is asked whether it took over; while one has not said so since this
    /// host started or woke up, this waits (`wait`, two minutes at most), else refuses. Keep the result until it began.
    pub(crate) async fn improver_may_run(&self, id: &str, wait: bool) -> ApiResult<Option<RwLockReadGuard<'_, ()>>> {
        if !self.improver_store.lock().home.as_ref().is_some_and(|h| h.agent_ids.iter().any(|a| a == id)) {
            return Ok(None);
        }
        loop {
            if !self.is_improver(id) {
                // An archived one is refused as such.
                let archived = self.get(id)?.state.lock().life == Life::Stopped;
                return if archived { Ok(None) } else { Err(ApiError::conflict(self.improver_elsewhere())) };
            }
            let Some(host) = self.improver_unsure().await else {
                let guard = self.improver_moving.gate.read().await;
                if self.is_improver(id) {
                    return Ok(Some(guard));
                }
                continue;
            };
            if !wait {
                return Err(ApiError::unavailable(format!(
                    "the Improver may have gone on on {host}, which does not answer yet. Coocoo waits up to two minutes for it; try again then"
                )));
            }
            tokio::time::sleep(RETRY).await;
        }
    }

    fn improver_elsewhere(&self) -> String {
        let known = self.improver.lock().role().map(|r| r.host_name.clone());
        known.or_else(|| Some(self.improver_move()?.host_name)).map_or_else(|| "the Improver is switched off".to_owned(), |name| format!("the Improver is not here any more, it goes on on {name}"))
    }

    /// Ask the linked hosts whether the Improver went on elsewhere, and end it here if so. A host
    /// that may still have something to say.
    async fn improver_unsure(&self) -> Option<String> {
        let (_, hosts) = self.linked_hosts().await.ok()?;
        let orch = self.orch().ok()?;
        self.improver_moving.heard.lock().check(now_ms());
        let mut asked = tokio::task::JoinSet::new();
        for host in hosts {
            let orch = orch.clone();
            asked.spawn(async move {
                let answered = if host.online {
                    let call = orch.call(Some(host.id.clone()), "improver.get".to_owned(), Value::Null);
                    match tokio::time::timeout(ASK, call).await {
                        Ok(Ok(state)) => Some(state),
                        Ok(Err(err)) if !unreachable(&err) => Some(Value::Null),
                        _ => None,
                    }
                } else {
                    None
                };
                (host, answered)
            });
        }
        let mut unsure = None;
        while let Some(Ok((host, answer))) = asked.join_next().await {
            if let Some(state) = answer {
                self.improver_moving.heard.lock().hosts.insert(host.id.clone());
                self.improver_passed_on(&host.id, &host.name, &state);
                continue;
            }
            if self.improver_moving.heard.lock().waits_for(&host.id) {
                unsure = Some(host.name);
            }
        }
        unsure
    }

    /// `state` (`improver.get`) of a linked host: whether it knows this Improver with a higher term,
    /// which ends it here at once; what it has goes there.
    pub(crate) fn improver_passed_on(&self, host: &str, host_name: &str, state: &Value) -> bool {
        let Ok(state) = serde_json::from_value::<ImproverState>(state.clone()) else { return false };
        let Some(mine) = self.improver_seat() else { return false };
        if let Some(role) = state.role
            && role.host_id != self.host_id()
            && role.seat.as_ref().is_some_and(|s| s.outranks(&role.host_id, &mine, self.host_id()))
        {
            let (id, name) = (role.host_id.clone(), role.host_name.clone());
            return self.improver_yield(&id, &name, Some(role));
        }
        // Switched off there since.
        let off = state.home.and_then(|h| h.seat).is_some_and(|s| s.outranks(host, &mine, self.host_id()));
        off && self.improver_yield(host, host_name, None)
    }

    /// It has a higher term on `host`: over here, and what is here goes there.
    fn improver_yield(&self, host: &str, host_name: &str, role: Option<FleetRole>) -> bool {
        let before = self.improver.lock().handover().cloned();
        let handover = match before {
            // The one this host sent it to: it asks for a confirmation as before.
            Some(h) if h.host_id == host => h,
            _ => Handover { id: new_id(), host_id: host.to_owned(), host_name: host_name.to_owned(), bundle: None },
        };
        if let Err(err) = self.store_lead(Lead::Improver, role, Some(handover)) {
            tracing::error!(%err, "could not save that the Improver went on elsewhere");
            return false;
        }
        self.improver_wake();
        true
    }

    /// `improver.join` of a linked host's: `true` when there is nothing left to record.
    pub(crate) fn improver_joined(&self, role: &FleetRole) -> ApiResult<bool> {
        let Some(seat) = &role.seat else { return Ok(false) };
        if let Some(mine) = self.improver_seat()
            && mine.line == seat.line
        {
            // Else the answer tells it that it is out of date.
            return Ok(!seat.outranks(&role.host_id, &mine, self.host_id()) || self.improver_yield(&role.host_id, &role.host_name, Some(role.clone())));
        }
        let known = self.improver.lock().role().cloned();
        if let Some(known) = known
            && known.seat.as_ref().is_some_and(|k| seat.outranks(&role.host_id, k, &known.host_id))
        {
            self.store_role(Lead::Improver, Some(role.clone()))?;
            return Ok(true);
        }
        Ok(false)
    }

    // ─── what goes along ──────────────────────────────────────────────────────────────────

    /// All that belongs to the Improver of this host, on or off.
    async fn improver_bundle(&self) -> ApiResult<Bundle> {
        let missing = || ApiError::conflict("there is no Improver on this host");
        let (home, entries) = {
            let store = self.improver_store.lock();
            (store.present().cloned().ok_or_else(missing)?, store.entries())
        };
        let c = self.coordinator(&home.project_id)?;
        let rules = self.coordinator_rules(&home.project_id).await?.text;
        let agent = self.get(&c.agent_id).ok();
        let said = match &agent {
            Some(agent) => {
                let (path, tail) = {
                    let tl = agent.timeline.lock();
                    (tl.path().to_owned(), tl.tail())
                };
                let tasks = tokio::task::spawn_blocking(move || crate::handoff::tasks(crate::timeline::whole(&path, tail))).await.map_err(ApiError::internal)?;
                tasks.into_iter().rev().find_map(|t| t.answer)
            }
            None => None,
        };
        let summary = agent.map(|a| a.summary());
        Ok(Bundle {
            seat: home.seat.unwrap_or_else(|| ImproverSeat { line: new_id(), term: 0 }),
            mode: home.mode,
            host: home.host,
            agent_ids: home.agent_ids,
            round: home.round,
            visit: home.visit,
            times: std::iter::once(c.time).chain(c.more_times).collect(),
            timezone: c.timezone,
            model: summary.as_ref().and_then(|s| s.model.clone()),
            thinking: summary.as_ref().and_then(|s| s.thinking.clone()),
            name: summary.map(|s| s.title).filter(|t| t != PROJECT_NAME),
            rules,
            said,
            entries,
        })
    }

    /// That of one that is switched on for the first time.
    fn improver_new_bundle(&self) -> Bundle {
        Bundle {
            seat: ImproverSeat { line: new_id(), term: 0 },
            mode: ImproverMode::default(),
            host: None,
            agent_ids: Vec::new(),
            round: None,
            visit: None,
            times: DEFAULT_TIMES.map(str::to_owned).to_vec(),
            timezone: cron::host_zone(),
            model: None,
            thinking: None,
            name: None,
            rules: String::new(),
            said: None,
            entries: Entries::default(),
        }
    }

    /// Set it up here with what `bundle` brings, from `from` (a host's name). The caller holds
    /// `fleet_setup`.
    async fn improver_arrive(self: &Arc<Self>, id: String, bundle: Bundle, from: &str, notice: String) -> ApiResult<()> {
        let Bundle { seat, mode, host, agent_ids, round, visit, times, timezone, model, thinking, name, rules, said, entries } = bundle;
        let home = self.improver_store.lock().home.clone();
        let project = self.improver_project(home.as_ref()).await?;
        if !rules.is_empty() || self.coordinator_rules(&project.id).await?.exists {
            let _one = self.rules_io.lock().await;
            self.write_rules(&project, rules).await?;
        }
        self.improver_store.lock().import(entries)?;
        let note = agent_ids.last().map(|before| {
            let about = format!(
                "you are the Improver, which ran on {from} until now and goes on on this host. Your findings, posts, orders and rules came along (coocoo_improver `overview`, `.coocoo/coordinator.md`); other files of your folder there and that chat did not. Its agent id there is {before}."
            );
            crate::handoff::successor(&about, said.as_deref())
        });
        let set = ImproverSetParams {
            enabled: Some(true),
            mode: Some(mode),
            times: Some(times),
            timezone: Some(timezone),
            model,
            thinking,
            host: None,
        };
        Box::pin(self.improver_on(set, host, seat, Some(Arrival { id, agent_ids, round, visit, name, notice, note }))).await
    }

    // ─── hosts to choose from ─────────────────────────────────────────────────────────────

    async fn improver_candidate(&self, model: Option<&str>) -> ApiResult<CandidateState> {
        let history = serde_json::from_value(self.orch()?.call(None, "stats.history".to_owned(), Value::Null).await?)?;
        let (_, linked) = self.linked_hosts().await?;
        let model = model.map(str::trim).filter(|m| !m.is_empty());
        let unavailable = match model {
            Some(model) => match self.improver_offers(model).await {
                Ok(true) => None,
                Ok(false) => Some(format!("the model {model} is not available there")),
                Err(err) => Some(format!("its models cannot be read: {}", err.message)),
            },
            None => None,
        };
        Ok(CandidateState { linked: linked.into_iter().map(|h| h.id).collect(), unavailable, history })
    }

    async fn improver_offers(&self, model: &str) -> ApiResult<bool> {
        Ok(self.models().await?.iter().any(|m| model.split_once('/') == Some((&m.provider, &m.id))))
    }

    /// This host and the linked ones (`only`: that linked one), with their values where they gave some.
    async fn improver_candidates(&self, model: Option<&str>, only: Option<&str>) -> ApiResult<Vec<(ImproverHost, Option<LoadHistory>)>> {
        let (me, linked) = self.linked_hosts().await?;
        let own_name = me.map_or_else(|| self.host_id().to_owned(), |h| h.name);
        let orch = self.orch()?;
        let mut asked = tokio::task::JoinSet::new();
        for (at, host) in linked.into_iter().filter(|h| only.is_none_or(|only| h.id == only)).enumerate() {
            let (orch, model, me, own_name) = (orch.clone(), model.map(str::to_owned), self.host_id().to_owned(), own_name.clone());
            asked.spawn(async move {
                let offer = |unavailable: Option<String>, history| (at, (ImproverHost { host_id: host.id.clone(), name: host.name.clone(), unavailable, load: None }, history));
                if !host.online {
                    return offer(Some("offline".to_owned()), None);
                }
                let answer = orch.call(Some(host.id.clone()), "improver.candidate".to_owned(), json!({ "model": model })).await;
                match answer.and_then(|v| serde_json::from_value::<CandidateState>(v).map_err(ApiError::from)) {
                    Ok(c) if !c.linked.contains(&me) => {
                        offer(Some(format!("{own_name} is not linked there, so the Improver would not see it: add it on {}", host.name)), Some(c.history))
                    }
                    Ok(c) => offer(c.unavailable, Some(c.history)),
                    Err(err) if too_old(&err) => {
                        let version = host.version.as_deref().map(|v| format!(" ({v})")).unwrap_or_default();
                        offer(Some(format!("its Coocoo{version} is too old for the Improver, update it there")), None)
                    }
                    Err(err) => offer(Some(err.message), None),
                }
            });
        }
        let mut all = Vec::new();
        if only.is_none() {
            let own = self.improver_candidate(model).await?;
            all.push((0, (ImproverHost { host_id: self.host_id().to_owned(), name: own_name, unavailable: own.unavailable, load: None }, Some(own.history))));
        }
        while let Some(Ok((at, host))) = asked.join_next().await {
            all.push((at + 1, host));
        }
        all.sort_by_key(|(at, _)| *at);
        Ok(all.into_iter().map(|(_, host)| host).collect())
    }

    /// The best host as of now, and whether that is a reason to move.
    fn improver_best(&self, all: &[(ImproverHost, Option<LoadHistory>)]) -> Option<(HostChoice, bool)> {
        let able: Vec<Candidate> = all
            .iter()
            .filter(|(host, _)| host.unavailable.is_none())
            .filter_map(|(host, history)| Some(Candidate { host_id: host.host_id.clone(), name: host.name.clone(), history: history.clone()? }))
            .collect();
        if self.improver_runs_here() {
            // The rest after a move is for what goes on by itself: who picks it now gets the best.
            let moved_at = self.improver_store.lock().present().filter(|h| h.host.as_deref() == Some(AUTOMATIC)).and_then(|h| h.moved_at);
            if let Some(best) = choice::better(&able, self.host_id(), moved_at, now_ms()) {
                return Some(best);
            }
        }
        choice::pick(&able).map(|best| (best, true))
    }

    async fn improver_hosts(&self, model: Option<String>) -> ApiResult<ImproverHosts> {
        let all = self.improver_candidates(model.as_deref(), None).await?;
        let automatic = self.improver_best(&all).map(|(choice, _)| choice);
        let measured: Vec<Candidate> = all
            .iter()
            .filter_map(|(host, history)| Some(Candidate { host_id: host.host_id.clone(), name: host.name.clone(), history: history.clone()? }))
            .collect();
        let mut values: HashMap<String, String> = measured.iter().map(|c| c.host_id.clone()).zip(choice::values(&measured)).collect();
        let hosts = all.into_iter().map(|(host, _)| ImproverHost { load: values.remove(&host.host_id), ..host }).collect();
        Ok(ImproverHosts { hosts, automatic })
    }

    fn improver_runs_here(&self) -> bool {
        self.improver.lock().role().is_some_and(|r| r.host_id == self.host_id())
    }

    /// Where it should run, as `wanted` ([`AUTOMATIC`] or a host id) says; `None`: here.
    pub(super) async fn improver_target(&self, wanted: &str, model: Option<&str>) -> ApiResult<Option<HostChoice>> {
        if wanted == self.host_id() {
            return Ok(None);
        }
        let all = self.improver_candidates(model, Some(wanted).filter(|w| *w != AUTOMATIC)).await?;
        if wanted == AUTOMATIC {
            let nowhere = || ApiError::conflict("no host is available for the Improver; Settings shows why");
            return Ok(Some(self.improver_best(&all).ok_or_else(nowhere)?.0).filter(|c| c.host_id != self.host_id()));
        }
        let (host, _) = all.into_iter().find(|(h, _)| h.host_id == wanted).ok_or_else(|| ApiError::invalid(format!("no host `{wanted}` is linked here")))?;
        if let Some(why) = host.unavailable {
            return Err(ApiError::conflict(format!("the Improver cannot run on {}: {why}", host.name)));
        }
        Ok(Some(HostChoice { host_id: host.host_id, host_name: host.name, why: "the user chose this host".to_owned() }))
    }

    // ─── leaving ──────────────────────────────────────────────────────────────────────────

    /// Switch it on on another host right away: it is off here.
    pub(super) async fn improver_send_off(self: &Arc<Self>, p: ImproverSetParams, to: HostChoice, host: Option<String>) -> ApiResult<()> {
        let _gate = self.improver_moving.gate.write().await;
        let mut bundle = if self.improver_seat().is_some() { self.improver_bundle().await? } else { self.improver_new_bundle() };
        bundle.host = host;
        bundle.mode = p.mode.unwrap_or(bundle.mode);
        if let Some(times) = p.times {
            bundle.times = clean_times(&times)?;
        }
        if let Some(zone) = p.timezone {
            cron::zone(&zone).map_err(ApiError::invalid)?;
            bundle.timezone = zone;
        }
        bundle.model = p.model.or(bundle.model);
        bundle.thinking = p.thinking.or(bundle.thinking);
        self.improver_leave(bundle, to.host_id, to.host_name, &to.why).await
    }

    /// It is over here, in one write; then `to` gets it. The caller holds `fleet_setup`, and `gate`
    /// while it is on.
    async fn improver_leave(self: &Arc<Self>, mut bundle: Bundle, to: String, to_name: String, why: &str) -> ApiResult<()> {
        bundle.seat.term = bundle.seat.term.max(self.improver_term(&bundle.seat.line)) + 1;
        let handover = Handover { id: new_id(), host_id: to, host_name: to_name.clone(), bundle: Some(bundle) };
        let was_on = self.improver_runs_here();
        self.store_lead(Lead::Improver, None, Some(handover))?;
        self.improver_retire(&format!("Moved to {to_name}: {} It goes on there; this chat stays as it is.", sentence(why)), false).await;
        self.improver_deliver(Some(was_on)).await
    }

    /// Its agent here is archived; its project and chat stay. `stop`: agents it started are stopped.
    async fn improver_retire(self: &Arc<Self>, notice: &str, stop: bool) {
        let project = self.improver_store.lock().home.as_ref().map(|h| h.project_id.clone());
        let Some(agent) = project.and_then(|p| self.coordinator(&p).ok()).and_then(|c| self.get(&c.agent_id).ok()) else { return };
        if agent.state.lock().life == Life::Stopped {
            return;
        }
        if let Err(err) = self.improver_archive(&agent, notice, stop.then_some("Stopped: the Improver that started this agent goes on on another host")).await {
            tracing::warn!(agent = %agent.id, %err, "could not archive the Improver that went to another host");
        }
    }

    /// Bring the other host what is on its way to it. `Err` only when that is settled: refused, and
    /// back on here. `first`: the first try, so nobody else can have started it; whether it was on.
    async fn improver_deliver(self: &Arc<Self>, first: Option<bool>) -> ApiResult<()> {
        let Some(h) = self.improver.lock().handover().cloned() else { return Ok(()) };
        let (me, _) = self.linked_hosts().await?;
        let host_name = me.map_or_else(|| self.host_id().to_owned(), |m| m.name);
        let (method, bundle) = match &h.bundle {
            Some(bundle) => ("improver.start", bundle.clone()),
            // First switched on elsewhere: nothing was ever here.
            None if self.improver_seat().is_none() => return self.improver_done(None),
            None => ("improver.merge", self.improver_bundle().await?),
        };
        let call = json!({ "id": h.id, "hostName": host_name, "bundle": bundle });
        let answer = match tokio::time::timeout(PART, self.orch()?.call(Some(h.host_id.clone()), method.to_owned(), call)).await {
            Ok(answer) => answer.and_then(|v| Ok(serde_json::from_value::<Has>(v)?)),
            Err(_) => Err(ApiError::unavailable(format!("{} does not answer", h.host_name))),
        };
        match answer {
            Ok(has) => {
                let missing = bundle.entries.ids().into_iter().filter(|id| !has.ids.iter().any(|x| x == id)).count();
                if missing > 0 {
                    self.improver_problem(Some(format!("{missing} entries are missing on {}", h.host_name)));
                    return Ok(());
                }
                self.improver_done(has.role.filter(|r| r.host_id == h.host_id))
            }
            Err(err) if first.is_some() && !unreachable(&err) && err.code != "internal" => {
                let why = format!("{} refused it: {}", h.host_name, err.message);
                let mut bundle = bundle;
                bundle.seat.term += 1;
                // Where it was wanted, it is not.
                if bundle.host.as_deref() == Some(h.host_id.as_str()) {
                    bundle.host = None;
                }
                if first == Some(true) {
                    self.improver_wake_agent().await;
                    self.improver_arrive(new_id(), bundle, &host_name, format!("Back on here: {}", sentence(&why))).await?;
                } else {
                    self.store_lead(Lead::Improver, None, None)?;
                }
                Err(ApiError::conflict(why))
            }
            Err(err) => {
                // A third host may have taken over meanwhile, which that one knows.
                if !unreachable(&err)
                    && let Ok(state) = self.orch()?.call(Some(h.host_id.clone()), "improver.get".to_owned(), Value::Null).await
                {
                    self.improver_passed_on(&h.host_id, &h.host_name, &state);
                }
                self.improver_problem(Some(err.message));
                Ok(())
            }
        }
    }

    /// The agent it was here goes on.
    async fn improver_wake_agent(&self) {
        let project = self.improver_store.lock().home.as_ref().map(|h| h.project_id.clone());
        if let Some(project) = project {
            self.wake_archived(&project).await;
        }
    }

    /// The other host has everything; `there`: the Improver on it, unless this host has heard since.
    fn improver_done(&self, there: Option<FleetRole>) -> ApiResult<()> {
        let known = self.improver.lock().role().cloned();
        let role = known.or(there);
        self.improver_store.lock().give_up()?;
        *self.improver_moving.error.lock() = None;
        self.store_lead(Lead::Improver, role, None)
    }

    /// Nothing is under way in its chat, and nothing it waits for.
    fn improver_idle(&self) -> bool {
        let Some(agent) = self.improver.lock().role().map(|r| r.agent_id.clone()).and_then(|id| self.get(&id).ok()) else { return false };
        let st = agent.state.lock();
        st.quiet() && st.awaiting.is_empty() && st.reports.is_empty() && !self.on_round(&agent.id)
    }

    /// Go to [`ImproverHome::next`] if its work is done. The caller holds `fleet_setup`.
    pub(super) async fn improver_try_leave(self: &Arc<Self>) -> ApiResult<()> {
        let Some(next) = self.improver_store.lock().present().and_then(|h| h.next.clone()) else { return Ok(()) };
        if !self.improver_runs_here() || !self.improver_idle() {
            return Ok(());
        }
        let mut bundle = self.improver_bundle().await?;
        bundle.model = next.model.clone().or(bundle.model);
        bundle.thinking = next.thinking.clone().or(bundle.thinking);
        // It may have changed since it was chosen.
        if let Err(err) = self.improver_target(&next.host_id, bundle.model.as_deref()).await {
            self.improver_problem(Some(err.message));
            return Ok(());
        }
        let gate = self.improver_moving.gate.write().await;
        if !self.improver_idle() {
            return Ok(());
        }
        // What was written while the hosts were asked.
        let bundle = Bundle { model: bundle.model, thinking: bundle.thinking, ..self.improver_bundle().await? };
        let left = self.improver_leave(bundle, next.host_id, next.host_name, &next.why).await;
        drop(gate);
        left
    }

    // ─── arriving ─────────────────────────────────────────────────────────────────────────

    /// `improver.start`: a linked host ended the Improver it had, which goes on here.
    async fn improver_started_here(self: &Arc<Self>, p: StartParams) -> ApiResult<Has> {
        let peer = self.calling_peer()?;
        let StartParams { id, host_name, bundle } = p;
        let _setup = self.fleet_setup.lock().await;
        self.refuse_while_draining()?;
        let arrived = self.improver_store.lock().home.as_ref().is_some_and(|h| h.arrival.as_deref() == Some(id.as_str()));
        if arrived {
            // It may be on yet another host by now, with all of it.
            let gone = self.improver_seat().is_none();
            return Ok(if gone { Has { ids: bundle.entries.ids().into_iter().map(str::to_owned).collect(), role: None } } else { self.improver_has() });
        }
        if let Some(other) = self.improver.lock().role().cloned().filter(|r| r.host_id != peer) {
            let same = other.seat.as_ref().is_some_and(|s| bundle.seat.outranks(self.host_id(), s, &other.host_id));
            if !same {
                return Err(ApiError::conflict(format!("the Improver of {} is known here", other.host_name)));
            }
        }
        let leaving = self.improver.lock().handover().is_some();
        if leaving || self.improver_term(&bundle.seat.line) >= bundle.seat.term {
            return Err(ApiError::conflict("the Improver went on elsewhere meanwhile"));
        }
        if let Some(model) = &bundle.model
            && !self.improver_offers(model).await?
        {
            return Err(ApiError::invalid(format!("the model {model} is not available there")));
        }
        let came = bundle.entries.counted();
        let notice = if bundle.agent_ids.is_empty() { format!("Switched on by the user on {host_name}.") } else { format!("Came from {host_name}, with {came}.") };
        self.improver_arrive(id, bundle, &host_name, notice).await?;
        let me = self.clone();
        self.handle().spawn(async move { me.sync_hosts(Lead::Improver).await });
        Ok(self.improver_has())
    }

    fn improver_has(&self) -> Has {
        let ids = self.improver_store.lock().entries().ids().into_iter().map(str::to_owned).collect();
        Has { ids, role: self.improver.lock().role().filter(|r| r.host_id == self.host_id()).cloned() }
    }

    /// `improver.merge`: the calling host had this Improver before a takeover; its entries join
    /// the ones here.
    async fn improver_merge(self: &Arc<Self>, p: BundleParams) -> ApiResult<Has> {
        let peer = self.calling_peer()?;
        let _setup = self.fleet_setup.lock().await;
        let BundleParams { host_name, bundle } = p;
        let mine = self.improver_seat().filter(|s| s.outranks(self.host_id(), &bundle.seat, &peer));
        if mine.is_none() {
            return Err(ApiError::conflict("the Improver is not here"));
        }
        let counted = bundle.entries.counted();
        let home = {
            let mut store = self.improver_store.lock();
            store.import(bundle.entries)?;
            let mut home = store.present().cloned().ok_or_else(|| ApiError::conflict("the Improver is not here"))?;
            // Those of before it came here, for its costs; the latest stays last.
            home.visit = home.visit.into_iter().chain(bundle.visit).max_by_key(|v| v.last);
            let before: Vec<String> = bundle.agent_ids.into_iter().filter(|id| !home.agent_ids.contains(id)).collect();
            home.agent_ids.splice(0..0, before);
            store.set_home(home.clone())?;
            home
        };
        if self.improver_rule_apply()? {
            let me = self.clone();
            self.handle().spawn(async move { me.sync_hosts(Lead::Improver).await });
        }
        let rules = self.coordinator_rules(&home.project_id).await?.text;
        let differ = if rules.trim() == bundle.rules.trim() { "" } else { " The rules there were changed since the copy this host started with; the ones here count, the others stay in its folder there." };
        if let Some(agent) = self.coordinator(&home.project_id).ok().and_then(|c| self.get(&c.agent_id).ok()) {
            self.push_item(&agent, ItemKind::Notice, format!("{host_name} is back and stepped down. It brought {counted}; nothing was replaced by something older.{differ}")).await;
        }
        self.emitter.emit(events::IMPROVER_UPDATED, &self.improver_state());
        self.improver_wake();
        Ok(self.improver_has())
    }

    // ─── when its host is gone ────────────────────────────────────────────────────────────

    /// `improver.keep`: the copy of a linked host's Improver.
    fn improver_keep(&self, p: BundleParams) -> ApiResult<()> {
        let peer = self.calling_peer()?;
        if !self.improver.lock().role().is_some_and(|r| r.host_id == peer && r.seat.as_ref() == Some(&p.bundle.seat)) {
            return Err(forbidden("this host does not follow that Improver"));
        }
        let copy = Copy { host_id: peer.clone(), host_name: p.host_name, at: now_ms(), bundle: p.bundle };
        write_json_atomic(&self.improver_moving.copy_file, &copy)?;
        let first = self.improver_moving.copy.lock().replace((peer, copy.at)).is_none();
        if first {
            self.emitter.emit(events::IMPROVER_UPDATED, &self.improver_state());
        }
        Ok(())
    }

    /// Bring the copies of the linked hosts up to date.
    async fn improver_copy_out(&self) {
        let Ok(bundle) = self.improver_bundle().await else { return };
        let joined: Vec<String> = self.lead_state(Lead::Improver).hosts.into_iter().filter(|h| h.state == coocoo_proto::FleetReach::Joined).map(|h| h.host_id).collect();
        let (Ok(orch), Ok((me, linked))) = (self.orch(), self.linked_hosts().await) else { return };
        let host_name = me.map_or_else(|| self.host_id().to_owned(), |m| m.name);
        for host in linked.into_iter().filter(|h| h.online && joined.contains(&h.id)) {
            if self.improver_moving.sent.lock().get(&host.id) == Some(&bundle) {
                continue;
            }
            let call = orch.call(Some(host.id.clone()), "improver.keep".to_owned(), json!({ "hostName": host_name, "bundle": bundle }));
            match tokio::time::timeout(ASK, call).await {
                Ok(Ok(_)) => drop(self.improver_moving.sent.lock().insert(host.id, bundle.clone())),
                Ok(Err(err)) => tracing::debug!(host = %host.name, %err, "no copy of the Improver's data there"),
                Err(_) => {}
            }
        }
    }

    /// `improver.take`: the user has the Improver go on here although its host cannot be asked.
    async fn improver_take(self: &Arc<Self>) -> ApiResult<()> {
        let _setup = self.fleet_setup.lock().await;
        self.refuse_while_draining()?;
        if self.improver_runs_here() {
            return Err(ApiError::conflict("the Improver runs here already"));
        }
        let handover = self.improver.lock().handover().cloned();
        let (from, from_name, mut bundle, at) = match handover {
            Some(Handover { bundle: Some(bundle), host_id, host_name, .. }) => (host_id, host_name, bundle, None),
            Some(_) => return Err(ApiError::conflict("the Improver runs on another host already")),
            None => {
                let role = self.improver.lock().role().cloned().ok_or_else(|| ApiError::conflict("the Improver is switched off"))?;
                let copy = read_copy(&self.improver_moving.copy_file).filter(|c| role.seat.as_ref().is_some_and(|s| s.line == c.bundle.seat.line));
                let copy = copy.ok_or_else(|| ApiError::conflict(format!("this host has no copy of what belongs to the Improver of {}, so it cannot take over", role.host_name)))?;
                (role.host_id, role.host_name, copy.bundle, Some(copy.at))
            }
        };
        let state = tokio::time::timeout(ASK, self.orch()?.call(Some(from.clone()), "improver.get".to_owned(), Value::Null)).await;
        if let Ok(Ok(state)) = state {
            // One that was never told to start it is no obstacle.
            let theirs = serde_json::from_value::<ImproverState>(state).ok().and_then(|s| s.role).is_some_and(|r| r.host_id == from);
            if at.is_some() || theirs {
                return Err(ApiError::conflict(format!("{from_name} can be reached: choose the host in the Improver's settings, then it moves with all it has")));
            }
        }
        bundle.seat.term = bundle.seat.term.max(self.improver_term(&bundle.seat.line)) + 1;
        if bundle.host.as_deref().is_some_and(|h| h != AUTOMATIC) {
            bundle.host = Some(self.host_id().to_owned());
        }
        let mut missing = String::new();
        if let Some(model) = bundle.model.clone()
            && !self.improver_offers(&model).await.unwrap_or(true)
        {
            missing = format!(" {model} is not available here, so it uses the default model.");
            bundle.model = None;
        }
        let zone = cron::zone(&bundle.timezone).map_err(ApiError::internal)?;
        let state = at.map(|at| format!(" as of {}", cron::format_time(at, &zone))).unwrap_or_default();
        if at.is_none() {
            self.improver_wake_agent().await;
        }
        let notice = format!("Taken over from {from_name} by the user, with {}{state}. What {from_name} has beyond that comes when it is back.{missing}", bundle.entries.counted());
        self.improver_arrive(new_id(), bundle, &from_name, notice).await?;
        // What it knows is what was taken over.
        self.improver_moving.heard.lock().hosts.insert(from);
        self.sync_hosts(Lead::Improver).await;
        self.improver_wake();
        Ok(())
    }

    // ─── what goes on by itself ───────────────────────────────────────────────────────────

    /// Finish moves, keep the copies up to date and look for a better host. Asleep while there is
    /// no Improver here.
    pub(crate) fn start_improver(self: &Arc<Self>) {
        let (me, wake) = (Arc::downgrade(self), self.improver_moving.wake.clone());
        self.handle().spawn(async move {
            loop {
                let again = {
                    let Some(agents) = me.upgrade() else { return };
                    agents.improver_go_on().await
                };
                match again {
                    Some(wait) => drop(tokio::time::timeout(wait, wake.notified()).await),
                    None => wake.notified().await,
                }
            }
        });
    }

    /// When to look again; `None`: when something wakes it.
    async fn improver_go_on(self: &Arc<Self>) -> Option<Duration> {
        if self.draining.load(std::sync::atomic::Ordering::Acquire) {
            return Some(RETRY);
        }
        if self.improver.lock().handover().is_some() {
            let _setup = self.fleet_setup.lock().await;
            let Some(h) = self.improver.lock().handover().cloned() else { return Some(Duration::ZERO) };
            if h.bundle.is_none() {
                // Its turn, if it is in one, began before anybody could tell.
                let _gate = self.improver_moving.gate.write().await;
                self.improver_retire(&format!("The user had {} take over: it goes on there. This chat stays as it is.", h.host_name), true).await;
            } else {
                self.improver_retire(&format!("Moved to {}. It goes on there; this chat stays as it is.", h.host_name), false).await;
            }
            if let Err(err) = self.improver_deliver(None).await {
                tracing::warn!(%err, "the Improver's data are not on the other host yet");
            }
            return Some(if self.improver.lock().handover().is_some() { RETRY } else { Duration::ZERO });
        }
        if !self.improver_runs_here() {
            return None;
        }
        self.improver_look().await;
        if self.improver_store.lock().present().is_some_and(|h| h.next.is_some()) {
            let _setup = self.fleet_setup.lock().await;
            if let Err(err) = self.improver_try_leave().await {
                self.improver_stays(err.message);
            }
            if self.improver_store.lock().present().is_some_and(|h| h.next.is_some()) {
                return Some(RETRY);
            }
            return Some(Duration::ZERO);
        }
        self.improver_copy_out().await;
        Some(REFRESH)
    }

    /// The host it was to go to refused it.
    fn improver_stays(&self, why: String) {
        tracing::warn!(%why, "the Improver stays where it is");
        self.improver_problem(Some(why));
    }

    /// With [`AUTOMATIC`], once an hour: whether another host is clearly better.
    async fn improver_look(&self) {
        let home = self.improver_store.lock().present().cloned();
        let Some(home) = home.filter(|h| h.host.as_deref() == Some(AUTOMATIC) && h.next.is_none()) else { return };
        if self.improver_moving.looked.lock().is_some_and(|at| at.elapsed() < LOOK) {
            return;
        }
        // Right after a start the links are not up yet; each wakes this when it is.
        let early = self.improver_moving.heard.lock().since.elapsed() < GRACE;
        if early && self.linked_hosts().await.is_ok_and(|(_, linked)| linked.iter().any(|h| !h.online)) {
            return;
        }
        *self.improver_moving.looked.lock() = Some(Instant::now());
        let model = self.coordinator(&home.project_id).ok().and_then(|c| self.summary(&c.agent_id)).and_then(|s| s.model);
        let Ok(Some(to)) = self.improver_target(AUTOMATIC, model.as_deref()).await else { return };
        let mut store = self.improver_store.lock();
        // Changed by the user meanwhile?
        if store.present() == Some(&home) {
            let next = ImproverNext { host_id: to.host_id, host_name: to.host_name, why: to.why, model: None, thinking: None };
            if let Err(err) = store.set_home(ImproverHome { next: Some(next), ..home }) {
                tracing::warn!(%err, "could not save where the Improver goes");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_host_is_waited_for_after_a_start_and_a_sleep() {
        let mut heard = Heard { since: Instant::now(), clock: 1_000_000, hosts: HashSet::new() };
        assert!(heard.waits_for("b"));
        heard.hosts.insert("b".into());
        heard.check(1_001_000);
        assert!(!heard.waits_for("b"), "it said so");
        // Eight hours went by, and no time awake.
        heard.check(1_000_000 + 8 * 3_600_000);
        assert!(heard.waits_for("b"), "it may have taken over in the night");
        if let Some(long_ago) = Instant::now().checked_sub(GRACE) {
            heard.since = long_ago;
            assert!(!heard.waits_for("c"), "one that is gone keeps nobody");
        }
    }
}
