//! Exhausted quota: a provider's limit whose end is known pauses agents instead of failing them.
//! The rules are in `docs/PROTOCOL.md`, “Exhausted quota”.
//!
//! - A [`Lock`] is a limit of this host, kept in `quota.json`. omp says so only when none of its
//!   logins for the model is free, so the host is right to start nothing else on it.
//! - An agent it holds back has `AgentSummary.paused` ([`State::hold`], [`Agents::limit_hit`]).
//!   Which agents go on is asked of the locks each time ([`Agents::quota_tick`]), so nothing depends
//!   on a process or on the daemon that saw the limit.
//! - When its time is over a lock is only [`Lock::trying`]: the first agent that goes on shows
//!   whether the limit is, the others follow at a distance.
//! - The quota's mutex is never held while another lock is taken.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use coocoo_proto::util::{now_ms, read_json, write_json_atomic};
use coocoo_proto::{AgentPause, AgentSummary, ApiError, ApiResult, ItemKind, QuotaEvent, events};
use omp_rpc::{Client, PromptStatus};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::Agents;
use crate::state::{Agent, Delivery, Life, PendingPrompt, State};
use crate::usage::{self, Login, draws_from};

/// After the provider's time, as it rounds.
const MARGIN: i64 = 2_000;
/// Between two agents that go on; after the first one it is known by then whether the limit is over.
const STAGGER: i64 = 10_000;
/// How often omp is asked for a free login while a limit lasts.
const CHECK_EVERY: i64 = 300_000;
/// The user is told of a limit that lasts at least this long (omp itself waits as long), and again
/// when its end moves by as much.
const WORTH_TELLING: i64 = 300_000;
/// By then it is known what the limit covers, and who else it stopped.
const TELL_AFTER: i64 = 20_000;
/// The least pause when a limit was not over after all, doubled each time.
const AGAIN: i64 = 60_000;
const LONGEST_AGAIN: i64 = 1_800_000;
/// A limit whose time is over is forgotten when nobody tried it for this long.
const FORGET_AFTER: i64 = 600_000;
const MAX_SLEEP: i64 = 60_000;

/// When omp has no failed turn to retry.
const GO_ON: &str = "The model provider's limit that interrupted your turn is over. Go on where you left off. What you did before counts: do not repeat finished tool calls.";

/// What a limit covers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Reach {
    Provider,
    /// The models that draw from this quota.
    Pool(String),
    /// Not known more exactly: another model finds out by itself.
    Model,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Lock {
    provider: String,
    /// The model that ran into it, without the provider.
    model: String,
    /// `None`: being asked; until then it covers the provider.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    reach: Option<Reach>,
    since: i64,
    until: i64,
    /// Its time is over, or a login is free: whoever goes on finds out.
    #[serde(default)]
    trying: bool,
    /// It ended because of a login that running processes may not know.
    #[serde(default)]
    new_login: bool,
    /// How often it was not over after all.
    #[serde(default)]
    again: u32,
    /// The end the user was told.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    told: Option<i64>,
    /// The logins since it began, and whether they were seen used up.
    #[serde(default)]
    logins: BTreeMap<String, bool>,
    #[serde(default)]
    check_at: i64,
}

impl Lock {
    fn covers(&self, provider: &str, model: &str) -> bool {
        self.provider == provider
            && match &self.reach {
                None | Some(Reach::Provider) => true,
                Some(Reach::Pool(pool)) => draws_from(provider, model, pool),
                Some(Reach::Model) => self.model == model,
            }
    }

    fn end_at(&self) -> i64 {
        self.until + MARGIN
    }

    fn untold(&self) -> bool {
        !self.trying && self.until - self.since >= WORTH_TELLING && self.told.is_none_or(|told| (told - self.until).abs() >= WORTH_TELLING)
    }

    /// What `omp usage` says now: sharpens what the lock covers, and ends it when a login is free
    /// that was not there before or was seen used up. One that never looked used up although it is
    /// blocked proves nothing: the numbers lag behind.
    fn look(&mut self, logins: &[Login]) {
        let own = |pool: &str| draws_from(&self.provider, &self.model, pool);
        let blocked = |l: &Login| l.used_up.iter().any(|pool| pool.as_deref().is_none_or(own));
        let known = !self.logins.is_empty();
        let (mut free, mut new_login) = (false, false);
        for login in logins {
            let blocked = blocked(login);
            match self.logins.get(&login.key) {
                None if known && !blocked => new_login = true,
                Some(true) if !blocked => free = true,
                _ => {}
            }
            *self.logins.entry(login.key.clone()).or_default() |= blocked;
        }
        if matches!(self.reach, None | Some(Reach::Model)) {
            let every = |pool: Option<&String>| !logins.is_empty() && logins.iter().all(|l| l.used_up.iter().any(|p| p.is_none() || p.as_ref() == pool));
            let pools = logins.iter().flat_map(|l| &l.used_up).flatten().filter(|pool| own(pool));
            self.reach = Some(if every(None) {
                Reach::Provider
            } else if let Some(pool) = pools.into_iter().find(|pool| every(Some(pool))) {
                Reach::Pool(pool.clone())
            } else {
                Reach::Model
            });
        }
        if free || new_login {
            (self.trying, self.new_login) = (true, new_login);
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Stored {
    locks: Vec<Lock>,
    /// Scheduled runs and rounds a limit held back ([`Agents::run_held`]).
    late: BTreeSet<String>,
}

struct Locks {
    stored: Stored,
    /// No agent goes on before.
    next_go: i64,
}

impl Locks {
    /// `model` ran into a limit until `until`.
    fn hit(&mut self, provider: &str, model: &str, until: i64, now: i64) -> i64 {
        let Some(lock) = self.stored.locks.iter_mut().find(|l| l.covers(provider, model)) else {
            let (provider, model) = (provider.to_owned(), model.to_owned());
            self.stored.locks.push(Lock { provider, model, reach: None, since: now, until, trying: false, new_login: false, again: 0, told: None, logins: BTreeMap::new(), check_at: now });
            return until;
        };
        if lock.trying {
            lock.again += 1;
            let least = (AGAIN << (lock.again - 1).min(10)).min(LONGEST_AGAIN);
            (lock.trying, lock.new_login, lock.since, lock.check_at) = (false, false, now, now);
            lock.until = until.max(now + least);
            // Those there now are blocked, whatever the numbers say.
            lock.logins.clear();
        } else {
            lock.until = if lock.again == 0 { until } else { lock.until.max(until) };
        }
        lock.until
    }

    /// The limit that holds `model` back now.
    fn active(&self, provider: &str, model: &str) -> Option<&Lock> {
        self.stored.locks.iter().filter(|l| !l.trying && l.covers(provider, model)).max_by_key(|l| l.until)
    }

    /// `model` answered a request made after `asked`: the limits this proves to be over.
    fn answered(&mut self, provider: &str, model: &str, asked: i64) -> Vec<Lock> {
        let over = |l: &mut Lock| l.covers(provider, model) && (l.reach.is_some() || l.model == model) && (l.trying || asked > l.since);
        self.stored.locks.extract_if(.., over).collect()
    }

    fn look(&mut self, provider: &str, logins: &[Login]) {
        for lock in self.stored.locks.iter_mut().filter(|l| l.provider == provider && !l.trying) {
            lock.look(logins);
        }
        // One limit of the whole provider, not one per model that found it.
        if let Some(at) = self.stored.locks.iter().position(|l| l.provider == provider && !l.trying && l.reach == Some(Reach::Provider)) {
            let mut whole = self.stored.locks.remove(at);
            for other in self.stored.locks.extract_if(.., |l| l.provider == provider && !l.trying) {
                whole.until = whole.until.max(other.until);
                whole.told = whole.told.or(other.told);
            }
            self.stored.locks.push(whole);
        }
    }
}

pub(crate) struct Quota {
    file: PathBuf,
    locks: Mutex<Locks>,
    wake: tokio::sync::Notify,
    /// Tests move the clock of the limits by this.
    ahead: AtomicI64,
}

impl Quota {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("quota.json");
        let stored = read_json(&file).unwrap_or_else(|err| {
            tracing::warn!(%err, "unreadable quota.json");
            None
        });
        Self { file, locks: Mutex::new(Locks { stored: stored.unwrap_or_default(), next_go: 0 }), wake: tokio::sync::Notify::new(), ahead: AtomicI64::new(0) }
    }

    pub(crate) fn now(&self) -> i64 {
        now_ms() + self.ahead.load(Ordering::Relaxed)
    }

    /// Change the limits, and keep them.
    fn edit<R>(&self, f: impl FnOnce(&mut Locks) -> R) -> R {
        let mut locks = self.locks.lock();
        let result = f(&mut locks);
        if let Err(err) = write_json_atomic(&self.file, &locks.stored) {
            tracing::warn!(%err, "cannot save the limits of the model providers");
        }
        result
    }

    /// `model` (`provider/id`) is held back: by whom, and until when.
    fn active(&self, model: Option<&str>) -> Option<(String, i64)> {
        let (provider, id) = split(model)?;
        self.locks.lock().active(provider, id).map(|l| (l.provider.clone(), l.until))
    }
}

fn split(model: Option<&str>) -> Option<(&str, &str)> {
    model?.split_once('/')
}

/// `at` for people on this host.
fn clock(at: i64, now: i64) -> String {
    let zoned = |ms| jiff::Timestamp::from_millisecond(ms).unwrap_or_default().to_zoned(jiff::tz::TimeZone::system());
    let (at, now) = (zoned(at), zoned(now));
    at.strftime(if at.date() == now.date() { "%H:%M" } else { "%Y-%m-%d %H:%M" }).to_string()
}

/// A pause for another agent: what it is, until when, and what happens then.
pub(crate) fn view(paused: &AgentPause) -> serde_json::Value {
    let until = jiff::Timestamp::from_millisecond(paused.until).map(|t| t.to_string()).unwrap_or_default();
    serde_json::json!({
        "provider": paused.provider,
        "until": until,
        "next": "It is not finished and did not fail: a limit of its model provider holds it back. Coocoo has it go on by itself then and reports as usual. Do not start its work again elsewhere.",
    })
}

impl State {
    fn pause(&mut self, provider: String, until: i64, now: i64, turn: bool) {
        let before = self.summary.paused.take();
        let since = before.as_ref().map_or(now, |p| p.since);
        self.summary.paused = Some(AgentPause { provider, until, since, turn: turn || before.is_some_and(|p| p.turn) });
        (self.summary.error, self.limit, self.answered, self.stretch) = (None, None, None, None);
        (self.push_on, self.continues) = (false, false);
        self.sync();
    }

    /// Nothing goes out to the agent: its messages wait here.
    fn hold(&mut self, provider: String, until: i64, now: i64) {
        for _ in 0..self.outbox.unreserve() {
            self.cancel_prompt();
        }
        if self.proc.is_none() && matches!(self.life, Life::Starting | Life::Crashed) {
            self.life = Life::Hibernated;
        }
        self.pause(provider, until, now, false);
    }

    /// The pause is over; until the agent is at work again it still does not count as done.
    fn unpause(&mut self, push_on: bool) -> Option<AgentPause> {
        let paused = self.summary.paused.take()?;
        (self.continues, self.push_on) = (true, push_on);
        self.sync();
        Some(paused)
    }

    /// The user took the last message back that waited.
    pub(crate) fn nothing_waits(&mut self) {
        if self.outbox.is_empty() && self.summary.paused.as_ref().is_some_and(|p| !p.turn) {
            self.summary.paused = None;
            self.sync();
        }
    }
}

impl Agents {
    /// The limit that a turn ending with `error` ran into, by its end.
    pub(crate) fn limit_in(&self, error: &str) -> Option<i64> {
        crate::provider_error::read(error, self.quota.now()).until
    }

    /// `agent`'s turn ended at a limit until `until`: pause it. On its event thread, before the state
    /// counts the turn as ended. `false`: its model is not known, so nobody could wait for it.
    pub(crate) fn limit_hit(&self, agent: &Arc<Agent>, until: i64) -> bool {
        let now = self.quota.now();
        let Some(model) = agent.summary().model else { return false };
        let Some((provider, id)) = split(Some(&model)) else { return false };
        let until = self.quota.edit(|q| q.hit(provider, id, until, now));
        let new = {
            let mut st = agent.state.lock();
            let new = st.summary.paused.is_none();
            // Without a turn the message is still in the outbox.
            let turn = st.turn.is_some();
            st.pause(provider.to_owned(), until, now, turn);
            new
        };
        if new {
            tracing::info!(agent = %agent.id, provider, until, "paused at a limit of the model provider");
            self.push_item_blocking(agent, ItemKind::Notice, format!("Paused until {}: a usage limit of {provider} is reached. The agent goes on by itself then.", clock(until, now)));
        }
        self.quota.wake.notify_one();
        true
    }

    /// `agent` got an answer from its model.
    pub(crate) fn model_answered(&self, agent: &Agent) {
        if self.quota.locks.lock().stored.locks.is_empty() {
            return;
        }
        let (model, asked) = {
            let st = agent.state.lock();
            (st.summary.model.clone(), st.run_since)
        };
        let Some((provider, id)) = split(model.as_deref()) else { return };
        let over = self.quota.edit(|q| q.answered(provider, id, asked));
        if over.is_empty() {
            return;
        }
        for lock in over.iter().filter(|l| l.told.is_some()) {
            let mut agents = self.concerned(lock, false);
            let title = agent.summary().title;
            if !agents.contains(&title) {
                agents.insert(0, title);
            }
            self.tell_quota(lock, agents, true);
        }
        self.quota.wake.notify_one();
        self.schedule_wake.notify_one();
    }

    fn tell_quota(&self, lock: &Lock, agents: Vec<String>, over: bool) {
        self.emitter.emit(events::QUOTA_UPDATED, &QuotaEvent { provider: lock.provider.clone(), until: lock.until, agents, over });
    }

    /// Titles of the agents `lock` pauses, with `at_work` also of those that are about to run into it.
    fn concerned(&self, lock: &Lock, at_work: bool) -> Vec<String> {
        let mut agents: Vec<AgentSummary> = self
            .agents
            .read()
            .values()
            .filter_map(|agent| {
                let st = agent.state.lock();
                (st.summary.paused.is_some() || (at_work && st.busy())).then(|| st.summary.clone())
            })
            .collect();
        agents.retain(|a| split(a.model.as_deref()).is_some_and(|(provider, id)| lock.covers(provider, id)));
        agents.sort_by_key(|a| a.paused.as_ref().map_or(i64::MAX, |p| p.since));
        agents.into_iter().map(|a| a.title).collect()
    }

    /// What `agent` has to wait for, if messages for it wait and may not go out now.
    fn held_by(&self, agent: &Agent) -> Option<(String, i64)> {
        let model = {
            let st = agent.state.lock();
            if st.push_on || !st.outbox.unsent() {
                return None;
            }
            if let Some(paused) = &st.summary.paused {
                return Some((paused.provider.clone(), paused.until));
            }
            if st.streaming && st.limit.is_none() {
                // Its turn goes on as long as the provider lets it.
                return None;
            }
            st.summary.model.clone()
        };
        self.quota.active(model.as_deref())
    }

    /// Keep the messages for `agent` here if a limit holds it back. Whoever sends to it asks first.
    pub(crate) async fn hold_back(&self, agent: &Arc<Agent>) -> bool {
        let Some((provider, until)) = self.held_by(agent) else { return false };
        let now = self.quota.now();
        let new = {
            let mut st = agent.state.lock();
            let new = st.summary.paused.is_none();
            st.hold(provider.clone(), until, now);
            new
        };
        crate::outbox::save_off(agent).await;
        self.changed(agent);
        if new {
            self.push_item(agent, ItemKind::Notice, format!("Waiting until {}: a usage limit of {provider} is reached. What waits for the agent goes to it then.", clock(until, now))).await;
        }
        self.quota.wake.notify_one();
        true
    }

    /// Whether the scheduled run or round `key`, due for `agent_id` or a new agent on `model`, has
    /// to wait. Once a limit held it back it also waits for the turn the agent then goes on with.
    pub(crate) fn run_held(&self, key: &str, agent_id: Option<&str>, model: Option<&str>) -> bool {
        let agent = agent_id.and_then(|id| self.get(id).ok());
        let (model, paused, busy) = match &agent {
            Some(agent) => {
                let st = agent.state.lock();
                (st.summary.model.clone(), st.summary.paused.is_some(), st.busy() || st.continues)
            }
            None => (model.map(str::to_owned).or_else(|| self.config.default_model.clone()), false, false),
        };
        let late = self.quota.locks.lock().stored.late.contains(key);
        let held = paused || self.quota.active(model.as_deref()).is_some() || (late && busy);
        if held != late {
            self.quota.edit(|q| if held { q.stored.late.insert(key.to_owned()) } else { q.stored.late.remove(key) });
        }
        held
    }

    /// A turn ended: a run that waited for that may start.
    pub(crate) fn wake_late_runs(&self) {
        if !self.quota.locks.lock().stored.late.is_empty() {
            self.schedule_wake.notify_one();
        }
    }

    /// `agents.resume`, and after the user gave a paused agent another model.
    pub(crate) fn resume_now(&self, agent: &Arc<Agent>) -> ApiResult<()> {
        self.refuse_while_draining()?;
        let paused = agent.state.lock().unpause(true).ok_or_else(|| ApiError::conflict("the agent is not paused"))?;
        self.go_on(agent, paused, false);
        Ok(())
    }

    /// The paused `agent` has another model now: it goes on unless that one is held back too.
    pub(crate) fn model_chosen(&self, agent: &Arc<Agent>) {
        let summary = agent.summary();
        if summary.paused.is_some() && self.quota.active(summary.model.as_deref()).is_none() {
            let _ = self.resume_now(agent);
        }
    }

    /// `agents.abort` of a paused agent: what the limit interrupted ends here. `false`: not paused.
    pub(crate) async fn stop_paused(&self, agent: &Arc<Agent>) -> bool {
        let Some(paused) = ({
            let mut st = agent.state.lock();
            let paused = st.summary.paused.take();
            st.sync();
            paused
        }) else {
            return false;
        };
        self.hold_outbox(agent).await;
        self.push_item(agent, ItemKind::Notice, "Stopped while it was paused".to_owned()).await;
        if paused.turn {
            self.run_ended(agent);
            self.round_ended(agent);
            self.report_turn_end(agent, Some(PromptStatus::Aborted));
        }
        self.changed(agent);
        self.quota.wake.notify_one();
        true
    }

    /// Have `agent`, whose pause was just taken, go on with its turn and what waits for it.
    fn go_on(&self, agent: &Arc<Agent>, paused: AgentPause, new_login: bool) {
        let Some(me) = self.me.upgrade() else { return };
        let agent = agent.clone();
        self.changed(&agent);
        self.handle().spawn(async move {
            let _sending = agent.sending.lock().await;
            let (pushed, model) = {
                let st = agent.state.lock();
                (st.push_on, st.summary.model.clone())
            };
            let again = if pushed { None } else { me.quota.active(model.as_deref()) };
            if again.is_some() || me.draining.load(Ordering::Acquire) {
                // The one before it found the limit still there, or the next daemon does this.
                {
                    let mut st = agent.state.lock();
                    let until = again.map_or(paused.until, |(_, until)| until);
                    st.pause(paused.provider, until, paused.since, paused.turn);
                }
                return me.changed(&agent);
            }
            if new_login && let Err(err) = me.stop_process(&agent, Life::Hibernated, None).await {
                tracing::warn!(agent = %agent.id, %err, "cannot start the agent anew for a new login");
            }
            if paused.turn {
                // A failed start is reported there.
                let Ok(client) = me.ensure_live(&agent).await else { return };
                me.retry_turn(&agent, client).await;
            }
            if !agent.state.lock().outbox.is_empty() {
                me.start_and_send(&agent).await;
            }
            {
                let mut st = agent.state.lock();
                if !st.busy() {
                    // Nothing began, as for a command omp answers itself.
                    st.continues = false;
                    st.sync();
                }
            }
            me.changed(&agent);
        });
    }

    /// Send the request again that failed at the limit. omp keeps everything before it.
    async fn retry_turn(&self, agent: &Arc<Agent>, client: Arc<Client>) {
        agent.state.lock().begin_prompt();
        let command = crate::process::Prompt { message: "/retry".to_owned(), images: None, delivery: Delivery::FollowUp };
        let sent = tokio::task::spawn_blocking(move || client.call(&command)).await;
        match sent {
            Ok(Ok(ack)) if ack.agent_invoked != Some(false) => return,
            Ok(Err(omp_rpc::Error::Timeout { .. })) => return,
            // How the process ended is reported there.
            Ok(Err(omp_rpc::Error::Closed)) | Err(_) => return agent.state.lock().cancel_prompt(),
            Ok(Ok(_)) => {}
            Ok(Err(err)) => tracing::warn!(agent = %agent.id, %err, "omp does not retry the turn"),
        }
        // The slot of the retry goes to the message.
        let mut st = agent.state.lock();
        st.outbox.push(PendingPrompt { goes_on: true, ..PendingPrompt::new(GO_ON.to_owned(), None, Delivery::FollowUp) }, true);
        drop(st);
        self.record_own_prompt(&agent.id, GO_ON);
    }

    /// Start the task that ends limits and has agents go on (once, at startup). It sleeps while
    /// there is no limit and nobody is paused.
    pub(crate) fn start_quota(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        self.handle().spawn(async move {
            loop {
                let Some(agents) = me.upgrade() else { return };
                let wait = agents.quota_tick();
                let quota = agents.quota.clone();
                drop(agents);
                match wait {
                    Some(ms) => {
                        tokio::select! {
                            _ = tokio::time::sleep(Duration::from_millis(ms.clamp(0, MAX_SLEEP) as u64)) => {}
                            _ = quota.wake.notified() => {}
                        }
                    }
                    None => quota.wake.notified().await,
                }
            }
        });
    }

    /// Do what is due; how long until there may be more (`None`: until something happens).
    fn quota_tick(self: &Arc<Self>) -> Option<i64> {
        let now = self.quota.now();
        if self.draining.load(Ordering::Acquire) {
            return Some(MAX_SLEEP);
        }
        let mut paused: Vec<(Arc<Agent>, AgentSummary)> = self.agents.read().values().map(|a| (a.clone(), a.summary())).filter(|(_, s)| s.paused.is_some()).collect();
        if paused.is_empty() && self.quota.locks.lock().stored.locks.is_empty() {
            return None;
        }
        paused.sort_by_key(|(_, s)| s.paused.as_ref().map(|p| p.since));
        let waits_for = |lock: &Lock| paused.iter().any(|(_, s)| split(s.model.as_deref()).is_some_and(|(p, m)| lock.covers(p, m)));

        let (mut checks, mut untold, mut ended) = (HashSet::new(), Vec::new(), false);
        let mut next = MAX_SLEEP;
        self.quota.edit(|q| {
            q.stored.locks.retain(|l| !(l.trying && now > l.until + FORGET_AFTER && !waits_for(l)));
            for lock in q.stored.locks.iter_mut().filter(|l| !l.trying) {
                if lock.end_at() <= now {
                    lock.trying = true;
                    ended = true;
                    continue;
                }
                if lock.check_at <= now {
                    lock.check_at = now + CHECK_EVERY;
                    checks.insert(lock.provider.clone());
                }
                if lock.untold() {
                    if lock.since + TELL_AFTER <= now {
                        lock.told = Some(lock.until);
                        untold.push(lock.clone());
                    } else {
                        next = next.min(lock.since + TELL_AFTER - now);
                    }
                }
                next = next.min(lock.end_at() - now).min(lock.check_at - now);
            }
        });
        for provider in checks {
            self.check_logins(provider);
        }
        for lock in untold {
            let agents = self.concerned(&lock, true);
            self.tell_quota(&lock, agents, false);
        }
        if ended {
            self.schedule_wake.notify_one();
        }

        let mut ready = None;
        for (agent, summary) in &paused {
            match self.quota.active(summary.model.as_deref()) {
                None => {
                    ready.get_or_insert(agent);
                }
                Some((provider, until)) => {
                    let mut st = agent.state.lock();
                    if let Some(p) = st.summary.paused.as_mut().filter(|p| p.until != until) {
                        (p.provider, p.until) = (provider, until);
                        drop(st);
                        self.changed(agent);
                    }
                }
            }
        }
        if let Some(agent) = ready {
            let mut locks = self.quota.locks.lock();
            let wait = locks.next_go - now;
            if (1..=STAGGER).contains(&wait) {
                return Some(next.min(wait));
            }
            locks.next_go = now + STAGGER;
            let model = agent.summary().model;
            let new_login = split(model.as_deref()).is_some_and(|(p, m)| locks.stored.locks.iter().any(|l| l.new_login && l.covers(p, m)));
            drop(locks);
            let paused = agent.state.lock().unpause(false);
            if let Some(paused) = paused {
                self.go_on(agent, paused, new_login);
            }
            return Some(next.min(STAGGER));
        }
        Some(next)
    }

    /// Ask omp in the background which logins `provider` has and what is used up.
    fn check_logins(self: &Arc<Self>, provider: String) {
        let me = self.clone();
        self.handle().spawn(async move {
            let logins = if usage::valid_provider(&provider) {
                match usage::read(&me.omp, &me.root, &provider).await {
                    Ok(usage) => usage::logins(&provider, &usage),
                    Err(err) => {
                        tracing::debug!(provider, %err, "no usage of a provider at its limit");
                        Vec::new()
                    }
                }
            } else {
                Vec::new()
            };
            me.quota.edit(|q| q.look(&provider, &logins));
            me.quota.wake.notify_one();
            me.schedule_wake.notify_one();
        });
    }

    /// Tests: the limits' clock goes on by `ms`.
    #[doc(hidden)]
    pub fn quota_clock_forward(&self, ms: i64) {
        self.quota.ahead.fetch_add(ms, Ordering::Relaxed);
        self.quota.wake.notify_one();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    fn locks() -> Locks {
        Locks { stored: Stored::default(), next_go: 0 }
    }

    fn login(key: &str, used_up: &[Option<&str>]) -> Login {
        Login { key: key.into(), used_up: used_up.iter().map(|p| p.map(str::to_owned)).collect() }
    }

    #[test]
    fn a_limit_covers_what_draws_from_the_same_quota() {
        let held = |q: &Locks, model: &str| q.active("anthropic", model).is_some();
        let mut q = locks();
        assert_eq!(q.hit("anthropic", "claude-fable-5", HOUR, 0), HOUR);
        assert!(held(&q, "claude-opus-5-6"), "not known yet: rather wait a moment");
        assert!(q.active("openai-codex", "claude-fable-5").is_none());
        // One login has nothing left at all, the other nothing for this tier.
        q.look("anthropic", &[login("a", &[None]), login("b", &[Some("fable")])]);
        assert!(held(&q, "claude-fable-5-2") && !held(&q, "claude-opus-5-6"));

        // The numbers lag: only the model that ran into it.
        let mut q = locks();
        q.hit("anthropic", "claude-opus-5-6", HOUR, 0);
        q.look("anthropic", &[login("a", &[]), login("b", &[None])]);
        assert!(held(&q, "claude-opus-5-6") && !held(&q, "claude-opus-5-5"));
        // Another model finds out by itself; once the numbers are right it is one limit.
        q.hit("anthropic", "claude-opus-5-5", 2 * HOUR, 5);
        q.look("anthropic", &[login("a", &[None]), login("b", &[None])]);
        assert_eq!((q.stored.locks.len(), q.stored.locks[0].until), (1, 2 * HOUR));
        assert!(held(&q, "claude-haiku-4-5"));
        // Without any numbers, too.
        let mut q = locks();
        q.hit("p", "small", HOUR, 0);
        q.look("p", &[]);
        assert!(q.active("p", "small").is_some() && q.active("p", "big").is_none());
    }

    #[test]
    fn a_limit_ends_early_only_for_a_login_known_to_be_free() {
        let after = |before: &[Login], now: &[Login]| {
            let mut q = locks();
            q.hit("anthropic", "opus", HOUR, 0);
            q.look("anthropic", before);
            assert!(!q.stored.locks[0].trying);
            q.look("anthropic", now);
            (q.stored.locks[0].trying, q.stored.locks[0].new_login)
        };
        let (free, used) = (login("a", &[]), login("a", &[None]));
        assert_eq!(after(&[login("a", &[None])], &[login("a", &[])]), (true, false), "it was used up");
        assert_eq!(after(&[login("a", &[])], &[login("a", &[])]), (false, false), "the numbers lag");
        assert_eq!(after(std::slice::from_ref(&used), &[login("a", &[None]), login("b", &[])]), (true, true), "a new one");
        assert_eq!(after(std::slice::from_ref(&used), &[login("a", &[None]), login("b", &[None])]), (false, false), "a new one without quota");
        assert_eq!(after(&[], &[free]), (false, false), "nothing was known before");
    }

    #[test]
    fn a_limit_that_is_not_over_pauses_longer_each_time() {
        let mut q = locks();
        q.hit("p", "m", 1_000, 0);
        let mut now = 5_000;
        for least in [60_000, 120_000, 240_000] {
            q.stored.locks[0].trying = true;
            assert!(q.active("p", "m").is_none());
            assert_eq!(q.hit("p", "m", now + 1_000, now), now + least);
            // Another agent runs into the same.
            assert_eq!(q.hit("p", "m", now + 1_000, now), now + least);
            now += least + MARGIN;
        }
        q.stored.locks[0].trying = true;
        assert_eq!(q.hit("p", "m", now + 5 * HOUR, now), now + 5 * HOUR, "the provider's own time counts");
    }

    #[test]
    fn only_a_request_made_since_proves_that_it_is_over() {
        let mut q = locks();
        q.hit("p", "m", HOUR, 1_000);
        assert!(q.answered("p", "m", 500).is_empty(), "it was under way when the limit was hit");
        assert!(q.answered("p", "other", 2_000).is_empty(), "not known yet whether the limit covers it");
        assert_eq!(q.answered("p", "m", 2_000).len(), 1);
        q.hit("p", "m", HOUR, 1_000);
        q.stored.locks[0].trying = true;
        assert_eq!(q.answered("p", "m", 500).len(), 1);
    }

    #[test]
    fn the_user_hears_of_a_long_limit_and_of_a_new_end() {
        let mut q = locks();
        q.hit("p", "m", 200_000, 0);
        assert!(!q.stored.locks[0].untold(), "short");
        q.hit("p", "m", HOUR, 0);
        assert!(q.stored.locks[0].untold());
        q.stored.locks[0].told = Some(HOUR);
        q.hit("p", "m", HOUR + 900, 10);
        assert!(!q.stored.locks[0].untold(), "the same end");
        q.stored.locks[0].trying = true;
        q.hit("p", "m", 3 * HOUR, HOUR);
        assert!(q.stored.locks[0].untold());
    }
}
