//! What linked hosts tell each other about limits (`quota.exchange`). Hosts often share a login, and
//! a limit that one of them ran into blocks it for all.
//!
//! - A login is named by a [`mark`]: an HMAC of its account under a random key that only linked
//!   hosts have. Without the key it cannot be found out by trying addresses or account numbers.
//!   Hosts that meet agree on the smaller of their keys, so all that are linked end up with one.
//! - Each host publishes [`Facts`]: the logins its limits block, with a growing version. Facts are
//!   passed on, so hosts that are only linked through a third one know of each other's limits.
//! - A host holds a model back for limits of others only when every login it has itself is blocked
//!   ([`Locks::derive`]). That needs its own logins, read with `omp usage`.
//! - A peer link goes one way: a host asks the ones it is linked to, those it is linked from ask it
//!   on `quota.changed`. A host without the method is left alone.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use coocoo_proto::insights::current_peer;
use coocoo_proto::{ApiError, ApiResult, events};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::Sha256;

use super::{CHECK_EVERY, Lock, Locks, MARGIN, Reach};
use crate::Agents;
use crate::usage::draws_from;

/// Facts of a host nobody heard of for so long are dropped.
const KEEP: i64 = 30 * 86_400_000;

/// A login that a limit of a host blocks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Block {
    login: String,
    provider: String,
    /// The model that ran into it (empty with `low`).
    #[serde(default)]
    model: String,
    reach: Reach,
    since: i64,
    until: i64,
    /// It blocks nothing: the user was told that little is left.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    low: bool,
}

impl Block {
    /// It blocks at least what `other` does.
    fn holds(&self, other: &Block) -> bool {
        self.provider == other.provider
            && match (&self.reach, &other.reach) {
                (Reach::Provider, _) => true,
                (Reach::Model, Reach::Model) => self.model == other.model,
                (Reach::Pool(pool), Reach::Model) => draws_from(&other.provider, &other.model, pool),
                (mine, its) => mine == its,
            }
    }

    fn covers(&self, provider: &str, model: &str) -> bool {
        self.provider == provider && self.reach.covers(provider, &self.model, model)
    }
}

/// What one host publishes.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Facts {
    version: i64,
    blocks: Vec<Block>,
}

/// `quota.exchange`, both ways: everything the sender knows.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Exchange {
    key: String,
    hosts: BTreeMap<String, Facts>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Shared {
    key: String,
    mine: Facts,
    heard: BTreeMap<String, Facts>,
    /// Blocks of others (login, since) that turned out to be over here.
    void: BTreeSet<(String, i64)>,
}

/// The name of an account among linked hosts.
fn mark(key: &str, provider: &str, id: &str) -> String {
    let mut mac = Hmac::<Sha256>::new_from_slice(key.as_bytes()).expect("any length will do");
    mac.update(provider.as_bytes());
    mac.update(&[0]);
    mac.update(id.as_bytes());
    mac.finalize().into_bytes()[..16].iter().map(|b| format!("{b:02x}")).collect()
}

impl Locks {
    /// Marks of this host's logins at `provider` (`None`: a login that cannot be compared); `None`
    /// before they were read.
    fn marks(&self, provider: &str) -> Option<Vec<Option<String>>> {
        let seen = self.seen.get(provider)?;
        Some(seen.logins.iter().map(|l| l.id.as_ref().map(|id| mark(&self.stored.shared.key, provider, id))).collect())
    }

    /// Bring what others say and what this host publishes in line with the limits.
    pub(super) fn settle(&mut self, now: i64) {
        if self.stored.shared.key.is_empty() {
            self.stored.shared.key = coocoo_proto::util::new_token();
        }
        self.derive(now);
        self.publish(now);
    }

    fn publish(&mut self, now: i64) {
        let limits = self.stored.locks.iter().filter(|l| l.heard.is_none() && !l.trying);
        let limits = limits.filter_map(|l| Some((l.provider.as_str(), l.model.as_str(), l.reach.clone()?, l.since, l.until, false)));
        let low = self.stored.low.iter().filter(|l| l.until > now).map(|l| {
            let reach = l.pool.clone().map_or(Reach::Provider, Reach::Pool);
            (l.provider.as_str(), "", reach, l.since, l.until, true)
        });
        let mut blocks = Vec::new();
        for (provider, model, reach, since, until, low) in limits.chain(low) {
            match self.marks(provider) {
                Some(marks) => blocks.extend(marks.into_iter().flatten().map(|login| Block {
                    login,
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                    reach: reach.clone(),
                    since,
                    until,
                    low,
                })),
                // After a restart: as before until the logins are read again.
                None => blocks.extend(self.stored.shared.mine.blocks.iter().filter(|b| b.provider == provider && b.low == low && b.since == since).cloned()),
            }
        }
        let mine = &mut self.stored.shared.mine;
        if mine.blocks != blocks {
            *mine = Facts { version: now.max(mine.version + 1), blocks };
            self.news = true;
        }
    }

    /// Limits of other hosts that block every login of this one.
    fn derive(&mut self, now: i64) {
        let shared = &self.stored.shared;
        let blocks: Vec<&Block> = shared
            .heard
            .values()
            .flat_map(|f| &f.blocks)
            .filter(|b| !b.low && b.until + MARGIN > now && !shared.void.contains(&(b.login.clone(), b.since)))
            .collect();
        let mut wanted: Vec<Block> = Vec::new();
        for b in &blocks {
            if wanted.iter().any(|w| w.holds(b)) {
                continue;
            }
            // For each login the block that lasts longest; the first login that is free ends it.
            let ends = self.marks(&b.provider).filter(|marks| !marks.is_empty()).and_then(|marks| {
                let longest = |mark: Option<String>| {
                    let mark = mark?;
                    blocks.iter().filter(|o| o.login == mark && o.holds(b)).max_by_key(|o| o.until)
                };
                marks.into_iter().map(longest).collect::<Option<Vec<_>>>()
            });
            if let Some(ends) = ends {
                let until = ends.iter().map(|o| o.until).min().unwrap_or(b.until);
                let since = ends.iter().map(|o| o.since).max().unwrap_or(b.since);
                wanted.retain(|w| !b.holds(w));
                wanted.push(Block { until, since, ..(*b).clone() });
            }
        }
        let read: HashSet<String> = self.seen.keys().cloned().collect();
        let same = |l: &Lock, w: &Block| l.provider == w.provider && l.reach.as_ref() == Some(&w.reach) && (w.reach != Reach::Model || l.model == w.model);
        for lock in self.stored.locks.iter_mut().filter(|l| l.heard.is_some() && !l.trying) {
            // Over there, or a login came along here: the first agent finds out.
            if read.contains(&lock.provider) && !wanted.iter().any(|w| same(lock, w)) {
                lock.trying = true;
                self.moved = true;
            }
        }
        for w in wanted {
            if let Some(lock) = self.stored.locks.iter_mut().find(|l| l.heard.is_some() && same(l, &w)) {
                if lock.trying && lock.heard < Some(w.since) {
                    (lock.trying, lock.new_login, lock.since, lock.told) = (false, false, now, None);
                } else if lock.trying || (lock.until, lock.heard) == (w.until, Some(w.since)) {
                    continue;
                }
                (lock.until, lock.heard) = (w.until, Some(w.since));
            } else if !self.stored.locks.iter().any(|l| l.heard.is_none() && l.covers(&w.provider, &w.model)) {
                let logins = self.seen[&w.provider].logins.iter().map(|l| (l.key.clone(), false)).collect();
                let lock = Lock { reach: Some(w.reach), heard: Some(w.since), check_at: now + CHECK_EVERY, logins, ..Lock::new(w.provider, w.model, now, w.until) };
                self.stored.locks.push(lock);
            } else {
                continue;
            }
            self.moved = true;
        }
    }

    /// `model` answered here: what others say about it is over, too.
    pub(super) fn void(&mut self, provider: &str, model: &str) {
        let shared = &mut self.stored.shared;
        let blocks = shared.heard.values().flat_map(|f| &f.blocks);
        shared.void.extend(blocks.filter(|b| !b.low && b.covers(provider, model)).map(|b| (b.login.clone(), b.since)));
    }

    /// A host this one is linked to, whose messages the user therefore gets, told him already that
    /// little is left of each login here.
    pub(super) fn low_told(&self, provider: &str, pool: Option<&str>, now: i64) -> bool {
        let reach = pool.map_or(Reach::Provider, |p| Reach::Pool(p.to_owned()));
        let told: HashSet<&str> = self
            .stored
            .shared
            .heard
            .iter()
            .filter(|(host, _)| self.linked.contains(*host))
            .flat_map(|(_, f)| &f.blocks)
            .filter(|b| b.low && b.provider == provider && b.reach == reach && b.until > now)
            .map(|b| b.login.as_str())
            .collect();
        self.marks(provider).is_some_and(|marks| marks.iter().all(|m| m.as_deref().is_some_and(|m| told.contains(m))))
    }

    fn exchange(&self, me: &str) -> Exchange {
        let shared = &self.stored.shared;
        let mut hosts = shared.heard.clone();
        hosts.insert(me.to_owned(), shared.mine.clone());
        Exchange { key: shared.key.clone(), hosts }
    }

    /// Take in what a host said; whether this one changed its key for it, so that what it said
    /// before was not understood.
    fn merge(&mut self, said: Exchange, me: &str, now: i64) -> bool {
        let shared = &mut self.stored.shared;
        // With another key the marks mean nothing; the host with the larger one takes the smaller.
        if said.key.len() < 32 || said.key > shared.key {
            return false;
        }
        let changed = said.key < shared.key;
        if changed {
            // What was heard about this host's own logins stays true, under their new marks. The rest
            // comes again, so what is kept is a little older than it.
            let ids = self.seen.iter().flat_map(|(provider, seen)| seen.logins.iter().filter_map(move |l| Some((provider, l.id.as_ref()?))));
            let marks: HashMap<String, String> = ids.map(|(provider, id)| (mark(&shared.key, provider, id), mark(&said.key, provider, id))).collect();
            let old = std::mem::take(shared);
            let renamed = |f: Facts| {
                let blocks = f.blocks.into_iter().filter_map(|b| Some(Block { login: marks.get(&b.login)?.clone(), ..b }));
                Facts { version: f.version - 1, blocks: blocks.collect() }
            };
            *shared = Shared {
                key: said.key,
                mine: Facts { version: old.mine.version, blocks: Vec::new() },
                heard: old.heard.into_iter().map(|(host, facts)| (host, renamed(facts))).collect(),
                void: old.void.into_iter().filter_map(|(login, since)| Some((marks.get(&login)?.clone(), since))).collect(),
            };
            self.news = true;
        }
        for (host, facts) in said.hosts {
            if host == me {
                // From before this host lost its file.
                if facts.version > shared.mine.version {
                    shared.mine.version = facts.version + 1;
                    self.news = true;
                }
            } else if facts.version > now - KEEP && shared.heard.get(&host).is_none_or(|known| known.version < facts.version) {
                shared.heard.insert(host, facts);
                self.news = true;
            }
        }
        shared.heard.retain(|_, f| f.version > now - KEEP);
        let Shared { heard, void, .. } = shared;
        void.retain(|(login, since)| heard.values().flat_map(|f| &f.blocks).any(|b| b.login == *login && b.since == *since));
        changed
    }

    /// Providers with limits elsewhere for which this host's logins are not known, or not lately.
    fn unread(&self, now: i64) -> BTreeSet<String> {
        let blocks = self.stored.shared.heard.values().flat_map(|f| &f.blocks).filter(|b| !b.low && b.until > now);
        blocks.map(|b| &b.provider).filter(|p| self.seen.get(*p).is_none_or(|s| s.at < now - CHECK_EVERY)).cloned().collect()
    }
}

impl Agents {
    pub(super) fn quota_exchange(self: &Arc<Self>, said: Exchange) -> ApiResult<Exchange> {
        if current_peer().is_none() {
            return Err(ApiError::new("forbidden", "only linked hosts exchange limits"));
        }
        self.take_in(said);
        Ok(self.quota.locks.lock().exchange(self.host_id()))
    }

    fn take_in(self: &Arc<Self>, said: Exchange) -> bool {
        let now = self.quota.now();
        let (changed, unread) = self.quota.edit(|q| (q.merge(said, self.host_id(), now), q.unread(now)));
        for provider in unread {
            self.check_logins(provider);
        }
        changed
    }

    /// Exchange limits with the linked `host`, which has news or came online.
    pub(crate) fn limits_told_by(self: &Arc<Self>, host: String) {
        let me = self.clone();
        self.handle().spawn(async move {
            // Once more when the keys differed.
            for _ in 0..3 {
                let known = me.quota.locks.lock().exchange(me.host_id());
                let key = known.key.clone();
                let Ok(orchestrator) = me.orch() else { return };
                let said = match orchestrator.call(Some(host.clone()), "quota.exchange".to_owned(), json!(known)).await {
                    Ok(said) => said,
                    Err(err) => return tracing::debug!(host, %err, "no exchange of limits"),
                };
                let Ok(said) = serde_json::from_value::<Exchange>(said) else { return };
                me.quota.locks.lock().linked.insert(host.clone());
                me.take_in(said);
                if me.quota.locks.lock().stored.shared.key == key {
                    return;
                }
            }
        });
    }

    pub(crate) fn limits_forget(&self, host: &str) {
        self.quota.edit(|q| {
            q.linked.remove(host);
            q.stored.shared.heard.remove(host);
        });
    }

    /// Tell the linked hosts when something about the limits changes (once, at startup).
    pub(super) fn start_sharing(self: &Arc<Self>) {
        let (me, news) = (Arc::downgrade(self), self.quota.clone());
        self.handle().spawn(async move {
            loop {
                news.news.notified().await;
                let Some(agents) = me.upgrade() else { return };
                agents.emitter.emit(events::QUOTA_CHANGED, &json!({}));
                let hosts = agents.linked_hosts().await.map(|(_, hosts)| hosts).unwrap_or_default();
                for host in hosts.into_iter().filter(|h| h.online) {
                    agents.limits_told_by(host.id);
                }
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::super::Seen;
    use super::*;
    use crate::usage::Login;

    const HOUR: i64 = 3_600_000;

    /// A host with these logins at `anthropic`.
    fn host(logins: &[&str]) -> Locks {
        let mut q = Locks::default();
        log_in(&mut q, logins);
        q.settle(1);
        q
    }

    fn log_in(q: &mut Locks, logins: &[&str]) {
        let logins = logins.iter().map(|id| Login { key: (*id).into(), id: Some((*id).into()), limits: Vec::new() }).collect();
        q.seen.insert("anthropic".into(), Seen { at: 1, logins });
    }

    fn blocked(q: &mut Locks, model: &str, reach: Reach, until: i64, now: i64) {
        q.hit("anthropic", model, until, now);
        q.stored.locks.last_mut().unwrap().reach = Some(reach);
        q.settle(now);
    }

    /// `a` is linked to `b`: it asks until both have the same key.
    fn meet(a: (&str, &mut Locks), b: (&str, &mut Locks), now: i64) {
        for _ in 0..3 {
            b.1.merge(a.1.exchange(a.0), b.0, now);
            b.1.settle(now);
            a.1.merge(b.1.exchange(b.0), a.0, now);
            a.1.settle(now);
        }
    }

    fn held(q: &Locks, model: &str) -> Option<i64> {
        q.active("anthropic", model).map(|l| l.until)
    }

    /// Whoever has the smallest key: the others change theirs at some point.
    #[test]
    fn a_limit_elsewhere_counts_when_it_blocks_every_login_here() {
        for order in 0..256 {
            let ranks = [order & 3, order >> 2 & 3, order >> 4 & 3, order >> 6];
            if (0..4).all(|rank| ranks.contains(&rank)) {
                a_limit_elsewhere_counts(ranks);
            }
        }
    }

    fn a_limit_elsewhere_counts(ranks: [u32; 4]) {
        let (mut home, mut a, mut b, mut c) = (host(&["x"]), host(&["x"]), host(&["x", "y"]), host(&["z"]));
        for (q, rank) in [&mut home, &mut a, &mut b, &mut c].into_iter().zip(ranks) {
            q.stored.shared.key = format!("{rank:040}");
        }
        blocked(&mut a, "opus", Reach::Provider, 3 * HOUR, 10);
        // Through `home`, whichever way the links go.
        meet(("home", &mut home), ("a", &mut a), 20);
        assert_eq!(held(&home, "opus"), Some(3 * HOUR));
        meet(("home", &mut home), ("b", &mut b), 20);
        assert_eq!(held(&home, "opus"), Some(3 * HOUR), "another key frees nobody: {ranks:?}");
        meet(("c", &mut c), ("home", &mut home), 20);
        assert_eq!(held(&home, "opus"), Some(3 * HOUR), "another key frees nobody: {ranks:?}");
        meet(("home", &mut home), ("a", &mut a), 21);
        meet(("home", &mut home), ("b", &mut b), 21);
        meet(("c", &mut c), ("home", &mut home), 21);
        assert_eq!((held(&home, "haiku"), held(&b, "opus"), held(&c, "opus")), (Some(3 * HOUR), None, None), "{ranks:?}");
        // `y` is blocked, too, for one tier only: `b` has nothing left for that one, until `y` is back.
        log_in(&mut c, &["y"]);
        blocked(&mut c, "claude-fable-5", Reach::Pool("fable".into()), 2 * HOUR, 30);
        meet(("c", &mut c), ("home", &mut home), 31);
        meet(("home", &mut home), ("b", &mut b), 31);
        assert_eq!((held(&b, "claude-fable-5"), held(&b, "opus")), (Some(2 * HOUR), None));
        // `a` goes on: here the first agent tries.
        a.stored.locks.clear();
        a.settle(40);
        meet(("home", &mut home), ("a", &mut a), 41);
        assert!(held(&home, "opus").is_none() && home.stored.locks[0].trying);
    }

    #[test]
    fn what_proved_to_be_over_here_does_not_come_back() {
        let (mut home, mut a) = (host(&["x"]), host(&["x"]));
        blocked(&mut a, "opus", Reach::Provider, 3 * HOUR, 10);
        meet(("home", &mut home), ("a", &mut a), 20);
        assert_eq!(home.answered("anthropic", "opus", 25).len(), 1);
        home.settle(30);
        meet(("home", &mut home), ("a", &mut a), 31);
        assert!(home.stored.locks.is_empty());
        // The next one does.
        a.stored.locks[0].trying = true;
        blocked(&mut a, "opus", Reach::Provider, 9 * HOUR, 4 * HOUR);
        meet(("home", &mut home), ("a", &mut a), 4 * HOUR + 1);
        assert_eq!(held(&home, "opus"), Some(9 * HOUR));
        // Ran into here as well: from now on it is this host's own.
        home.hit("anthropic", "opus", 9 * HOUR, 4 * HOUR + 2);
        a.stored.locks.clear();
        a.settle(4 * HOUR + 3);
        home.settle(4 * HOUR + 3);
        meet(("home", &mut home), ("a", &mut a), 4 * HOUR + 4);
        assert_eq!(held(&home, "opus"), Some(9 * HOUR));
    }

    #[test]
    fn nothing_about_an_account_leaves_the_host() {
        let mut a = host(&["someone@example.com"]);
        blocked(&mut a, "opus", Reach::Provider, HOUR, 10);
        let (said, other) = (serde_json::to_string(&a.exchange("a")).unwrap(), mark("another key", "anthropic", "someone@example.com"));
        assert!(!said.contains("someone") && said.contains(&mark(&a.stored.shared.key, "anthropic", "someone@example.com")) && !said.contains(&other));
    }
}
