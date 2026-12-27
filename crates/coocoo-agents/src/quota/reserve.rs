//! What is left before a limit is reached, from `omp usage`.
//!
//! - **The short window** (hours): when no login has more than [`Stored::reserve`] percent left, the
//!   rest is the user's. What starts by itself waits until the window ends: scheduled runs, rounds,
//!   and agents that other agents start. What the user starts or writes and what runs already goes on.
//! - **Longer windows** hold nothing back; the user is told once when little is left.
//! - The numbers lag, so they are read anew before such a start when they are high and not from
//!   just now. Without numbers nothing waits.

use std::sync::Arc;

use coocoo_proto::error::{ok, params};
use coocoo_proto::{AgentPause, ApiError, ApiResult, ItemKind, ProviderUsage, QuotaEvent, QuotaHold, QuotaUsage, events};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{CHECK_EVERY, Locks, MARGIN, Seen, clock, split};
use crate::Agents;
use crate::state::{Agent, Life, State};
use crate::usage::{self, Login, Quota, draws_from};

/// Percent, unless the user chose otherwise.
const RESERVE: u8 = 10;
/// Of a longer window: used above this is little left.
const LOW: f64 = 0.9;
/// From half of the short window on, numbers older than this are read anew before a start …
const STALE: i64 = 180_000;
const HIGH: f64 = 0.5;
/// … and any after this.
const OLD: i64 = 1_800_000;
/// While agents work the numbers are read this often, for the notice about longer windows.
const LOOK_EVERY: i64 = 900_000;

/// The user was told that little is left.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Low {
    pub provider: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
    pub since: i64,
    pub until: i64,
}

#[derive(Debug, PartialEq)]
pub(super) enum Left {
    Enough,
    /// Until then no login has more than the reserve.
    Little(i64),
    /// The numbers have to be read first.
    Unknown,
}

/// The window has not ended since the numbers were read.
fn runs(q: &Quota, now: i64) -> bool {
    q.resets_at.is_none_or(|at| at + MARGIN > now)
}

impl Locks {
    pub(super) fn reserve(&self) -> u8 {
        self.stored.reserve.unwrap_or(RESERVE)
    }

    /// Whether the short window has enough left for `model` to start something by itself.
    pub(super) fn left(&self, provider: &str, model: &str, now: i64) -> Left {
        if self.reserve() == 0 {
            return Left::Enough;
        }
        let Some(seen) = self.seen.get(provider) else { return Left::Unknown };
        let most = 1.0 - f64::from(self.reserve()) / 100.0 - 1e-9;
        let (mut ends, mut short, mut least_used) = (Vec::new(), false, f64::INFINITY);
        for login in &seen.logins {
            let quotas = || login.of(provider, model).filter(|q| runs(q, now));
            least_used = least_used.min(quotas().filter(|q| q.short).map(|q| q.used).fold(0.0, f64::max));
            let binding: Vec<&Quota> = quotas().filter(|q| q.used >= 1.0 || (q.short && q.used >= most)).collect();
            short |= binding.iter().any(|q| q.short);
            ends.push(binding.iter().map(|q| q.resets_at.unwrap_or(now + CHECK_EVERY)).max());
        }
        // A login that is only out of its longer window does not make this a matter of hours.
        if let Some(until) = ends.into_iter().collect::<Option<Vec<_>>>().and_then(|ends| ends.into_iter().min()).filter(|_| short) {
            return Left::Little(until);
        }
        let age = now - seen.at;
        if age > OLD || (age > STALE && least_used >= HIGH && least_used.is_finite()) { Left::Unknown } else { Left::Enough }
    }

    /// The longer windows of `provider` with little left, by pool, that the user was not told of.
    /// Only pools that one of `models` draws from.
    fn low(&mut self, provider: &str, models: &[String], now: i64) -> Vec<Low> {
        let Some(seen) = self.seen.get(provider) else { return Vec::new() };
        let ends = |pool: Option<&str>| -> Option<i64> {
            let end = |login: &Login| {
                let long = login.limits.iter().filter(|q| !q.short && runs(q, now) && q.used > LOW);
                long.filter(|q| q.pool.is_none() || q.pool.as_deref() == pool).filter_map(|q| q.resets_at).max()
            };
            seen.logins.iter().map(end).collect::<Option<Vec<_>>>()?.into_iter().min()
        };
        let mut pools: Vec<&String> = seen.logins.iter().flat_map(|l| &l.limits).filter_map(|q| q.pool.as_ref()).collect();
        pools.sort();
        pools.dedup();
        pools.retain(|pool| models.iter().any(|m| draws_from(provider, m, pool)));
        let found: Vec<(Option<String>, i64)> = match ends(None) {
            Some(until) => vec![(None, until)],
            None => pools.into_iter().filter_map(|pool| Some((Some(pool.clone()), ends(Some(pool))?))).collect(),
        };
        self.stored.low.retain(|l| l.until > now);
        let mut tell = Vec::new();
        for (pool, until) in found {
            if self.stored.low.iter().any(|l| l.provider == provider && (l.pool == pool || l.pool.is_none())) {
                continue;
            }
            let low = Low { provider: provider.to_owned(), pool, since: now, until };
            // A limit is told of itself, and says more.
            let reached = models.iter().any(|m| self.active(provider, m).is_some());
            if !reached && !self.low_told(provider, low.pool.as_deref(), now) {
                tell.push(low.clone());
            }
            self.stored.low.push(low);
        }
        tell
    }
}

impl State {
    /// The user has something for the agent to do: it no longer waits for more to be left.
    pub(crate) fn wanted_by_user(&mut self) {
        if self.summary.paused.as_ref().is_some_and(|p| p.reserve) {
            self.summary.paused = None;
            self.sync();
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Settings {
    reserve_percent: Option<u8>,
}

impl Agents {
    pub(crate) async fn quota_method(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        match method {
            "quota.usage" => ok(self.quota_usage().await),
            "quota.settings" => {
                let p: Settings = if p.is_null() { Settings { reserve_percent: None } } else { params(p)? };
                if let Some(percent) = p.reserve_percent {
                    if percent > 90 {
                        return Err(ApiError::invalid("`reservePercent` goes from 0 (off) to 90"));
                    }
                    self.quota.edit(|q| q.stored.reserve = Some(percent));
                    self.quota.wake.notify_one();
                    self.schedule_wake.notify_one();
                }
                ok(json!({ "reservePercent": self.quota.locks.lock().reserve() }))
            }
            "quota.exchange" => ok(self.quota_exchange(params(p)?)?),
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    /// The models at `provider`, or at all, that agents of this host use.
    fn models_in_use(&self) -> Vec<String> {
        let mut models: Vec<String> = self
            .agents
            .read()
            .values()
            .filter_map(|a| {
                let st = a.state.lock();
                (st.life != Life::Stopped).then(|| st.summary.model.clone()).flatten()
            })
            .chain(self.config.default_model.clone())
            .collect();
        models.sort();
        models.dedup();
        models
    }

    /// `quota.usage`: the providers in use here that have windows of time.
    async fn quota_usage(self: &Arc<Self>) -> Vec<QuotaUsage> {
        let models = self.models_in_use();
        let mut providers: Vec<&str> = models.iter().filter_map(|m| Some(split(Some(m))?.0)).filter(|p| usage::valid_provider(p)).collect();
        providers.dedup();
        let mut found = Vec::new();
        for provider in providers {
            let now = self.quota.now();
            // One without numbers is not asked each time somebody looks.
            if self.quota.locks.lock().seen.get(provider).is_some_and(|s| s.logins.is_empty() && now - s.at < LOOK_EVERY) {
                continue;
            }
            let Ok(report) = self.usage_of(provider, CHECK_EVERY).await else { continue };
            let mine: Vec<&str> = models.iter().filter_map(|m| split(Some(m))).filter(|(p, _)| *p == provider).map(|(_, m)| m).collect();
            let mut windows = report.windows;
            windows.retain(|w| w.duration_ms.is_some() && w.accounts > 0 && (w.pools.is_empty() || w.pools.iter().any(|pool| mine.iter().any(|m| draws_from(provider, m, pool)))));
            if windows.is_empty() {
                continue;
            }
            let locks = self.quota.locks.lock();
            let held = mine.iter().filter_map(|m| locks.active(provider, m)).map(|l| QuotaHold { until: l.until, reserve: false }).max_by_key(|h| h.until);
            let held = held.or_else(|| {
                mine.iter().find_map(|m| match locks.left(provider, m, now) {
                    Left::Little(until) => Some(QuotaHold { until, reserve: true }),
                    _ => None,
                })
            });
            found.push(QuotaUsage { provider: provider.to_owned(), fetched_at: report.fetched_at, windows, held });
        }
        found
    }

    /// The usage of `provider`, read at most `max_age` ms ago.
    pub(crate) async fn usage_of(&self, provider: &str, max_age: i64) -> ApiResult<ProviderUsage> {
        let mut cache = self.usage.lock().await;
        let now = self.quota.now();
        if let Some((at, report)) = cache.get(provider)
            && now - at < max_age
        {
            return Ok(report.clone());
        }
        let read = usage::fetch(&self.omp, &self.root, provider, now).await;
        let (report, logins) = match read {
            Ok((report, logins)) => (Ok(report), Some(logins)),
            Err(err) => (Err(err), None),
        };
        if let Ok(report) = &report {
            cache.insert(provider.to_owned(), (now, report.clone()));
        }
        // Before the next one gets the cached report and decides by what is known of the logins.
        self.logins_read(provider, now, logins);
        drop(cache);
        report
    }

    /// What `omp usage`, asked at `asked`, said about `provider`'s logins; `None`: nothing.
    pub(super) fn logins_read(&self, provider: &str, asked: i64, logins: Option<Vec<Login>>) {
        let now = self.quota.now();
        let models = self.models_in_use();
        let models: Vec<String> = models.iter().filter_map(|m| split(Some(m))).filter(|(p, _)| *p == provider).map(|(_, m)| m.to_owned()).collect();
        let tell = self.quota.edit(|q| {
            let known = logins.is_some();
            q.look(provider, logins.as_deref().unwrap_or_default());
            let seen = q.seen.entry(provider.to_owned()).or_insert(Seen { at: asked, logins: Vec::new() });
            seen.at = asked;
            if let Some(logins) = logins {
                seen.logins = logins;
            }
            q.settle(now);
            if known && !models.is_empty() { q.low(provider, &models, now) } else { Vec::new() }
        });
        for low in tell {
            let event = QuotaEvent { provider: low.provider, until: low.until, agents: Vec::new(), over: false, low: true, pool: low.pool };
            self.emitter.emit(events::QUOTA_UPDATED, &event);
        }
        self.quota.wake.notify_one();
        self.schedule_wake.notify_one();
    }

    /// The logins of `provider` were read just now: have limits that began since look at them.
    pub(super) fn logins_known(&self, provider: &str) {
        self.quota.edit(|q| {
            if let Some(logins) = q.seen.get(provider).map(|s| s.logins.clone()) {
                q.look(provider, &logins);
            }
        });
        self.quota.wake.notify_one();
        self.schedule_wake.notify_one();
    }

    /// Whether what would start by itself on `model` has to wait, and until when if that is known.
    pub(super) fn reserved(&self, model: Option<&str>) -> Option<Option<i64>> {
        let (provider, id) = split(model)?;
        let now = self.quota.now();
        let (left, at) = {
            let locks = self.quota.locks.lock();
            (locks.left(provider, id, now), locks.seen.get(provider).map(|s| s.at))
        };
        match left {
            Left::Enough => None,
            Left::Little(until) => {
                // More may be left again, as with one more login.
                if at.is_none_or(|at| now - at > CHECK_EVERY) {
                    self.check_logins(provider.to_owned());
                }
                Some(Some(until))
            }
            Left::Unknown => {
                self.check_logins(provider.to_owned());
                Some(None)
            }
        }
    }

    /// `agent` was just created by another one: its first prompt waits here when little is left.
    pub(crate) async fn wait_for_reserve(&self, agent: &Arc<Agent>) {
        let model = agent.summary().model;
        let Some((provider, id)) = split(model.as_deref()) else { return };
        let left = |now| self.quota.locks.lock().left(provider, id, now);
        if left(self.quota.now()) == Left::Unknown && usage::valid_provider(provider) {
            let _ = self.usage_of(provider, STALE).await;
        }
        let now = self.quota.now();
        let Left::Little(until) = left(now) else { return };
        let percent = self.quota.locks.lock().reserve();
        {
            let mut st = agent.state.lock();
            st.summary.paused = Some(AgentPause { provider: provider.to_owned(), until, since: now, turn: false, reserve: true });
            st.sync();
        }
        let text = format!("Waiting until {}: at most {percent} % is left of the usage window of {provider}, which Coocoo keeps for the user. The agent starts by itself then, or at once when the user writes to it.", clock(until, now));
        self.push_item(agent, ItemKind::Notice, text).await;
        self.quota.wake.notify_one();
    }

    /// `provider` is at work: have a look at its longer windows now and then.
    pub(super) fn look_at_usage(&self, provider: &str) {
        let now = self.quota.now();
        if self.quota.locks.lock().seen.get(provider).is_none_or(|s| now - s.at > LOOK_EVERY) {
            self.check_logins(provider.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3_600_000;

    fn quota(short: bool, used: f64, resets_at: i64) -> Quota {
        Quota { pool: None, used, short, resets_at: Some(resets_at) }
    }

    fn with(logins: &[&[Quota]]) -> Locks {
        let mut q = Locks::default();
        let logins = logins.iter().enumerate().map(|(i, l)| Login { key: i.to_string(), id: None, limits: l.to_vec() }).collect();
        q.seen.insert("anthropic".into(), Seen { at: 0, logins });
        q
    }

    #[test]
    fn the_rest_of_the_short_window_is_kept() {
        let left = |logins: &[&[Quota]]| with(logins).left("anthropic", "opus", 0);
        assert_eq!(left(&[&[quota(true, 0.9, HOUR)]]), Left::Little(HOUR), "more than 10 % would do");
        assert_eq!(left(&[&[quota(true, 0.89, HOUR)]]), Left::Enough);
        assert_eq!(left(&[&[quota(true, 0.95, HOUR)], &[quota(true, 0.2, HOUR)]]), Left::Enough, "another login");
        assert_eq!(left(&[&[quota(true, 0.95, 2 * HOUR)], &[quota(true, 1.0, HOUR)]]), Left::Little(HOUR));
        assert_eq!(left(&[&[quota(true, 0.95, HOUR)], &[quota(true, 0.0, HOUR), quota(false, 1.0, 50 * HOUR)]]), Left::Little(HOUR), "it has no week left");
        assert_eq!(left(&[&[quota(true, 0.1, HOUR), quota(false, 0.99, 50 * HOUR)]]), Left::Enough, "the week holds nothing back");
        assert_eq!(left(&[]), Left::Enough, "no numbers");
        assert_eq!(left(&[&[]]), Left::Enough);
        let mut q = with(&[&[quota(true, 0.95, 60_000)]]);
        assert_eq!(q.left("anthropic", "opus", 60_000 + MARGIN), Left::Enough, "the window ended");
        q.stored.reserve = Some(4);
        assert_eq!(q.left("anthropic", "opus", 0), Left::Enough);
        q.stored.reserve = Some(0);
        q.seen.clear();
        assert_eq!(q.left("anthropic", "opus", 0), Left::Enough, "off");
    }

    #[test]
    fn numbers_that_are_high_and_not_new_are_read_first() {
        let left = |used, now| with(&[&[quota(true, used, 9 * HOUR)]]).left("anthropic", "opus", now);
        assert_eq!((left(0.7, STALE), left(0.7, STALE + 1)), (Left::Enough, Left::Unknown));
        assert_eq!((left(0.2, STALE + 1), left(0.2, OLD + 1)), (Left::Enough, Left::Unknown));
        assert_eq!(Locks::default().left("anthropic", "opus", 0), Left::Unknown);
    }

    #[test]
    fn little_left_of_a_long_window_is_told_once() {
        let models = ["claude-opus-5-6".to_owned()];
        let mut q = with(&[&[quota(false, 0.95, 50 * HOUR)], &[quota(false, 0.91, 40 * HOUR)]]);
        let told = q.low("anthropic", &models, 0);
        assert_eq!(told.iter().map(|l| (l.pool.clone(), l.until)).collect::<Vec<_>>(), [(None, 40 * HOUR)]);
        assert!(q.low("anthropic", &models, HOUR).is_empty());
        assert_eq!(q.low("anthropic", &models, 41 * HOUR).len(), 0, "one login has a new week");
        assert!(with(&[&[quota(false, 0.95, 50 * HOUR)], &[quota(false, 0.9, 40 * HOUR)]]).low("anthropic", &models, 0).is_empty());
        // A tier matters to whoever uses it.
        let tier = [Quota { pool: Some("fable".into()), ..quota(false, 0.95, 50 * HOUR) }];
        assert!(with(&[&tier]).low("anthropic", &models, 0).is_empty());
        assert_eq!(with(&[&tier]).low("anthropic", &["claude-fable-5".to_owned()], 0)[0].pool.as_deref(), Some("fable"));
    }
}
