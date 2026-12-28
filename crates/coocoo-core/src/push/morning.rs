//! The morning message: once a day, at the time a device set, everything that is open for the
//! user on this and the linked hosts, as one notification.
//!
//! - **Who sends**: the daemon that holds finished turns back for a device also sends the message
//!   to it. So nothing depends on another host being there, and a device without a morning message
//!   has nothing held back.
//! - **Exactly one** for a device registered with several linked daemons: a daemon whose message
//!   arrived tells the hosts it covers ([`Push::covered`]), and they leave theirs out. Of daemons
//!   that see the same hosts one goes first ([`gives_way`]). The others wait [`GRACE_MS`] for
//!   its word and then send themselves: in doubt two messages, never none.
//! - **Once a day**: the settled calendar day of the device's zone is stored after the message is
//!   out, so a daemon that was down at the time sends it when it is back, and a clock that is set
//!   back does not repeat it.
//! - Clients that show notifications themselves (the desktop app, a tab without Web Push) ask with
//!   `push.poll` instead of being pushed to.

use coocoo_proto::{HostInfo, OpenItem, OpenKind};
use std::collections::HashSet;

use futures_util::future::join_all;
use jiff::tz::TimeZone;
use jiff::{Timestamp, Zoned};

use super::*;

/// So long after it a reminder is still made up for.
const REMIND_LATE_MS: i64 = 12 * 3_600_000;
const TICK: Duration = Duration::from_secs(20);
/// How long the message waits for a linked host that is not there (yet), or for the word of a host
/// that goes first.
pub(super) const GRACE_MS: i64 = 120_000;
/// After a push service refused or did not answer.
pub(super) const RETRY_MS: i64 = 300_000;
const ASK_TIMEOUT: Duration = Duration::from_secs(10);
/// Of what is held back after the user set another or no time.
const DEFAULT_AT: i16 = 8 * 60;
const MAX_NAME: usize = 40;
/// Bytes; more than a line per device, as it is the only message of the day.
const MAX_TEXT: usize = 400;

/// A message that is due but not out.
#[derive(Clone, Copy)]
pub(super) struct Wait {
    since: i64,
    not_before: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct OpenParams {
    today: String,
    until: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct RemindedParams {
    since: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CoveredParams {
    device_key: String,
    /// The device's calendar day of that message.
    day: String,
    hosts: Vec<String>,
    needs_you: bool,
    finished: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct PollParams {
    client_id: String,
    #[serde(default)]
    device: String,
    device_key: Option<String>,
    prefs: Option<PrefsPatch>,
    #[serde(default)]
    held: Vec<String>,
}

/// What the hosts answered.
#[derive(Default)]
struct Found {
    items: Vec<OpenItem>,
    /// Hosts whose list is complete.
    asked: Vec<String>,
    away: Vec<HostInfo>,
    /// Hosts whose Coocoo has no `push.open`: only their agents are counted.
    older: Vec<HostInfo>,
}

/// `HH:MM` as minutes of the day.
fn minutes(at: &str) -> Option<i16> {
    let (h, m) = at.split_once(':')?;
    let (h, m): (i16, i16) = (h.parse().ok()?, m.parse().ok()?);
    ((0..24).contains(&h) && (0..60).contains(&m)).then_some(h * 60 + m)
}

impl PushSubscription {
    pub(super) fn new(client_id: &str, now: i64) -> Self {
        let mut sub = Self {
            endpoint: String::new(),
            keys: PushKeys::default(),
            client_id: client_id.to_owned(),
            device: String::new(),
            prefs: PushPrefs::default(),
            device_key: None,
            day: None,
            held: BTreeSet::new(),
            created_at: now,
            last_seen: now,
        };
        sub.begin(now);
        sub
    }

    /// The client shows notifications itself.
    pub(super) fn itself(&self) -> bool {
        self.endpoint.is_empty()
    }

    fn key(&self) -> String {
        if self.itself() { format!("client:{}", self.client_id) } else { self.endpoint.clone() }
    }

    /// When its morning message comes; `None`: it has none, everything goes out at once.
    fn morning(&self) -> Option<i16> {
        minutes(&self.prefs.morning_at).filter(|_| !self.prefs.at_once)
    }

    pub(super) fn holds_finished(&self) -> bool {
        self.prefs.finished && self.morning().is_some()
    }

    /// Whether it is pushed something of `kind` at once.
    pub(super) fn wants(&self, kind: &str) -> bool {
        !self.itself()
            && match kind {
                "needs_you" | "urgent" | "due" => self.prefs.needs_you,
                "finished" => self.prefs.finished && !self.holds_finished(),
                "failed" | "paused" | "resumed" => self.prefs.finished,
                _ => false,
            }
    }

    pub(super) fn local(&self, now: i64) -> Zoned {
        let zone = self.prefs.time_zone.as_deref().and_then(|name| TimeZone::get(name).ok()).unwrap_or_else(TimeZone::system);
        Timestamp::from_millisecond(now).unwrap_or_default().to_zoned(zone)
    }

    /// The first message is the next one at its time, not one for a time that has passed.
    fn begin(&mut self, now: i64) {
        let local = self.local(now);
        let passed = local.hour() as i16 * 60 + local.minute() as i16 >= self.morning().unwrap_or(DEFAULT_AT);
        let day = if passed { Some(local.date()) } else { local.date().yesterday().ok() };
        self.day = day.map(|d| d.to_string());
    }

    pub(super) fn change(&mut self, prefs: PrefsPatch, now: i64) {
        let (before, zone) = (self.morning(), self.prefs.time_zone.clone());
        prefs.apply(&mut self.prefs);
        if zone.is_none() && self.prefs.time_zone.is_some() && self.created_at == now {
            // Until now the zone of this host stood in for that of the new device.
            return self.begin(now);
        }
        let Some(at) = self.morning().filter(|at| before != Some(*at)) else { return };
        let local = self.local(now);
        // A later time today counts today; what was held back before still comes in any case.
        if at > local.hour() as i16 * 60 + local.minute() as i16 || (before.is_none() && self.held.is_empty()) {
            self.begin(now);
        }
    }

    /// The day whose message is due at `now`, and when that day ends.
    fn due(&self, now: i64) -> Option<(String, i64)> {
        let at = match self.morning() {
            Some(at) => at,
            None if self.held.is_empty() => return None,
            None => DEFAULT_AT,
        };
        let local = self.local(now);
        let day = local.date().to_string();
        if self.day.as_deref() == Some(&day) || (local.hour() as i16) * 60 + (local.minute() as i16) < at {
            return None;
        }
        let end = local.tomorrow().and_then(|t| t.start_of_day()).map_or(now + 86_400_000, |t| t.timestamp().as_millisecond());
        Some((day, end))
    }
}

/// Devices registered before there was a morning message get it from now on.
pub(super) fn begin_all(mut subs: Vec<PushSubscription>, store: &Path) -> Vec<PushSubscription> {
    let mut changed = false;
    for sub in subs.iter_mut().filter(|s| s.day.is_none()) {
        sub.begin(now_ms());
        changed = true;
    }
    if changed {
        let _ = write_json_atomic(store, &subs);
    }
    subs
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// `items` once each, in the order of [`OpenKind`], the oldest first.
fn arrange(mut items: Vec<OpenItem>, prefs: &PushPrefs) -> Vec<OpenItem> {
    items.retain(|i| if i.kind == OpenKind::Finished { prefs.finished } else { prefs.needs_you });
    items.sort_by_key(|i| (i.kind, i.ts));
    let mut seen = HashSet::new();
    items.retain(|i| i.same.as_ref().is_none_or(|same| seen.insert(same.clone())));
    items
}

/// Title and text; `None` when nothing is open. A host that is away counts as something when
/// finished turns of it were held back.
fn text(found: &Found, items: &[OpenItem], sub: &PushSubscription) -> Option<(String, String)> {
    if items.is_empty() && !found.away.iter().any(|h| sub.held.contains(&h.id)) {
        return None;
    }
    let names = sub.prefs.agent_names;
    let title = match items.len() {
        0 => "Finished turns on a host that is away".to_owned(),
        n => format!("{} for you today", count(n, "thing", "things")),
    };
    let of = |kind| items.iter().filter(|i| i.kind == kind).count();
    let counts: Vec<String> = [
        (OpenKind::Urgent, "urgent", "urgent"),
        (OpenKind::Waiting, "agent waits for you", "agents wait for you"),
        (OpenKind::Due, "due", "due"),
        (OpenKind::Decision, "decision", "decisions"),
        (OpenKind::Todo, "to-do", "to-dos"),
        (OpenKind::Finished, "finished turn", "finished turns"),
    ]
    .into_iter()
    .filter_map(|(kind, one, many)| Some(of(kind)).filter(|n| *n > 0).map(|n| count(n, one, many)))
    .collect();
    let mut lines = vec![counts.join(", ")];
    if names {
        let mut first: Vec<String> = Vec::new();
        for name in items.iter().map(|i| format!("“{}”", truncate(i.agent.trim(), MAX_NAME))).filter(|n| n != "“”") {
            if first.len() < 2 && !first.contains(&name) {
                first.push(name);
            }
        }
        lines.push(first.join(", "));
    }
    let hosts = |hosts: &[HostInfo]| match hosts {
        [one] if names => truncate(&one.name, MAX_NAME),
        [a, b] if names => format!("{} and {}", truncate(&a.name, MAX_NAME), truncate(&b.name, MAX_NAME)),
        [a, rest @ ..] if names => format!("{} and {} other hosts", truncate(&a.name, MAX_NAME), rest.len()),
        _ => count(hosts.len(), "linked host", "linked hosts"),
    };
    if !found.away.is_empty() {
        lines.push(format!("Without {} (away)", hosts(&found.away)));
    }
    if !found.older.is_empty() {
        lines.push(format!("Only the agents of {} (older Coocoo)", hosts(&found.older)));
    }
    lines.retain(|l| !l.is_empty());
    Some((title, truncate(&lines.join("\n"), MAX_TEXT)))
}

/// What a host without `push.open` says about its agents (`agents.list`).
fn of_older(host: &str, agents: &Value) -> Vec<OpenItem> {
    let item = |a: &Value| {
        let kind = match a["status"].as_str()? {
            "stopped" => return None,
            "waiting" | "error" => OpenKind::Waiting,
            _ if a["pendingRequests"].as_u64().unwrap_or(0) > 0 => OpenKind::Waiting,
            _ if a["unread"] == true => OpenKind::Finished,
            _ => return None,
        };
        let same = (kind == OpenKind::Waiting).then(|| format!("agent:{host}:{}", a["id"].as_str().unwrap_or_default()));
        Some(OpenItem { kind, agent: a["title"].as_str().unwrap_or_default().to_owned(), ts: a["lastActivityAt"].as_i64().unwrap_or(0), same })
    };
    agents.as_array().into_iter().flatten().filter_map(item).collect()
}

/// Everything open on this host and, asked at the same time, on the linked ones.
async fn collect(app: &App, today: &str, until: i64) -> Found {
    let mut found = Found { items: app.agents.open_for_user(today, until), asked: vec![app.host_id.clone()], ..Found::default() };
    let peers = app.peers.read().clone();
    let answers = join_all(peers.iter().map(|peer| async move {
        let ask = async {
            match peer.request("push.open", json!({ "today": today, "until": until })).await {
                Ok(raw) => serde_json::from_str::<Vec<OpenItem>>(raw.get()).map(|items| (items, false)).map_err(ApiError::internal),
                Err(err) if err.code == "unknown_method" => {
                    let raw = peer.request("agents.list", json!({})).await?;
                    let agents = serde_json::from_str(raw.get()).map_err(ApiError::internal)?;
                    Ok((of_older(&peer.id(), &agents), true))
                }
                Err(err) => Err(err),
            }
        };
        (peer.info(), tokio::time::timeout(ASK_TIMEOUT, ask).await)
    }))
    .await;
    for (host, answer) in answers {
        match answer {
            Ok(Ok((items, older))) => {
                found.items.extend(items);
                if older { found.older.push(host) } else { found.asked.push(host.id) }
            }
            _ => found.away.push(host),
        }
    }
    found
}

impl Push {
    pub(super) fn start_mornings(self: &Arc<Self>, app: &Arc<App>) {
        let (me, app, mut shutdown) = (self.clone(), app.clone(), app.shutdown.subscribe());
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            let mornings = async {
                let mut heard = HashSet::new();
                loop {
                    tick.tick().await;
                    me.missed_reminders(&app, &mut heard).await;
                    me.mornings(&app, now_ms()).await;
                }
            };
            tokio::select! {
                _ = shutdown.wait_for(|stop| *stop) => {}
                _ = mornings => {}
            }
        });
    }

    /// Reminders that went out while this host was down or not linked: asked for once whenever a
    /// host is (back) there. `heard`: those that have answered since.
    pub(super) async fn missed_reminders(self: &Arc<Self>, app: &App, heard: &mut HashSet<String>) {
        let since = now_ms() - REMIND_LATE_MS;
        let covers = |host: &str| host == app.host_id || app.peer(host).is_some_and(|l| l.info().online);
        if heard.insert(app.host_id.clone()) {
            for need in app.agents.reminded_since(since) {
                self.remind(&Source { host: &app.host_id, link: None, covers: &covers }, &need);
            }
        }
        let peers = app.peers.read().clone();
        for peer in &peers {
            let id = peer.id();
            if !peer.info().online {
                heard.remove(&id);
            } else if !heard.contains(&id) {
                let needs: Vec<Need> = match tokio::time::timeout(ASK_TIMEOUT, peer.request("push.reminded", json!({ "since": since }))).await {
                    Ok(Ok(raw)) => serde_json::from_str(raw.get()).unwrap_or_default(),
                    Ok(Err(err)) if err.code == "unknown_method" => Vec::new(),
                    _ => continue,
                };
                for need in &needs {
                    self.remind(&Source { host: &id, link: Some(peer), covers: &covers }, need);
                }
                heard.insert(id);
            }
        }
    }

    /// Send every message that is due at `now`.
    pub(super) async fn mornings(&self, app: &App, now: i64) {
        let due: Vec<PushSubscription> = self.subscriptions.lock().iter().filter(|s| !s.itself() && s.due(now).is_some()).cloned().collect();
        for sub in due {
            let Some((day, payload, asked)) = self.compose(app, &sub, now).await else { continue };
            let Some(payload) = payload else {
                self.settle(&sub.key(), &day);
                continue;
            };
            match self.send(&sub, &payload).await {
                Ok(()) => {
                    self.settle(&sub.key(), &day);
                    tell_covered(app, &sub, &day, &asked).await;
                }
                Err(err) => {
                    tracing::warn!(client = %sub.client_id, "the morning message did not go out: {err}");
                    if let Some(wait) = self.waits.lock().get_mut(&sub.key()) {
                        wait.not_before = now + RETRY_MS;
                    }
                }
            }
        }
    }

    /// The message for `sub`, the day it settles and the hosts it covers, once it is due and
    /// nothing is to be waited for; without a payload nothing is open.
    async fn compose(&self, app: &App, sub: &PushSubscription, now: i64) -> Option<(String, Option<Payload>, Vec<String>)> {
        let (day, until) = sub.due(now)?;
        let wait = *self.waits.lock().entry(sub.key()).or_insert(Wait { since: now, not_before: now });
        // `abs_diff`: the clock may have been set back meanwhile.
        if now < wait.not_before && now.abs_diff(wait.not_before) <= RETRY_MS as u64 {
            return None;
        }
        let missing = app.peers.read().iter().any(|p| !p.info().online);
        if (missing || (sub.device_key.is_some() && gives_way(app))) && now.abs_diff(wait.since) < GRACE_MS as u64 {
            return None;
        }
        let found = collect(app, &day, until).await;
        let items = arrange(found.items.clone(), &sub.prefs);
        let payload = text(&found, &items, sub).map(|(title, body)| Payload { title, body, hash: "#/".to_owned(), tag: "morning".to_owned(), always: true, silent: false });
        Some((day, payload, found.asked))
    }

    /// The message of `day` is out, or nothing was open. `false` when it was settled already.
    fn settle(&self, key: &str, day: &str) -> bool {
        self.waits.lock().remove(key);
        let mut subs = self.subscriptions.lock();
        let Some(sub) = subs.iter_mut().find(|s| s.key() == key && s.day.as_deref() != Some(day)) else { return false };
        sub.day = Some(day.to_owned());
        sub.held.clear();
        self.save(&subs);
        true
    }

    /// `push.open`: what is open on this host, for the message a linked one puts together.
    pub(super) fn open(&self, app: &App, p: OpenParams) -> ApiResult<Value> {
        ok(app.agents.open_for_user(&p.today, p.until))
    }

    /// `push.reminded`: open entries of this host the user was reminded of since then, for a linked
    /// one that may have missed it.
    pub(super) fn reminded(&self, app: &App, p: RemindedParams) -> ApiResult<Value> {
        ok(app.agents.reminded_since(p.since))
    }

    /// `push.covered`: a linked host's message with everything of this one reached the device.
    /// This host leaves its own out, unless that would have said more.
    pub(super) fn covered(&self, app: &App, p: CoveredParams) -> ApiResult<Value> {
        let all = p.hosts.contains(&app.host_id) && app.peers.read().iter().all(|l| p.hosts.contains(&l.id()));
        let same = |s: &&PushSubscription| {
            s.device_key.as_ref() == Some(&p.device_key) && (p.needs_you || !s.prefs.needs_you) && (p.finished || !s.prefs.finished)
        };
        let covered: Vec<String> = if all { self.subscriptions.lock().iter().filter(same).map(PushSubscription::key).collect() } else { Vec::new() };
        for key in covered {
            self.settle(&key, &p.day);
        }
        Ok(json!({}))
    }

    /// `push.poll`: a running client says what it held back (`held`: the hosts) and learns whether
    /// to hold finished turns back (`hold`), and the morning message once it is due, if it shows
    /// notifications itself.
    pub(super) async fn poll(&self, app: &App, p: PollParams, now: i64) -> ApiResult<Value> {
        if p.client_id.is_empty() || p.client_id.chars().count() > 64 {
            return Err(ApiError::invalid("`clientId` must have 1 to 64 characters"));
        }
        let known: Vec<String> = std::iter::once(app.host_id.clone()).chain(app.peers.read().iter().map(|l| l.id())).collect();
        let sub = {
            let mut subs = self.subscriptions.lock();
            let i = match subs.iter().position(|s| s.client_id == p.client_id) {
                Some(i) => i,
                None => {
                    subs.push(PushSubscription { last_seen: 0, ..PushSubscription::new(&p.client_id, now) });
                    subs.len() - 1
                }
            };
            let sub = &mut subs[i];
            let before = (sub.prefs.clone(), sub.held.len(), sub.device_key.clone());
            if let Some(prefs) = p.prefs {
                sub.change(prefs, now);
            }
            sub.held.extend(p.held.into_iter().filter(|h| known.contains(h)));
            sub.device_key = p.device_key.and_then(device_key).or(sub.device_key.take());
            // Asked every minute: written only when something changed, else once a day.
            if before != (sub.prefs.clone(), sub.held.len(), sub.device_key.clone()) || sub.last_seen < now - 86_400_000 {
                if !p.device.is_empty() {
                    sub.device = p.device;
                }
                sub.last_seen = now;
                self.save(&subs);
            }
            subs[i].clone()
        };
        let mut message = None;
        if sub.itself()
            && let Some((day, payload, asked)) = self.compose(app, &sub, now).await
            // Another window of the client may have got it meanwhile.
            && self.settle(&sub.key(), &day)
            && payload.is_some()
        {
            message = payload;
            tell_covered(app, &sub, &day, &asked).await;
        }
        Ok(json!({ "hold": sub.holds_finished(), "message": message }))
    }
}

/// Whether a daemon linked to this one goes first: it sees more than this one, or both see each
/// other and its id is the smaller one.
fn gives_way(app: &App) -> bool {
    let linked: Vec<String> = app.linked_from.lock().values().cloned().collect();
    linked.iter().any(|id| *id < app.host_id || app.peer(id).is_none_or(|p| !p.info().online))
}

/// Tell the hosts in the message `sub` got that they need not send it one.
async fn tell_covered(app: &App, sub: &PushSubscription, day: &str, hosts: &[String]) {
    let Some(key) = &sub.device_key else { return };
    let peers = app.peers.read().clone();
    let p = json!({ "deviceKey": key, "day": day, "hosts": hosts, "needsYou": sub.prefs.needs_you, "finished": sub.prefs.finished });
    join_all(peers.iter().filter(|l| hosts.contains(&l.id())).map(|l| tokio::time::timeout(ASK_TIMEOUT, l.request("push.covered", p.clone())))).await;
}

#[cfg(test)]
mod tests;
