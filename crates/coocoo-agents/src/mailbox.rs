//! Reports and passed-on requests between agents of linked hosts.
//!
//! A peer link goes one way (the home daemon calls the peer), so the host of the agent that works
//! keeps what is due and the owner's host fetches it:
//!
//! - **Handing out**: the owner's tool sends `agents.prompt`/`agents.create`/`boards.cardStart`
//!   with a `report` id. The target's host notes it as a [`Watch`] of the calling agent (who that
//!   is comes from the request's origin, not from its parameters) and the owner's host as an
//!   [`Awaited`] with that id.
//!   Every message has a watch of its own; one report may settle several.
//! - **Mail**: what ends a watch (or a passed-on request) becomes a [`Mail`] with a growing `seq`
//!   in [`Mailbox`] (`<data_dir>/fleet-mail.json`), announced with the event `fleet.mail`. The
//!   owner's host fetches it with `fleet.mail`, writes it into the owner's `meta.json` and only
//!   then acknowledges it, which deletes it here. Fetched again after a crash in between, a mail
//!   whose watch is settled (or whose `seq` was seen) is dropped: every report arrives once.
//! - **News** about entries of “Needs you” ([`News`]) go the same way beside the mail, where an older
//!   Coocoo does not look: it never gets them, and nothing else is held up.
//! - **Reconciling**: every fetch also names the watches and passed-on requests still open here;
//!   what the owner's host has beyond them can never be settled and is dropped.
//! - Fetches happen when a link comes up, on `fleet.mail`, after handing out, and once a minute
//!   while something is open.

use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;

use coocoo_proto::insights::{Actor, current_origin, current_peer};
use coocoo_proto::util::{now_ms, write_json_atomic};
use coocoo_proto::{AgentRef, ApiError, ApiResult, ItemKind, UiRequest, events};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::relay::RelayAgain;
use crate::report::{Awaited, Order, Outcome, Report, Told, Topic, together};
use crate::state::{Agent, Life};
use crate::{Agents, write_meta};

/// Instead of an answer from a Coocoo up to 0.26 that may be about something else.
const UNSORTED: &str = "(Coocoo: an older Coocoo runs on its host, which does not say what an answer is about. This one may be about something else, so the text is left out here: coocoo_output shows it.)";
/// Mail and watches of a host that never comes back are dropped after this long.
const KEEP_MS: i64 = 30 * 86_400_000;

/// An agent of another host is owed a report by one of this host's.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Watch {
    pub id: String,
    pub host: String,
    pub owner: String,
    pub agent_id: String,
    pub since: i64,
    /// When the latest report that did not end the watch was made ([`Report::more`]).
    #[serde(default)]
    pub told: i64,
}

/// A request of this host's agent that an agent of another host passed on to the user there.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RemoteRelay {
    pub host: String,
    pub owner: String,
    pub agent_id: String,
    pub request_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub(crate) enum Body {
    /// It answers `watch` and, of the same owner, `also`; with [`Report::more`] `watch` stays open.
    Report {
        watch: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        also: Vec<String>,
        report: Report,
    },
    /// A passed-on request was closed; `report` is missing when there is nothing to act on.
    Closed { agent_id: String, request_id: String, notice: String, report: Option<Report> },
    /// A request that was cut off by a restart here was asked again: pass it on again.
    Relayed { request: UiRequest, title: String, note: Option<String> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Mail {
    pub seq: i64,
    pub owner: String,
    pub body: Body,
}

/// What became of an entry of “Needs you” that `agent_id` added while it worked for `owner`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct News {
    seq: i64,
    owner: String,
    agent_id: String,
    /// Of the agent.
    title: String,
    text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Queued {
    host: String,
    mail: Mail,
}

/// `<data_dir>/fleet-mail.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct Mailbox {
    seq: i64,
    watches: Vec<Watch>,
    pub relays: Vec<RemoteRelay>,
    queue: Vec<Queued>,
    /// With the host each is for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    news: Vec<(String, News)>,
}

impl Mailbox {
    /// Never repeats, also when the file was lost: the clock is past every earlier `seq`.
    fn post(&mut self, host: &str, owner: &str, body: Body) -> String {
        self.prune();
        self.seq = (self.seq + 1).max(now_ms());
        self.queue.push(Queued { host: host.to_owned(), mail: Mail { seq: self.seq, owner: owner.to_owned(), body } });
        host.to_owned()
    }

    fn prune(&mut self) {
        let old = now_ms() - KEEP_MS;
        self.queue.retain(|q| q.mail.seq > old);
        self.news.retain(|(_, n)| n.seq > old);
        self.watches.retain(|w| w.since.max(w.told) > old);
    }
}

/// `fleet.mail`'s result.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Delivery {
    items: Vec<Mail>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    news: Vec<News>,
    /// Ids of the watches of the calling host's agents that are still open.
    watches: Vec<String>,
    /// Passed-on requests still open: `[agentId, requestId]`.
    relays: Vec<(String, String)>,
}

#[derive(Deserialize)]
struct MailParams {
    /// Everything up to this `seq` was stored by the caller.
    ack: Option<i64>,
}

pub(crate) fn load(path: &std::path::Path) -> Mailbox {
    let mut mailbox: Mailbox = match coocoo_proto::util::read_json(path) {
        Ok(stored) => stored.unwrap_or_default(),
        Err(err) => {
            tracing::warn!(path = %path.display(), "unreadable fleet mail: {err}");
            Mailbox::default()
        }
    };
    mailbox.prune();
    mailbox
}

/// Hand-outs on their way: a fetch meanwhile neither settles nor drops them.
pub(crate) struct HandingOut<'a> {
    agents: &'a Agents,
    pub watch: String,
}

impl Drop for HandingOut<'_> {
    fn drop(&mut self) {
        self.agents.handing_out.lock().remove(&self.watch);
    }
}

impl Agents {
    // ─── the working agent's host ─────────────────────────────────────────────────────────

    /// Run `f` on the mailbox; persist it when `f` says it changed, and announce new mail to the
    /// hosts `f` returns.
    pub(crate) fn mailbox<R>(&self, f: impl FnOnce(&mut Mailbox) -> (R, bool, Vec<String>)) -> R {
        let (result, hosts) = {
            let mut mailbox = self.mail.lock();
            let (result, changed, hosts) = f(&mut mailbox);
            if changed && let Err(err) = write_json_atomic(&self.mail_file, &*mailbox) {
                tracing::error!(%err, "cannot persist the fleet mail");
            }
            (result, hosts)
        };
        for host in hosts.into_iter().collect::<HashSet<_>>() {
            self.emitter.emit(events::FLEET_MAIL, &json!({ "hostId": host }));
        }
        result
    }

    /// The request being handled asks for a report (`report`: its watch id) of `target`'s answer:
    /// note it for the agent that sent it, of this host or a linked one. `false` when nothing is
    /// owed: the request comes from no agent, or `target` works for it and this message answers it.
    pub(crate) fn watch(&self, watch: Option<&str>, target: &Agent) -> bool {
        let Some(id) = watch.filter(|w| !w.is_empty()) else { return false };
        let Some(owner) = current_origin().filter(|o| o.actor == Actor::Agent).and_then(|o| o.agent_id) else { return false };
        let Some(host) = current_peer() else { return self.await_report(&owner, &target.id, Some(id)) };
        if host.is_empty() {
            return false;
        }
        if target.state.lock().awaiting.iter().any(|a| a.agent_id == owner && a.host.as_deref() == Some(host.as_str())) {
            return false;
        }
        let watch = Watch { id: id.to_owned(), host, owner, agent_id: target.id.clone(), since: now_ms(), told: 0 };
        self.mailbox(|m| {
            m.watches.push(watch);
            (true, true, Vec::new())
        })
    }

    /// The prompt to `target` a watch was noted for did not go out.
    pub(crate) fn unwatch(&self, watch: Option<&str>, target: &Agent) {
        let Some(id) = watch else { return };
        self.unawait(&target.id, id);
        self.mailbox(|m| {
            let before = m.watches.len();
            m.watches.retain(|w| w.id != id);
            ((), m.watches.len() != before, Vec::new())
        });
    }

    /// `target` is owed a report by the agent that sends it this message, an answer to that work:
    /// what it is about.
    pub(crate) fn answers_work(&self, target: &Agent) -> Option<Topic> {
        let from = current_origin().filter(|o| o.actor == Actor::Agent)?.agent_id?;
        let host = current_peer().filter(|host| !host.is_empty());
        let st = target.state.lock();
        st.awaiting.iter().any(|a| a.agent_id == from && a.host == host).then(|| Topic::Reports(st.orders_for(&from)))
    }

    /// An agent of a linked host is owed a report by `agent_id`.
    pub(crate) fn watched(&self, agent_id: &str) -> bool {
        self.mail.lock().watches.iter().any(|w| w.agent_id == agent_id)
    }

    /// Agents of linked hosts that sent `agent_id` the messages `orders`.
    pub(crate) fn watchers(&self, agent_id: &str, orders: &[String]) -> Vec<AgentRef> {
        let mail = self.mail.lock();
        let watches = mail.watches.iter().filter(|w| w.agent_id == agent_id && orders.contains(&w.id));
        watches.map(|w| AgentRef { id: w.owner.clone(), title: String::new(), host_id: Some(w.host.clone()) }).collect()
    }

    /// Tell `owner` on `host` what became of an entry of `agent` in “Needs you”.
    pub(crate) fn mail_news(&self, host: &str, owner: &str, agent: &AgentRef, text: &str) {
        self.mailbox(|m| {
            m.prune();
            m.seq = (m.seq + 1).max(now_ms());
            m.news.push((host.to_owned(), News { seq: m.seq, owner: owner.to_owned(), agent_id: agent.id.clone(), title: agent.title.clone(), text: text.to_owned() }));
            ((), true, vec![host.to_owned()])
        });
    }

    /// What `agent_id` owes agents of linked hosts, for each owner.
    pub(crate) fn watches_by_owner(&self, agent_id: &str) -> Vec<Vec<Order>> {
        let mut owners: BTreeMap<(String, String), Vec<Order>> = BTreeMap::new();
        for w in self.mail.lock().watches.iter().filter(|w| w.agent_id == agent_id) {
            let order = Order { watch: Some(w.id.clone()), since: w.since, told: w.told };
            owners.entry((w.host.clone(), w.owner.clone())).or_default().push(order);
        }
        owners.into_values().collect()
    }

    /// Mail an owner on a linked host what it is told: once, under the newest order that stays
    /// open, else the newest.
    pub(crate) fn mail_told(&self, told: &Told) {
        if told.judged.is_empty() {
            return;
        }
        let is_in = |orders: &[Option<String>], w: &Watch| orders.iter().any(|o| o.as_ref() == Some(&w.id));
        self.mailbox(|m| {
            let mut to: Option<(String, String)> = None;
            let (mut ends, mut stays) = (Vec::new(), Vec::new());
            m.watches.retain_mut(|w| {
                if !is_in(&told.judged, w) {
                    return true;
                }
                w.told = now_ms();
                let over = is_in(&told.ends, w);
                if is_in(&told.orders, w) {
                    to = Some((w.host.clone(), w.owner.clone()));
                    if over { &mut ends } else { &mut stays }.push(w.id.clone());
                }
                !over
            });
            let mut also = ends;
            also.append(&mut stays);
            let hosts = match (to, &told.report, also.pop()) {
                (Some((host, owner)), Some(report), Some(watch)) => vec![m.post(&host, &owner, Body::Report { watch, also, report: report.clone() })],
                _ => Vec::new(),
            };
            ((), true, hosts)
        });
    }

    /// `agent_id` was archived or deleted: it owes nothing any more.
    pub(crate) fn mail_target_gone(&self, agent_id: &str) {
        self.mailbox(|m| {
            let hosts: Vec<String> = m.watches.iter().filter(|w| w.agent_id == agent_id).map(|w| w.host.clone()).collect();
            m.watches.retain(|w| w.agent_id != agent_id);
            // Announced, so the owner's host learns that nothing is coming.
            ((), !hosts.is_empty(), hosts)
        });
    }

    /// Nothing comes any more from agents that are not `there` after a start.
    pub(crate) fn settle_watches(&self, there: impl Fn(&str) -> bool) {
        let watched: HashSet<String> = self.mail.lock().watches.iter().map(|w| w.agent_id.clone()).collect();
        for agent_id in watched.iter().filter(|id| !there(id)) {
            self.mail_target_gone(agent_id);
        }
    }

    /// Request `request_id` of `agent_id` was closed: tell the hosts whose agents passed it on.
    /// `texts` gives the notice and report for an owner.
    pub(crate) fn mail_closed(&self, agent_id: &str, request_id: &str, texts: impl Fn(&str) -> (String, Option<Report>)) {
        self.mailbox(|m| {
            let (closed, kept): (Vec<_>, Vec<_>) =
                std::mem::take(&mut m.relays).into_iter().partition(|r| r.agent_id == agent_id && r.request_id == request_id);
            m.relays = kept;
            // Its “waiting” report is stale now.
            let before = m.queue.len();
            m.queue.retain(|q| {
                !matches!(&q.mail.body, Body::Report { report, .. }
                    if report.outcome == Outcome::Waiting && report.agent_id == agent_id && report.request_id.as_deref() == Some(request_id))
            });
            let changed = !closed.is_empty() || m.queue.len() != before;
            let hosts = closed
                .into_iter()
                .map(|r| {
                    let (notice, report) = texts(&r.owner);
                    m.post(&r.host, &r.owner, Body::Closed { agent_id: r.agent_id, request_id: r.request_id, notice, report })
                })
                .collect();
            ((), changed, hosts)
        });
    }

    /// After a start: some dialogs behind requests passed on elsewhere died with the daemon.
    pub(crate) fn remote_relays_after_restart(&self) {
        let open = self.dialogs_open();
        let relays: Vec<RemoteRelay> = {
            let mut mail = self.mail.lock();
            let (kept, gone) = std::mem::take(&mut mail.relays).into_iter().partition(|r| open.contains(&(r.agent_id.clone(), r.request_id.clone())));
            mail.relays = kept;
            gone
        };
        if relays.is_empty() {
            return;
        }
        for r in &relays {
            if let Ok(target) = self.get(&r.agent_id) {
                let mut st = target.state.lock();
                if !st.deleted && st.life != Life::Stopped {
                    st.relay_again.push(RelayAgain { owner_id: r.owner.clone(), host: Some(r.host.clone()), note: r.note.clone() });
                    drop(st);
                    self.changed(&target);
                }
            }
        }
        self.mailbox(|m| {
            let hosts = relays
                .into_iter()
                .map(|r| {
                    let title = self.summary(&r.agent_id).map_or_else(|| "An agent".to_owned(), |s| format!("“{}”", s.title));
                    let notice = crate::relay::cut_off_notice(&title);
                    m.post(&r.host, &r.owner, Body::Closed { agent_id: r.agent_id, request_id: r.request_id, notice, report: None })
                })
                .collect();
            ((), true, hosts)
        });
    }

    /// Offer `request` again to the agent of a linked host that passed its predecessor on.
    pub(crate) fn mail_relay_again(&self, host: &str, owner: &str, request: &UiRequest, title: &str, note: Option<String>) {
        self.mailbox(|m| {
            m.relays.push(RemoteRelay {
                host: host.to_owned(),
                owner: owner.to_owned(),
                agent_id: request.agent_id.clone(),
                request_id: request.id.clone(),
                note: note.clone(),
            });
            let host = m.post(host, owner, Body::Relayed { request: request.clone(), title: title.to_owned(), note });
            ((), true, vec![host])
        });
    }

    /// `fleet.mail`: what waits for agents of the calling host; `ack` deletes what it stored.
    pub(crate) fn mail_for_peer(&self, p: Value) -> ApiResult<Value> {
        let MailParams { ack } = coocoo_proto::error::params(p)?;
        let peer = self.calling_peer()?;
        let delivery = self.mailbox(|m| {
            let before = m.queue.len() + m.news.len();
            if let Some(ack) = ack {
                m.queue.retain(|q| q.host != peer || q.mail.seq > ack);
                m.news.retain(|(host, n)| *host != peer || n.seq > ack);
            }
            let delivery = Delivery {
                items: m.queue.iter().filter(|q| q.host == peer).map(|q| q.mail.clone()).collect(),
                news: m.news.iter().filter(|(host, _)| *host == peer).map(|(_, n)| n.clone()).collect(),
                watches: m.watches.iter().filter(|w| w.host == peer).map(|w| w.id.clone()).collect(),
                relays: m.relays.iter().filter(|r| r.host == peer).map(|r| (r.agent_id.clone(), r.request_id.clone())).collect(),
            };
            (delivery, m.queue.len() + m.news.len() != before, Vec::new())
        });
        coocoo_proto::error::ok(delivery)
    }

    // ─── the owner's host ─────────────────────────────────────────────────────────────────

    /// Begin handing work to an agent on another host: keeps fetches off the new watch until the
    /// guard drops.
    pub(crate) fn hand_out(&self) -> HandingOut<'_> {
        let watch = coocoo_proto::util::new_id();
        self.handing_out.lock().insert(watch.clone());
        HandingOut { agents: self, watch }
    }

    /// `owner` handed work to `target` on `host` under `watch`.
    pub(crate) fn await_remote(&self, owner: &str, host: &str, target: &str, watch: &str) {
        let Ok(agent) = self.get(owner) else { return };
        let quiet = self.on_round(owner);
        {
            let mut st = agent.state.lock();
            let orders = st.orders();
            st.awaiting.push(Awaited {
                agent_id: target.to_owned(),
                since: now_ms(),
                quiet,
                host: Some(host.to_owned()),
                watch: Some(watch.to_owned()),
                seen: 0,
                orders,
                unsorted: 0,
            });
            st.sync_awaiting();
        }
        // Before the turn can be reported: a crash must not forget it.
        write_meta(&agent);
        self.changed(&agent);
    }

    /// Hosts this host's agents wait for something from.
    pub(crate) fn hosts_awaited(&self) -> HashSet<String> {
        let mut hosts = HashSet::new();
        for agent in self.agents.read().values() {
            let st = agent.state.lock();
            hosts.extend(st.awaiting.iter().filter_map(|a| a.host.clone()));
            hosts.extend(st.relays.iter().filter_map(|r| r.relay.as_ref()?.host_id.clone()));
        }
        hosts
    }

    /// Fetch what waits on `host` for this host's agents, store it, acknowledge it, deliver it.
    pub(crate) async fn fetch_mail(self: &Arc<Self>, host: &str) -> ApiResult<()> {
        let lock = self.mail_fetch.lock().entry(host.to_owned()).or_default().clone();
        let _one = lock.lock().await;
        let mut ack: Option<i64> = None;
        loop {
            // Taken before the call: what is handed out while it runs is not judged by its answer.
            let open = self.open_on(host);
            let delivery: Delivery =
                serde_json::from_value(self.orch()?.call(Some(host.to_owned()), "fleet.mail".to_owned(), json!({ "ack": ack })).await?)?;
            let mut stored = BTreeMap::new();
            let mut last = None;
            let mut held = false;
            for mail in delivery.items {
                let seq = mail.seq;
                match self.receive(host, mail) {
                    Received::Stored(agent) => {
                        stored.insert(agent.id.clone(), agent);
                    }
                    Received::Dropped => {}
                    Received::NotYet => {
                        held = true;
                        break;
                    }
                }
                last = Some(seq);
            }
            for news in delivery.news.into_iter().filter(|_| !held) {
                last = last.max(Some(news.seq));
                if let Ok(owner) = self.get(&news.owner)
                    && self.settled_for(&owner, Some(host), &news.agent_id, &news.title, &news.text)
                {
                    stored.insert(owner.id.clone(), owner);
                }
            }
            if !held && last.is_none() {
                self.drop_unknown(host, open, &delivery.watches, &delivery.relays, &mut stored);
            }
            let owners: Vec<Arc<Agent>> = stored.into_values().collect();
            let written = owners.clone();
            tokio::task::spawn_blocking(move || written.iter().for_each(|agent| write_meta(agent))).await.map_err(ApiError::internal)?;
            for owner in &owners {
                self.changed(owner);
                self.deliver_reports(owner);
            }
            match last {
                Some(seq) => ack = Some(seq),
                None => return Ok(()),
            }
        }
    }

    /// What this host's agents have open on `host`.
    fn open_on(&self, host: &str) -> Vec<Open> {
        let flying = self.handing_out.lock().clone();
        let mut open = Vec::new();
        for agent in self.agents.read().values() {
            let st = agent.state.lock();
            let watches: Vec<String> =
                st.awaiting.iter().filter(|a| a.host.as_deref() == Some(host)).filter_map(|a| a.watch.clone()).filter(|w| !flying.contains(w)).collect();
            let relays: Vec<(String, String)> = st
                .relays
                .iter()
                .filter_map(|r| r.relay.as_ref())
                .filter(|r| r.host_id.as_deref() == Some(host))
                .map(|r| (r.agent_id.clone(), r.request_id.clone()))
                .collect();
            drop(st);
            if !watches.is_empty() || !relays.is_empty() {
                open.push(Open { agent: agent.clone(), watches, relays });
            }
        }
        open
    }

    fn drop_unknown(
        &self,
        host: &str,
        open: Vec<Open>,
        watches: &[String],
        relays: &[(String, String)],
        stored: &mut BTreeMap<String, Arc<Agent>>,
    ) {
        for Open { agent, watches: mine, relays: copies } in open {
            let gone: Vec<&String> = mine.iter().filter(|w| !watches.contains(w)).collect();
            if !gone.is_empty() {
                let mut st = agent.state.lock();
                st.awaiting.retain(|a| a.watch.as_ref().is_none_or(|w| !gone.contains(&w)));
                st.sync_awaiting();
                drop(st);
                stored.insert(agent.id.clone(), agent.clone());
            }
            for (from, request) in copies.iter().filter(|c| !relays.contains(c)) {
                if let Some(title) = self.take_copy(&agent, host, from, request) {
                    self.notice_later(&agent, format!("“{title}”'s request is no longer open."));
                    stored.insert(agent.id.clone(), agent.clone());
                }
            }
        }
    }

    /// Take the copy of request `request_id` of `from` on `host` out of `owner`'s chat; the
    /// asking agent's title, when there was one.
    fn take_copy(&self, owner: &Arc<Agent>, host: &str, from: &str, request_id: &str) -> Option<String> {
        let copy = {
            let mut st = owner.state.lock();
            let at = st.relays.iter().position(|r| {
                r.relay.as_ref().is_some_and(|r| r.host_id.as_deref() == Some(host) && r.agent_id == from && r.request_id == request_id)
            })?;
            let copy = st.relays.remove(at);
            st.sync();
            copy
        };
        self.emit_resolved(&owner.id, &copy.id);
        copy.relay.map(|r| r.agent_title)
    }

    fn receive(&self, host: &str, mail: Mail) -> Received {
        let Ok(owner) = self.get(&mail.owner) else { return Received::Dropped };
        match mail.body {
            Body::Report { watch, also, mut report } => {
                if self.handing_out.lock().contains(&watch) {
                    return Received::NotYet;
                }
                report.foreign |= report.outcome == Outcome::Waiting && !self.is_fleet_coordinator(&owner.id);
                let from = report.agent_id.clone();
                let ended;
                {
                    let mut st = owner.state.lock();
                    let Some(at) = st.awaiting.iter().position(|a| a.watch.as_deref() == Some(watch.as_str()) && a.seen < mail.seq) else {
                        return Received::Dropped;
                    };
                    let answered = |a: &Awaited| a.host.as_deref() == Some(host) && a.watch.as_ref().is_some_and(|w| *w == watch || also.contains(w));
                    report.quiet = st.awaiting[at].quiet;
                    report.orders = together(st.awaiting.iter().filter(|a| answered(a)).map(|a| &a.orders));
                    report.host = Some(host.to_owned());
                    // By this host's clock, as what is owed here.
                    report.at = now_ms();
                    let mut told = true;
                    if !report.sorted && report.is_answer() {
                        // Only the first answer after a message is sure to be about it. What was
                        // handed out before 0.27 was not counted.
                        let order = &mut st.awaiting[at];
                        let before = order.unsorted.max(u32::from(order.seen > 0 && order.orders.is_none()));
                        order.unsorted = before + 1;
                        if before > 0 {
                            report.text = Some(UNSORTED.to_owned());
                            report.shown = Some(String::new());
                            told = before == 1 || !report.more;
                        }
                    }
                    if report.more || report.outcome == Outcome::Waiting {
                        // Those of `also` that ended go with the next look at what is open there.
                        st.awaiting.iter_mut().filter(|a| answered(a)).for_each(|a| a.seen = mail.seq);
                    } else {
                        st.awaiting.retain(|a| !answered(a));
                    }
                    st.sync_awaiting();
                    ended = !st.awaiting.iter().any(|a| a.agent_id == from);
                    if told {
                        st.reports.push(report);
                    }
                }
                if ended {
                    self.improver_handed_back(&owner.id, &from);
                }
                Received::Stored(owner)
            }
            Body::Closed { agent_id, request_id, notice, report } => {
                if self.take_copy(&owner, host, &agent_id, &request_id).is_none() {
                    return Received::Dropped;
                }
                self.notice_later(&owner, notice);
                if let Some(mut report) = report {
                    report.host = Some(host.to_owned());
                    report.quiet = self.on_round(&owner.id);
                    let mut st = owner.state.lock();
                    report.orders = st.orders_for(&agent_id);
                    st.reports.push(report);
                }
                Received::Stored(owner)
            }
            Body::Relayed { request, title, note } => {
                if !self.is_fleet_coordinator(&owner.id) || self.add_relay(&owner, &request, &title, note, Some(host)).is_none() {
                    return Received::Dropped;
                }
                self.notice_later(&owner, format!("“{title}” asks again after its host restarted: passed on here again."));
                Received::Stored(owner)
            }
        }
    }

    /// A dialog on `host` was closed: a “waiting” report about it that was not delivered is stale.
    pub(crate) fn remote_request_resolved(&self, host: &str, request_id: &str) {
        let owners: Vec<Arc<Agent>> = self.agents.read().values().cloned().collect();
        for owner in owners {
            let dropped = {
                let mut st = owner.state.lock();
                let before = st.reports.len();
                st.reports.retain(|r| {
                    !(r.outcome == Outcome::Waiting && r.host.as_deref() == Some(host) && r.request_id.as_deref() == Some(request_id))
                });
                st.reports.len() != before
            };
            if dropped {
                self.changed(&owner);
            }
        }
    }

    /// `host` was unlinked: nothing comes from there any more.
    pub(crate) fn remote_host_gone(self: &Arc<Self>, host: &str) {
        for Open { agent, relays, .. } in self.open_on(host) {
            {
                let mut st = agent.state.lock();
                st.awaiting.retain(|a| a.host.as_deref() != Some(host));
                st.sync_awaiting();
            }
            for (from, request) in &relays {
                self.take_copy(&agent, host, from, request);
            }
            let me = self.clone();
            self.handle().spawn(async move {
                me.push_item(&agent, ItemKind::Notice, "A host this agent had handed work to was unlinked: no report comes from there any more.".to_owned()).await;
                me.changed(&agent);
            });
        }
    }
}

/// What an agent has open on a linked host.
struct Open {
    agent: Arc<Agent>,
    /// Watch ids.
    watches: Vec<String>,
    /// Requests it passed on: `(asking agent, request)`.
    relays: Vec<(String, String)>,
}

enum Received {
    /// It changed this agent, which is to be written before the mail is acknowledged.
    Stored(Arc<Agent>),
    /// Settled before, or its owner is gone.
    Dropped,
    /// Its hand-out has not returned yet: fetch it again.
    NotYet,
}
