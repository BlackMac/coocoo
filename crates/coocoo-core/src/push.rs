//! Web Push (`push.*`): VAPID-authorized push notifications to subscribed devices.
//!
//! A device registers on the daemon it talks to, and a subscription takes messages of that daemon
//! alone (they are signed with its key). So a daemon also pushes the events of the hosts it is
//! linked to, unless the device is registered there, too ([`pushed_by`]).
//!
//! At once go only events somebody's work waits for; finished turns are held back for the
//! device's morning message ([`morning`]), unless it has none. A provider's limit that pauses agents
//! is one message for all of them, which a silent one replaces when they go on.
//!
//! Storage: `<data_dir>/push/subscriptions.json` (atomic writes), VAPID keypair generated
//! once into `<data_dir>/push/vapid.key` (0600). The public key (uncompressed point,
//! base64url) goes to the client for `PushManager.subscribe`.
//!
//! Payloads stay small (notification title/body only, never transcript text): they are
//! readable on the lock screen.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use base64::Engine as _;
use coocoo_proto::bus::BusEvent;
use coocoo_proto::error::{ok, params};
use coocoo_proto::util::{now_ms, read_json, truncate, write_json_atomic};
use coocoo_proto::{ApiError, ApiResult, Need, Paths, QuotaEvent, QuotaNews};
use http_body_util::BodyExt;
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;

/// Shared push HTTP client (rustls, webpki roots).
type PushClient = Client<
    hyper_rustls::HttpsConnector<hyper_util::client::legacy::connect::HttpConnector>,
    http_body_util::Full<hyper::body::Bytes>,
>;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use web_push::{SubscriptionInfo, VapidSignatureBuilder, WebPushMessageBuilder};

use crate::app::App;
use crate::peer::PeerLink;

mod morning;

/// How often dead subscriptions are pruned.
const SWEEP_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Messages are held by the push service for at most this long (TTL, seconds).
const TTL: u32 = 24 * 3600;
/// A subscription whose device has not been seen for this long is pruned.
const STALE_AFTER_MS: i64 = 90 * 24 * 3600 * 1000;
/// Max body bytes of a notification payload.
const MAX_BODY: usize = 200;
/// A push service that has not answered by then has failed.
const SEND_TIMEOUT: Duration = Duration::from_secs(30);
/// Visible clients report every 30 s (`push.ack`); one that is silent for longer is gone.
const PRESENT_FOR: Duration = Duration::from_secs(90);
/// A linked host that has not said by then what a push needs to know is not waited for.
const LINK_TIMEOUT: Duration = Duration::from_secs(5);
/// Who sends (VAPID `sub`). Apple refuses every message (403 `BadJwtToken`) when it is an
/// address under `localhost`.
const SENDER: &str = "https://coocoo.dev";
const EXPIRED: &str = "the push service no longer knows this device: switch notifications off and on again on it";

/// One registered device.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PushSubscription {
    /// Browser push endpoint (capability URL: secret, never logged). Empty for a client that
    /// shows notifications itself while it runs (`push.poll`: the desktop app, a tab without
    /// Web Push).
    pub endpoint: String,
    /// Encryption keys of the subscription (base64url).
    pub keys: PushKeys,
    /// Client installation id (usage log vocabulary) and device kind.
    pub client_id: String,
    pub device: String,
    /// What the device wants pushed.
    #[serde(default)]
    pub prefs: PushPrefs,
    /// The same on every daemon the device is registered with, where its browser can tell.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_key: Option<String>,
    /// The device's calendar day whose morning message is settled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub day: Option<String>,
    /// Hosts something was held back of since the last morning message.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub held: BTreeSet<String>,
    pub created_at: i64,
    /// Last `push.subscribe`/`push.poll` from this device (Unix ms).
    pub last_seen: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PushKeys {
    pub p256dh: String,
    pub auth: String,
}

/// Per-device notification preferences. What an older client or file does not name has its default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub(crate) struct PushPrefs {
    /// `ask`/`secret` requests ("Agent needs you").
    pub needs_you: bool,
    /// Turn finished or failed ("Ready for review" / "Agent failed").
    pub finished: bool,
    /// Include the agent title; without it notifications name only the event.
    pub agent_names: bool,
    /// No morning message: finished turns are pushed at once.
    pub at_once: bool,
    /// When the morning message comes (`HH:MM`); anything else counts as `at_once`.
    pub morning_at: String,
    /// IANA zone of the device; without it the host's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub time_zone: Option<String>,
}

impl Default for PushPrefs {
    fn default() -> Self {
        Self { needs_you: true, finished: true, agent_names: true, at_once: false, morning_at: "08:00".to_owned(), time_zone: None }
    }
}

/// The preferences a client sends: what it does not know stays.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrefsPatch {
    needs_you: Option<bool>,
    finished: Option<bool>,
    agent_names: Option<bool>,
    at_once: Option<bool>,
    morning_at: Option<String>,
    time_zone: Option<String>,
}

impl PrefsPatch {
    fn apply(self, prefs: &mut PushPrefs) {
        prefs.needs_you = self.needs_you.unwrap_or(prefs.needs_you);
        prefs.finished = self.finished.unwrap_or(prefs.finished);
        prefs.agent_names = self.agent_names.unwrap_or(prefs.agent_names);
        prefs.at_once = self.at_once.unwrap_or(prefs.at_once);
        if let Some(at) = self.morning_at {
            prefs.morning_at = at;
        }
        prefs.time_zone = self.time_zone.or(prefs.time_zone.take());
    }
}

/// A device as `push.devices` reports it (no endpoint or keys: they are secrets).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct DeviceInfo {
    client_id: String,
    device: String,
    prefs: PushPrefs,
    /// It is not pushed to but shows notifications itself while it runs.
    itself: bool,
    created_at: i64,
    last_seen: i64,
}

/// The host an event is about.
struct Source<'a> {
    host: &'a str,
    /// `None`: this one.
    link: Option<&'a Arc<PeerLink>>,
    /// Whether this daemon pushes the events of a host.
    covers: &'a dyn Fn(&str) -> bool,
}

/// What happened, as the payload tells the service worker.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Payload {
    title: String,
    body: String,
    /// In-app route the notification opens (`#/a/<host>/<agent>`).
    hash: String,
    /// Replaces an earlier notification of the same agent and kind.
    tag: String,
    /// Shown also while a window of Coocoo is visible: nothing else there says it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    always: bool,
    /// Takes the place of the one with the same tag without a sound.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    silent: bool,
}

pub(crate) struct Push {
    store: PathBuf,
    /// Private key scalar, base64url — the form `VapidSignatureBuilder::from_base64_no_sub` takes.
    vapid_private: String,
    /// Public key (uncompressed point, base64url) for `PushManager.subscribe`.
    vapid_public: String,
    subscriptions: Mutex<Vec<PushSubscription>>,
    /// When a client last said that it is visible; pushes skip it (the tab already shows it).
    present: Mutex<HashMap<String, Instant>>,
    waits: Mutex<HashMap<String, morning::Wait>>,
    /// Ended turns nobody has read yet (agent's route → kind): told once, not with every
    /// `agent.updated`.
    ended: Mutex<HashMap<String, &'static str>>,
    quota: Mutex<QuotaNews>,
    /// Entries of “Needs you” whose reminder went out from here (id → when), also over a restart
    /// (`reminded.json`).
    reminded: Mutex<BTreeMap<String, i64>>,
    client: PushClient,
}

impl Push {
    /// Loads (or creates) the VAPID keypair and subscriptions. Must run inside the runtime.
    pub fn new(paths: &Paths) -> Arc<Self> {
        crate::ece_backend::install();
        let dir = paths.data_dir.join("push");
        let (vapid_private, vapid_public) = load_or_create_keys(&dir.join("vapid.key"));
        let store = dir.join("subscriptions.json");
        let subscriptions = read_json::<Vec<PushSubscription>>(&store).ok().flatten().unwrap_or_default();
        let subscriptions = morning::begin_all(subscriptions, &store);
        let https = hyper_rustls::HttpsConnectorBuilder::new()
            .with_webpki_roots()
            .https_or_http()
            .enable_http1()
            .build();
        let reminded = read_json(&dir.join("reminded.json")).ok().flatten().unwrap_or_default();
        Arc::new(Self {
            store,
            vapid_private,
            vapid_public,
            subscriptions: Mutex::new(subscriptions),
            present: Mutex::default(),
            waits: Mutex::default(),
            ended: Mutex::default(),
            quota: Mutex::default(),
            reminded: Mutex::new(reminded),
            client: Client::builder(TokioExecutor::new()).build(https),
        })
    }

    /// The background tasks: watch the bus, prune dead subscriptions, send the morning messages.
    pub fn start(self: &Arc<Self>, app: &Arc<App>) {
        // Tests say what time it is.
        if !cfg!(test) {
            self.start_mornings(app);
        }
        let (me, app, mut shutdown) = (self.clone(), app.clone(), app.shutdown.subscribe());
        let mut bus = app.emitter.subscribe();
        tokio::spawn(async move {
            let mut sweep = tokio::time::interval(SWEEP_EVERY);
            sweep.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    changed = shutdown.changed() => {
                        if changed.is_err() || *shutdown.borrow() { break; }
                    }
                    _ = sweep.tick() => me.sweep(),
                    event = bus.recv() => {
                        match event {
                            Ok(event) => me.on_event(&app, &event),
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                            Err(_) => break,
                        }
                    }
                }
            }
        });
    }

    /// One bus event, of this daemon or relayed from a linked one.
    fn on_event(self: &Arc<Self>, app: &Arc<App>, event: &BusEvent) {
        if !matches!(event.name.as_str(), "agent.request" | "agent.updated" | "agent.removed" | "needs.updated" | "quota.updated") {
            return;
        }
        let data = match serde_json::from_str::<Value>(&event.json) {
            Ok(mut v) => v["data"].take(),
            Err(_) => return,
        };
        let covers = |app: &App, host: &str| host == app.host_id || app.peer(host).is_some_and(|l| l.info().online);
        if event.local {
            let title_of = |id: &str| app.agents.summary(id).map(|s| s.title).unwrap_or_default();
            let from = Source { host: &app.host_id, link: None, covers: &|host| covers(app, host) };
            return self.on_event_data(from, &event.name, &data, title_of);
        }
        let Some(link) = app.peer(&event.host) else { return };
        if event.name != "agent.request" {
            let from = Source { host: &event.host, link: Some(&link), covers: &|host| covers(app, host) };
            return self.on_event_data(from, &event.name, &data, |_| String::new());
        }
        if self.subscriptions.lock().iter().all(PushSubscription::itself) {
            return;
        }
        // Only that host knows the title of the agent that asks.
        let (me, app, host) = (self.clone(), app.clone(), event.host.clone());
        tokio::spawn(async move {
            let detail = tokio::time::timeout(LINK_TIMEOUT, link.request("agents.get", json!({ "id": data["agentId"] }))).await;
            let detail = detail.ok().and_then(Result::ok).and_then(|raw| serde_json::from_str::<Value>(raw.get()).ok()).unwrap_or_default();
            let title = detail["summary"]["title"].as_str().unwrap_or_default();
            let from = Source { host: &host, link: Some(&link), covers: &|host| covers(&app, host) };
            me.on_event_data(from, "agent.request", &data, |_| title.to_owned());
        });
    }

    /// The event with the agent-title lookup already resolved (tests inject their own).
    fn on_event_data(self: &Arc<Self>, from: Source, name: &str, data: &Value, title_of: impl Fn(&str) -> String) {
        let host_id = from.host;
        match name {
            "agent.request" => {
                let agent_id = data.get("agentId").and_then(Value::as_str).unwrap_or_default().to_owned();
                // A copy passed on to another chat (`hostId`: of another host than the one that
                // asked): its original was pushed already.
                let copy = data.get("relay").is_some_and(|r| r.is_object() && r["hostId"].as_str().is_none_or(from.covers));
                if agent_id.is_empty() || copy {
                    return;
                }
                let title = title_of(&agent_id);
                self.notify(&from, "needs_you", &agent_id, agent_hash(host_id, &agent_id), &title);
            }
            "needs.updated" if data["remind"] == true => {
                if let Ok(need) = serde_json::from_value::<Need>(data["need"].clone()) {
                    self.remind(&from, &need);
                }
            }
            // Only the project's name: what the entry says stays off the lock screen.
            "needs.updated" if data["alert"] == true => {
                let text = |key: &str| data["need"][key].as_str().unwrap_or_default();
                self.notify(&from, "urgent", text("id"), "#/".to_owned(), text("projectName"));
            }
            "quota.updated" => {
                let Ok(event) = serde_json::from_value::<QuotaEvent>(data.clone()) else { return };
                let Some((event, loud)) = self.quota.lock().heard(host_id, event) else { return };
                let kind = if event.over { "resumed" } else { "paused" };
                let tag = format!("quota:{}{}", event.provider, if event.low { ":low" } else { "" });
                self.notify_all(&from, kind, |sub| {
                    let (title, body) = quota_text(&event, sub.prefs.agent_names, |at| sub.local(at));
                    Payload { title, body: truncate(&body, MAX_BODY), hash: "#/".to_owned(), tag: tag.clone(), always: false, silent: !loud }
                });
            }
            "agent.removed" => {
                self.ended.lock().remove(&agent_hash(host_id, data["id"].as_str().unwrap_or_default()));
            }
            "agent.updated" => {
                let agent_id = data.get("id").and_then(Value::as_str).unwrap_or_default().to_owned();
                let unread = data.get("unread").and_then(Value::as_bool).unwrap_or(false);
                let status = data.get("status").and_then(Value::as_str).unwrap_or_default();
                let pending = data.get("pendingRequests").and_then(Value::as_u64).unwrap_or(0);
                if agent_id.is_empty() {
                    return;
                }
                let hash = agent_hash(host_id, &agent_id);
                // A turn ended (unread flips on) without an open request. `error` already flipped
                // unread when the turn failed.
                if !unread || pending > 0 || matches!(status, "running" | "starting" | "stopped") {
                    self.ended.lock().remove(&hash);
                    return;
                }
                let kind = if status == "error" { "failed" } else { "finished" };
                let before = self.ended.lock().insert(hash.clone(), kind);
                if before.is_some_and(|b| b == kind || kind == "finished") {
                    return;
                }
                let title = data.get("title").and_then(Value::as_str).unwrap_or_default().to_owned();
                self.notify(&from, kind, &agent_id, hash, &title);
            }
            _ => {}
        }
    }

    /// Fan one notification about `id` (an agent, an entry of “Needs you”) out to every
    /// subscribed, non-present device that wants it now. It opens `hash`.
    fn notify(self: &Arc<Self>, from: &Source, kind: &'static str, id: &str, hash: String, title: &str) {
        self.notify_all(from, kind, |sub| {
            let (title_text, body) = notification_text(kind, sub.prefs.agent_names.then(|| title.trim()).unwrap_or(""));
            Payload {
                title: title_text.to_owned(),
                body: truncate(&body, MAX_BODY),
                hash: hash.clone(),
                tag: format!("{kind}:{id}"),
                always: false,
                silent: false,
            }
        });
    }

    /// The same with the `payload` made for each device.
    fn notify_all(self: &Arc<Self>, from: &Source, kind: &'static str, payload: impl Fn(&PushSubscription) -> Payload) {
        let subs = {
            let mut subs = self.subscriptions.lock();
            let mut held = false;
            if kind == "finished" {
                for sub in subs.iter_mut().filter(|s| !s.itself() && s.holds_finished()) {
                    held |= sub.held.insert(from.host.to_owned());
                }
            }
            if held {
                self.save(&subs);
            }
            subs.clone()
        };
        for sub in subs {
            if !sub.wants(kind) || self.is_present(&sub.client_id) {
                continue;
            }
            let payload = payload(&sub);
            let (me, link) = (self.clone(), from.link.cloned());
            tokio::spawn(async move {
                if let (Some(link), Some(key)) = (link, &sub.device_key)
                    && pushed_by(&link, key, kind).await
                {
                    return;
                }
                if let Err(err) = me.send(&sub, &payload).await {
                    tracing::warn!(client = %sub.client_id, "push to a device failed: {err}");
                }
            });
        }
    }

    /// The time of an entry is near. Once for each, however often this host hears of it.
    fn remind(self: &Arc<Self>, from: &Source, need: &Need) {
        let Some(due) = need.due_at else { return };
        let now = now_ms();
        {
            let mut reminded = self.reminded.lock();
            if reminded.contains_key(&need.id) {
                return;
            }
            reminded.retain(|_, at| *at > now - 2 * 86_400_000);
            reminded.insert(need.id.clone(), now);
            if let Err(err) = write_json_atomic(&self.store.with_file_name("reminded.json"), &*reminded) {
                tracing::warn!(%err, "cannot note a reminder");
            }
        }
        let project = need.project_name.as_deref().unwrap_or_default();
        self.notify_all(from, "due", |sub| Payload {
            title: due_text(&sub.local(due), &sub.local(now)),
            body: if sub.prefs.agent_names { truncate(project, MAX_BODY) } else { String::new() },
            hash: "#/".to_owned(),
            tag: format!("due:{}", need.id),
            always: false,
            silent: false,
        });
    }

    fn is_present(&self, client_id: &str) -> bool {
        self.present.lock().get(client_id).is_some_and(|at| at.elapsed() < PRESENT_FOR)
    }

    fn save(&self, subs: &[PushSubscription]) {
        if let Err(err) = write_json_atomic(&self.store, &subs) {
            tracing::warn!(%err, "cannot save the push subscriptions");
        }
    }

    /// `push.test`: one message to one device, whatever it wants and whether it is looking.
    async fn test(&self, endpoint: &str) -> ApiResult<Value> {
        let sub = self.subscriptions.lock().iter().find(|s| !s.itself() && s.endpoint == endpoint).cloned();
        let sub = sub.ok_or_else(|| ApiError::new("not_found", "this device is not registered: switch notifications off and on again"))?;
        let payload = Payload {
            title: "Test message".to_owned(),
            body: "Notifications of Coocoo reach this device.".to_owned(),
            hash: "#/settings".to_owned(),
            tag: "test".to_owned(),
            always: true,
            silent: false,
        };
        self.send(&sub, &payload).await.map_err(ApiError::unavailable)?;
        Ok(json!({}))
    }

    /// The error says what went wrong in words for the user.
    async fn send(&self, sub: &PushSubscription, payload: &Payload) -> Result<(), String> {
        tokio::time::timeout(SEND_TIMEOUT, self.post(sub, payload)).await.map_err(|_| "the push service did not answer".to_owned())?
    }

    /// Encrypt and POST one notification; `404`/`410` prunes the subscription.
    async fn post(&self, sub: &PushSubscription, payload: &Payload) -> Result<(), String> {
        let info = SubscriptionInfo::new(&sub.endpoint, &sub.keys.p256dh, &sub.keys.auth);
        let mut sig = VapidSignatureBuilder::from_base64_no_sub(&self.vapid_private)
            .map_err(|e| e.to_string())?
            .add_sub_info(&info);
        sig.add_claim("sub", SENDER);
        let signature = sig.build().map_err(|e| e.to_string())?;
        let mut builder = WebPushMessageBuilder::new(&info);
        builder.set_vapid_signature(signature);
        let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        builder.set_payload(web_push::ContentEncoding::Aes128Gcm, &bytes);
        builder.set_topic(topic(&payload.tag));
        builder.set_ttl(TTL);
        let message = builder.build().map_err(|e| e.to_string())?;
        let request = web_push::request_builder::build_request::<Vec<u8>>(message);
        // `web-push` builds with http 0.2; our client speaks http 1 — copy the parts.
        let (parts, body) = request.into_parts();
        let mut req = hyper::Request::builder().method("POST").uri(parts.uri.to_string());
        for (name, value) in parts.headers.iter() {
            req = req.header(name.as_str(), value.as_bytes());
        }
        let req = req.body(http_body_util::Full::new(hyper::body::Bytes::from(body))).map_err(|e| e.to_string())?;
        let response = self.client.request(req).await.map_err(|e| format!("the push service cannot be reached: {e}"))?;
        let status = response.status();
        let body = response.into_body();
        let collected = BodyExt::collect(body)
            .await
            .map_err(|e| e.to_string())?
            .to_bytes()
            .to_vec();
        match status.as_u16() {
            404 | 410 => {
                let mut subs = self.subscriptions.lock();
                subs.retain(|s| s.endpoint != sub.endpoint);
                self.save(&subs);
                Err(EXPIRED.to_owned())
            }
            200..=299 => Ok(()),
            _ => Err(format!("the push service refused the message: {status} {}", truncate(&String::from_utf8_lossy(&collected), MAX_BODY)).trim_end().to_owned()),
        }
    }

    fn sweep(&self) {
        let cutoff = now_ms() - STALE_AFTER_MS;
        let mut subs = self.subscriptions.lock();
        let before = subs.len();
        subs.retain(|s| s.last_seen >= cutoff);
        if subs.len() != before {
            self.save(&subs);
        }
    }

    // ─── RPC handlers ─────────────────────────────────────────────────────────────────────────

    pub async fn dispatch(self: &Arc<Self>, app: &Arc<App>, method: &str, p: Value) -> ApiResult<Value> {
        match method {
            "push.state" => ok(json!({ "vapidPublicKey": self.vapid_public })),
            "push.subscribe" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    endpoint: String,
                    keys: PushKeys,
                    client_id: String,
                    #[serde(default)]
                    device: String,
                    #[serde(default)]
                    prefs: Option<PrefsPatch>,
                    device_key: Option<String>,
                }
                let p: P = params(p)?;
                if !p.endpoint.starts_with("https://") {
                    return Err(ApiError::invalid("endpoint must be an https push-service URL"));
                }
                if p.client_id.chars().count() > 64 {
                    return Err(ApiError::invalid("clientId too long"));
                }
                let now = now_ms();
                let mut subs = self.subscriptions.lock();
                // The client no longer shows them itself; what it held back stays held.
                let before = subs.iter().position(|s| s.itself() && s.client_id == p.client_id).map(|i| subs.remove(i));
                let i = match subs.iter().position(|s| s.endpoint == p.endpoint) {
                    Some(i) => i,
                    None => {
                        subs.push(PushSubscription::new(&p.client_id, now));
                        subs.len() - 1
                    }
                };
                let sub = &mut subs[i];
                (sub.endpoint, sub.keys, sub.client_id, sub.device, sub.last_seen) = (p.endpoint, p.keys, p.client_id, p.device, now);
                sub.device_key = p.device_key.and_then(device_key);
                if let Some(before) = before {
                    sub.held.extend(before.held);
                }
                if let Some(prefs) = p.prefs {
                    sub.change(prefs, now);
                }
                self.save(&subs);
                ok(json!({}))
            }
            "push.unsubscribe" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    endpoint: String,
                }
                let p: P = params(p)?;
                let mut subs = self.subscriptions.lock();
                subs.retain(|s| s.endpoint != p.endpoint);
                self.save(&subs);
                ok(json!({}))
            }
            "push.test" => {
                #[derive(Deserialize)]
                struct P {
                    endpoint: String,
                }
                let p: P = params(p)?;
                self.test(&p.endpoint).await
            }
            "push.setPrefs" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    client_id: String,
                    prefs: Value,
                }
                let p: P = params(p)?;
                let now = now_ms();
                let mut subs = self.subscriptions.lock();
                for s in subs.iter_mut().filter(|s| s.client_id == p.client_id) {
                    s.change(PrefsPatch::deserialize(&p.prefs)?, now);
                    s.last_seen = now;
                }
                self.save(&subs);
                ok(json!({}))
            }
            "push.devices" => {
                let subs = self.subscriptions.lock();
                let devices: Vec<DeviceInfo> = subs
                    .iter()
                    .map(|s| DeviceInfo {
                        client_id: s.client_id.clone(),
                        device: s.device.clone(),
                        prefs: s.prefs.clone(),
                        itself: s.itself(),
                        created_at: s.created_at,
                        last_seen: s.last_seen,
                    })
                    .collect();
                ok(serde_json::to_value(devices).unwrap_or(Value::Null))
            }
            "push.ack" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    client_id: String,
                    visible: bool,
                }
                let p: P = params(p)?;
                let mut present = self.present.lock();
                if p.visible {
                    present.insert(p.client_id, Instant::now());
                } else {
                    present.remove(&p.client_id);
                }
                ok(json!({}))
            }
            "push.open" => self.open(app, params(p)?),
            "push.covered" => self.covered(app, params(p)?),
            "push.reminded" => self.reminded(app, params(p)?),
            "push.pushes" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct P {
                    device_key: String,
                    kind: String,
                }
                let p: P = params(p)?;
                ok(self.subscriptions.lock().iter().any(|s| s.device_key.as_ref() == Some(&p.device_key) && s.wants(&p.kind)))
            }
            "push.poll" => self.poll(app, params(p)?, now_ms()).await,
            _ => Err(ApiError::unknown_method(method)),
        }
    }
}

/// Whether the linked host itself pushes `kind` to the device. In doubt it does not: rather two
/// messages than none.
async fn pushed_by(link: &PeerLink, device_key: &str, kind: &str) -> bool {
    let ask = link.request("push.pushes", json!({ "deviceKey": device_key, "kind": kind }));
    matches!(tokio::time::timeout(LINK_TIMEOUT, ask).await, Ok(Ok(raw)) if raw.get() == "true")
}

fn device_key(key: String) -> Option<String> {
    (!key.is_empty() && key.len() <= 64).then_some(key)
}

/// Same tag, same `Topic`: the push service keeps only the latest of them for a device that is
/// away. At most 32 characters of base64url (RFC 8030, 5.4), and Apple takes only what decodes as
/// that; no text of 4n + 1 characters does, so it is not a shortened tag.
fn topic(tag: &str) -> String {
    B64.encode(&Sha256::digest(tag)[..24])
}

fn agent_hash(host_id: &str, agent_id: &str) -> String {
    format!("#/a/{host_id}/{agent_id}")
}

/// Notification title/body per trigger; `agent` empty means privacy mode (no names).
fn notification_text(kind: &str, agent: &str) -> (&'static str, String) {
    match kind {
        "needs_you" => ("Agent needs you", agent.to_owned()),
        "urgent" => ("Urgent: needs you now", agent.to_owned()),
        "finished" => ("Ready for review", agent.to_owned()),
        "failed" => ("Agent failed", agent.to_owned()),
        _ => ("Coocoo", String::new()),
    }
}

/// Title of a reminder; both times are the device's.
fn due_text(due: &jiff::Zoned, now: &jiff::Zoned) -> String {
    let day = if due.date() == now.date() { "%H:%M" } else { "%a %H:%M" };
    format!("{} {}", if due > now { "Due at" } else { "Was due at" }, due.strftime(day))
}

/// The one message about a provider's limit; `names`: agents may be named. `local`: the device's time.
fn quota_text(event: &QuotaEvent, names: bool, local: impl Fn(i64) -> jiff::Zoned) -> (String, String) {
    let n = event.agents.len();
    let who = match event.agents.as_slice() {
        [] => String::new(),
        [one] if names => format!("“{}”", truncate(one.trim(), 40)),
        [a, b] if names => format!("“{}” and “{}”", truncate(a.trim(), 40), truncate(b.trim(), 40)),
        [a, ..] if names => format!("“{}” and {} other agents", truncate(a.trim(), 40), n - 1),
        _ => format!("{n} agent{}", if n == 1 { "" } else { "s" }),
    };
    if event.over {
        let goes = if n == 1 { "goes" } else { "go" };
        return (format!("{}: work goes on", event.provider), if who.is_empty() { who } else { format!("{who} {goes} on") });
    }
    let (until, now) = (local(event.until), local(now_ms()));
    let until = until.strftime(if until.date() == now.date() || event.until - now_ms() < 12 * 3_600_000 { "%H:%M" } else { "%b %-d, %H:%M" });
    let waits = if who.is_empty() { String::new() } else { format!("{who} paused. ") };
    if event.low {
        let of = event.pool.as_ref().map(|pool| format!(" for {pool}")).unwrap_or_default();
        return (format!("{}: less than 10 % left{of} until {until}", event.provider), "Of a window of days. Nothing is held back; work pauses when it is used up.".to_owned());
    }
    (format!("{}: limit reached until {until}", event.provider), format!("{waits}Coocoo has the work go on by itself then."))
}

/// The VAPID keypair, as (private base64url, public base64url); generated on first call.
fn load_or_create_keys(path: &Path) -> (String, String) {
    if let Ok(Some(text)) = read_json::<Value>(path)
        && let (Some(private), Some(public)) = (
            text.get("private").and_then(Value::as_str),
            text.get("public").and_then(Value::as_str),
        )
    {
        return (private.to_owned(), public.to_owned());
    }
    let secret = p256::ecdsa::SigningKey::random(&mut rand_core::OsRng);
    let private = B64.encode(secret.to_bytes());
    let builder = VapidSignatureBuilder::from_base64_no_sub(&private).expect("fresh key decodes");
    let public = B64.encode(builder.get_public_key());
    let _ = write_json_atomic(path, &json!({ "private": private, "public": public }));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    (private, public)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn notification_text_kinds() {
        assert_eq!(notification_text("needs_you", "Fix login"), ("Agent needs you", "Fix login".to_owned()));
        assert_eq!(notification_text("finished", "Fix login"), ("Ready for review", "Fix login".to_owned()));
        assert_eq!(notification_text("urgent", "Greenhouse").1, "Greenhouse");
        assert_eq!(notification_text("failed", ""), ("Agent failed", String::new()));
        let event = |over, agents: &[&str]| QuotaEvent { provider: "p".into(), until: 1_798_331_400_000, agents: agents.iter().map(|a| (*a).to_owned()).collect(), over, low: false, pool: None };
        let berlin = |at| jiff::Timestamp::from_millisecond(at).unwrap().in_tz("Europe/Berlin").unwrap();
        let (title, body) = quota_text(&event(false, &["Fix login", "B", "C"]), true, berlin);
        assert!(title.starts_with("p: limit reached until ") && title.ends_with("01:30"), "{title}");
        assert_eq!(body, "“Fix login” and 2 other agents paused. Coocoo has the work go on by itself then.");
        assert_eq!(quota_text(&event(false, &["Fix login"]), false, berlin).1, "1 agent paused. Coocoo has the work go on by itself then.");
        assert_eq!(quota_text(&event(true, &["Fix login"]), true, berlin), ("p: work goes on".to_owned(), "“Fix login” goes on".to_owned()));
        let low = QuotaEvent { low: true, pool: Some("fable".into()), ..event(false, &[]) };
        assert!(quota_text(&low, true, berlin).0.starts_with("p: less than 10 % left for fable until "));
        // Privacy mode: the name never reaches the payload.
        assert_eq!(notification_text("needs_you", "").1, "");
    }

    #[test]
    fn prefs_default_all_on() {
        let d = PushPrefs::default();
        assert!(d.needs_you && d.finished && d.agent_names);
    }

    /// VAPID key generation is deterministic in shape: 32-byte private, 65-byte public point.
    #[test]
    fn vapid_key_shape() {
        let dir = std::env::temp_dir().join(format!("coocoo-push-{}", coocoo_proto::util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (private, public) = load_or_create_keys(&dir.join("vapid.key"));
        assert_eq!(B64.decode(&private).unwrap().len(), 32);
        assert_eq!(B64.decode(&public).unwrap().len(), 65);
        // Reload returns the same key.
        let (private2, public2) = load_or_create_keys(&dir.join("vapid.key"));
        assert_eq!((private, public), (private2, public2));
        std::fs::remove_dir_all(&dir).ok();
    }

    /// End-to-end: an `agent.request` on the bus pushes an encrypted notification to a
    /// subscribed device — against a local mock push service over plain HTTP (the real
    /// services are https; the client accepts both, the sweep/404 logic is unaffected).
    #[tokio::test]
    async fn delivers_encrypted_push_on_agent_request() {
        crate::ece_backend::install();
        let dir = std::env::temp_dir().join(format!("coocoo-push-e2e-{}", coocoo_proto::util::new_id()));
        std::fs::create_dir_all(&dir).unwrap();

        // One-shot push service: capture method + encrypted body, answer 201.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, mut rx) = tokio::sync::mpsc::channel(1);
        let server = tokio::spawn(async move {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut buf = vec![0u8; 8192];
            let mut read = socket.read(&mut buf).await.unwrap();
            let head = String::from_utf8_lossy(&buf[..read]).to_string();
            let content_length: usize = head
                .split("\r\n")
                .find_map(|l| {
                    l.split_once(':')
                        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
                        .and_then(|(_, v)| v.trim().parse().ok())
                })
                .unwrap_or(0);
            let header_end = head.find("\r\n\r\n").unwrap() + 4;
            let mut body = buf[header_end..read].to_vec();
            while body.len() < content_length {
                read = socket.read(&mut buf).await.unwrap();
                body.extend_from_slice(&buf[..read]);
            }
            let _ = socket.write_all(b"HTTP/1.1 201 Created\r\nContent-Length: 0\r\n\r\n").await;
            let method = head.split(' ').next().unwrap().to_owned();
            let vapid = head.to_ascii_lowercase().contains("vapid ");
            let _ = tx.send((method, body, vapid)).await;
        });

        let push = Push::new(&coocoo_proto::Paths {
            config_dir: dir.join("config"),
            data_dir: dir.clone(),
            cache_dir: dir.join("cache"),
        });
        // Direct store insert (the RPC validates https; the mock service is plain HTTP).
        {
            let now = now_ms();
            let mut subs = push.subscriptions.lock();
            subs.push(PushSubscription {
                endpoint: format!("http://{addr}/wpush/v1/test"),
                keys: PushKeys {
                    p256dh: "BGa4N1PI79lboMR_YrwCiCsgp35DRvedt7opHcf0yM3iOBTSoQYqQLwWxAfRKE6tsDnReWmhsImkhDF_DBdkNSU".into(),
                    auth: "EvcWjEgzr4rbvhfi3yds0A".into(),
                },
                ..PushSubscription::new("e2e-client", now)
            });
        }

        // The event the agents subsystem emits when an agent asks the user something.
        let data = json!({ "id": "r1", "agentId": "agent1", "method": "ask", "payload": {}, "createdAt": 1 });
        let from = || Source { host: "e2ehost", link: None, covers: &|_| false };
        push.on_event_data(from(), "agent.request", &data, |id| format!("Title of {id}"));
        // Passed on to another chat of the host: not a second time (the server answers once).
        let mut copy = data.clone();
        copy["relay"] = json!({ "agentId": "agent1", "agentTitle": "A", "requestId": "r1" });
        push.on_event_data(from(), "agent.request", &copy, |_| panic!("no second push"));
        // An entry of “Needs you” that is not urgent: no push at once.
        push.on_event_data(from(), "needs.updated", &json!({ "need": { "id": "n1", "projectName": "P" } }), |_| String::new());

        let (method, body, vapid) = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("push service was called").unwrap();
        server.abort();
        assert_eq!(method, "POST");
        assert!(vapid, "the request must carry the VAPID Authorization header");
        assert!(body.len() > 100, "payload must be encrypted aes128gcm content, got {} bytes", body.len());
        std::fs::remove_dir_all(&dir).ok();
    }
}
