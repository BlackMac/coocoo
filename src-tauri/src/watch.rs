//! Fleet-wide agent tracking for the tray summary and native notifications.
//!
//! Events come straight from the in-process bus when the daemon is embedded (filtered by name,
//! no parsing of irrelevant events) or from a WebSocket subscription when attached to an
//! external daemon. Baselines come from short-lived `agents.list` snapshots taken at startup,
//! when a host comes online and after a lag/resync — never by polling.

use std::collections::{BTreeSet, HashMap};
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use coocoo_proto::bus::BusEvent;
use coocoo_proto::{AgentStatus, QuotaEvent, QuotaNews, events};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tauri::menu::MenuItem;
use tauri::{AppHandle, Wry};
use tauri_plugin_notification::NotificationExt;
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::Message;

use crate::backend::Backend;

/// Tray icon id.
pub const TRAY_ID: &str = "main";
/// Summary line when no agent is running or waiting.
pub const IDLE_LABEL: &str = "No agents active";

/// Events the tracker reacts to; everything else is skipped before parsing.
const RELEVANT: [&str; 8] = [
    events::AGENT_UPDATED,
    events::AGENT_REMOVED,
    events::AGENT_REQUEST,
    events::NEEDS_UPDATED,
    events::QUOTA_UPDATED,
    events::HOST_UPDATED,
    events::HOST_REMOVED,
    events::SYSTEM_RESYNC,
];
/// Under this client id the daemon keeps the shell's notification settings (the UI changes them)
/// and has its morning message (`push.poll`).
const CLIENT_ID: &str = "desktop-app";
const POLL_EVERY: Duration = Duration::from_secs(60);
/// Longer than the daemon waits for linked hosts.
const POLL_TIMEOUT: Duration = Duration::from_secs(40);
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(10);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
const NOTIFICATION_BODY_MAX: usize = 200;

/// Starts tracking. Lives for the rest of the process.
pub fn spawn(app: AppHandle, backend: &Backend, status_item: MenuItem<Wry>, focused: Arc<AtomicBool>) {
    let (tx, rx) = mpsc::channel(256);
    let conn = Conn { ws_url: backend.ws_url.clone(), token: backend.token.clone() };
    match &backend.daemon {
        Some(daemon) => {
            let bus = daemon.emitter.subscribe();
            tauri::async_runtime::spawn(forward_bus(bus, tx.clone()));
            let _ = tx.try_send(Input::Resync);
        }
        None => {
            tauri::async_runtime::spawn(forward_ws(conn.clone(), tx.clone()));
        }
    }
    let tracker = Tracker {
        app,
        status_item,
        focused,
        conn,
        tx,
        fleet: Fleet::default(),
        label: IDLE_LABEL.to_owned(),
    };
    tauri::async_runtime::spawn(tracker.run(rx));
}

enum Input {
    Event { name: String, host: String, json: Arc<str> },
    Snapshot { host: String, agents: Vec<AgentLite> },
    /// Refetch every host's agents.
    Resync,
    /// Time to ask for the morning message.
    Poll,
    /// `None`: no answer.
    Polled(Option<Poll>),
}

/// Answer of `push.poll`.
#[derive(Deserialize)]
struct Poll {
    /// Finished turns wait for the morning message.
    hold: bool,
    #[serde(default)]
    message: Option<Morning>,
}

#[derive(Deserialize)]
struct Morning {
    title: String,
    body: String,
}

#[derive(Clone)]
struct Conn {
    ws_url: String,
    token: String,
}

impl Conn {
    async fn connect(&self) -> anyhow::Result<Ws> {
        let url = format!("{}?token={}", self.ws_url, encode_query(&self.token));
        Ok(tokio_tungstenite::connect_async(url).await?.0)
    }
}

type Ws = tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

// ─── Payload subsets (only the fields the tray needs) ────────────────────────────────────────

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AgentLite {
    id: String,
    title: String,
    status: AgentStatus,
    unread: bool,
    #[serde(default)]
    preview: Option<String>,
    #[serde(default)]
    pending_requests: u32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RequestLite {
    agent_id: String,
    #[serde(default)]
    payload: Value,
}

#[derive(Deserialize)]
struct NeedsLite {
    #[serde(default)]
    alert: bool,
    /// Its time is near; `alert` is set as well.
    #[serde(default)]
    remind: bool,
    #[serde(default)]
    need: Option<NeedLite>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NeedLite {
    #[serde(default)]
    due_at: Option<i64>,
    #[serde(default)]
    project_name: Option<String>,
}

#[derive(Deserialize)]
struct HostLite {
    id: String,
    #[serde(default)]
    online: bool,
}

#[derive(Deserialize)]
struct IdOnly {
    id: String,
}

/// `{"data": …}` of an event envelope; other envelope fields are skipped.
#[derive(Deserialize)]
struct Data<T> {
    data: T,
}

/// Head of any server frame, to route it without materializing `data`/`result`.
#[derive(Deserialize)]
struct FrameHead {
    #[serde(default)]
    id: Option<u64>,
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    host: Option<String>,
}

#[derive(Deserialize)]
struct Reply {
    id: u64,
    #[serde(default)]
    result: Option<Value>,
}

// ─── Event sources ───────────────────────────────────────────────────────────────────────────

async fn forward_bus(mut bus: broadcast::Receiver<Arc<BusEvent>>, tx: mpsc::Sender<Input>) {
    loop {
        let input = match bus.recv().await {
            Ok(event) if RELEVANT.contains(&event.name.as_str()) => {
                Input::Event { name: event.name.clone(), host: event.host.clone(), json: event.json.clone() }
            }
            Ok(_) => continue,
            Err(broadcast::error::RecvError::Lagged(_)) => Input::Resync,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if tx.send(input).await.is_err() {
            return;
        }
    }
}

/// Subscribes to every host's events on the external daemon; reconnects with backoff.
async fn forward_ws(conn: Conn, tx: mpsc::Sender<Input>) {
    let mut backoff = Duration::from_secs(1);
    loop {
        match conn.connect().await {
            Ok(mut ws) => {
                backoff = Duration::from_secs(1);
                let subscribe = json!({ "id": 1, "method": "system.subscribe", "params": { "scope": "all" } });
                if ws.send(Message::text(subscribe.to_string())).await.is_ok() {
                    if tx.send(Input::Resync).await.is_err() {
                        return;
                    }
                    while let Some(Ok(message)) = ws.next().await {
                        let Message::Text(text) = message else { continue };
                        let Ok(head) = serde_json::from_str::<FrameHead>(&text) else { continue };
                        let (Some(name), Some(host)) = (head.event, head.host) else { continue };
                        if !RELEVANT.contains(&name.as_str()) {
                            continue;
                        }
                        if tx.send(Input::Event { name, host, json: Arc::from(text.as_str()) }).await.is_err() {
                            return;
                        }
                    }
                }
                tracing::info!("lost connection to the coocoo daemon; reconnecting");
            }
            Err(err) => tracing::debug!("connecting to the coocoo daemon failed: {err:#}"),
        }
        if tx.is_closed() {
            return;
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(RECONNECT_MAX);
    }
}

/// Fetches the agents of `host` (or of every online host) over a short-lived connection.
async fn snapshot(conn: Conn, host: Option<String>, tx: mpsc::Sender<Input>) {
    let result = tokio::time::timeout(SNAPSHOT_TIMEOUT, fetch_agents(&conn, host)).await;
    let snapshots = match result {
        Ok(Ok(snapshots)) => snapshots,
        Ok(Err(err)) => return tracing::debug!("agent snapshot failed: {err:#}"),
        Err(_) => return tracing::debug!("agent snapshot timed out"),
    };
    for (host, agents) in snapshots {
        if tx.send(Input::Snapshot { host, agents }).await.is_err() {
            return;
        }
    }
}

async fn fetch_agents(conn: &Conn, host: Option<String>) -> anyhow::Result<Vec<(String, Vec<AgentLite>)>> {
    let mut ws = conn.connect().await?;
    let hosts = match host {
        Some(host) => vec![host],
        None => {
            #[derive(Deserialize)]
            struct Hello {
                hosts: Vec<HostLite>,
            }
            send(&mut ws, 0, "system.hello", None).await?;
            let hello: Hello = recv_result(&mut ws, 0).await?;
            hello.hosts.into_iter().filter(|h| h.online).map(|h| h.id).collect()
        }
    };
    for (i, host) in hosts.iter().enumerate() {
        send(&mut ws, i as u64 + 1, "agents.list", Some(host)).await?;
    }
    let mut lists: Vec<Option<Vec<AgentLite>>> = hosts.iter().map(|_| None).collect();
    let mut pending = hosts.len();
    while pending > 0 {
        let reply: Reply = next_reply(&mut ws).await?;
        let Some(slot) = (reply.id as usize).checked_sub(1).and_then(|i| lists.get_mut(i)) else { continue };
        if slot.is_none() {
            pending -= 1;
            // Hosts answering with an error (offline meanwhile, old version) are just skipped.
            *slot = Some(reply.result.and_then(|r| serde_json::from_value(r).ok()).unwrap_or_default());
        }
    }
    let _ = ws.close(None).await;
    Ok(hosts.into_iter().zip(lists).map(|(host, list)| (host, list.unwrap_or_default())).collect())
}

/// Asks for the morning message and says which hosts something was held back of.
async fn poll(conn: Conn, held: Vec<String>, tx: mpsc::Sender<Input>) {
    let ask = async {
        let mut ws = conn.connect().await?;
        let request = json!({ "id": 1, "method": "push.poll", "params": { "clientId": CLIENT_ID, "device": "desktop", "held": held } });
        ws.send(Message::text(request.to_string())).await?;
        let answer: Poll = recv_result(&mut ws, 1).await?;
        let _ = ws.close(None).await;
        anyhow::Ok(answer)
    };
    let answer = match tokio::time::timeout(POLL_TIMEOUT, ask).await {
        Ok(Ok(answer)) => Some(answer),
        // An older daemon, or none: nobody would send a morning message.
        Ok(Err(err)) => {
            tracing::debug!("asking for the morning message failed: {err:#}");
            None
        }
        Err(_) => None,
    };
    let _ = tx.send(Input::Polled(answer)).await;
}

async fn send(ws: &mut Ws, id: u64, method: &str, host: Option<&str>) -> anyhow::Result<()> {
    let mut request = json!({ "id": id, "method": method });
    if let Some(host) = host {
        request["host"] = json!(host);
    }
    ws.send(Message::text(request.to_string())).await?;
    Ok(())
}

async fn recv_result<T: DeserializeOwned>(ws: &mut Ws, id: u64) -> anyhow::Result<T> {
    loop {
        let reply = next_reply(ws).await?;
        if reply.id == id {
            let result = reply.result.ok_or_else(|| anyhow::anyhow!("request {id} failed"))?;
            return Ok(serde_json::from_value(result)?);
        }
    }
}

/// Next response frame; events on the connection are skipped.
async fn next_reply(ws: &mut Ws) -> anyhow::Result<Reply> {
    loop {
        let message = ws.next().await.ok_or_else(|| anyhow::anyhow!("connection closed"))??;
        let Message::Text(text) = message else { continue };
        let Ok(head) = serde_json::from_str::<FrameHead>(&text) else { continue };
        if head.event.is_none() && head.id.is_some() {
            return Ok(serde_json::from_str(&text)?);
        }
    }
}

// ─── Fleet state (pure) ──────────────────────────────────────────────────────────────────────

struct Agent {
    title: String,
    status: AgentStatus,
    pending: u32,
    /// A "finished" notification was shown for the current unread turn.
    finish_notified: bool,
    /// A "needs input" notification was shown for the current waiting period.
    input_notified: bool,
}

/// What the tracker must do after an input.
#[derive(Debug, Clone, PartialEq)]
enum Effect {
    Notify { title: String, body: String },
    /// Fetch the agents of one host, or of all online hosts.
    Snapshot(Option<String>),
    /// A finished turn waits for the morning message: tell the daemon.
    Held,
}

/// Agent states of the whole fleet and the notification decisions derived from them.
#[derive(Default)]
struct Fleet {
    /// Keyed by `(host id, agent id)`.
    agents: HashMap<(String, String), Agent>,
    online: HashMap<String, bool>,
    /// [`Poll::hold`]
    hold: bool,
    /// Hosts finished turns were held back of that the daemon has not heard of yet.
    held: BTreeSet<String>,
    quota: QuotaNews,
}

impl Fleet {
    fn on_event(&mut self, name: &str, host: String, json: &str) -> Option<Effect> {
        match name {
            events::AGENT_UPDATED => self.on_agent(host, parse(json)?),
            events::AGENT_REMOVED => {
                let IdOnly { id } = parse(json)?;
                self.agents.remove(&(host, id));
                None
            }
            events::AGENT_REQUEST => self.on_request(host, parse(json)?),
            events::NEEDS_UPDATED => {
                let NeedsLite { alert, remind, need } = parse(json)?;
                let due = need.as_ref().and_then(|n| n.due_at).filter(|_| remind);
                let due = due.and_then(|at| jiff::Timestamp::from_millisecond(at).ok());
                let title = due.map_or("Urgent: needs you now".to_owned(), |at| {
                    let is = if at > jiff::Timestamp::now() { "Due at" } else { "Was due at" };
                    format!("{is} {}", at.to_zoned(jiff::tz::TimeZone::system()).strftime("%H:%M"))
                });
                let body = need.and_then(|n| n.project_name).unwrap_or_default();
                alert.then_some(Effect::Notify { title, body })
            }
            events::QUOTA_UPDATED => {
                // That work goes on is no news for somebody who has nothing to do, nor one more host.
                let (QuotaEvent { provider, until, agents, low, pool, .. }, true) = self.quota.heard(&host, parse(json)?)? else { return None };
                let until = jiff::Timestamp::from_millisecond(until).ok()?.to_zoned(jiff::tz::TimeZone::system());
                let now = jiff::Zoned::now();
                let until = until.strftime(if until.date() == now.date() { "%H:%M" } else { "%b %-d, %H:%M" });
                if low {
                    let of = pool.map(|pool| format!(" for {pool}")).unwrap_or_default();
                    return Some(Effect::Notify {
                        title: format!("{provider}: less than 10 % left{of} until {until}"),
                        body: "Of a window of days. Nothing is held back; work pauses when it is used up.".to_owned(),
                    });
                }
                let who = if agents.len() == 1 { "1 agent".to_owned() } else { format!("{} agents", agents.len()) };
                Some(Effect::Notify {
                    title: format!("{provider}: limit reached until {until}"),
                    body: format!("{who} paused. Coocoo has the work go on by itself then."),
                })
            }
            events::HOST_UPDATED => {
                let info: HostLite = parse(json)?;
                let was_online = self.online.insert(info.id.clone(), info.online).unwrap_or(false);
                if !info.online {
                    self.agents.retain(|(h, _), _| *h != info.id);
                }
                (info.online && !was_online).then_some(Effect::Snapshot(Some(info.id)))
            }
            events::HOST_REMOVED => {
                let IdOnly { id } = parse(json)?;
                self.agents.retain(|(h, _), _| *h != id);
                self.online.remove(&id);
                None
            }
            events::SYSTEM_RESYNC => Some(Effect::Snapshot(None)),
            _ => None,
        }
    }

    fn on_agent(&mut self, host: String, update: AgentLite) -> Option<Effect> {
        let entry = self.agents.entry((host.clone(), update.id)).or_insert_with(|| Agent {
            title: String::new(),
            status: update.status,
            pending: 0,
            finish_notified: false,
            input_notified: false,
        });
        let finished = matches!(entry.status, AgentStatus::Running | AgentStatus::Starting)
            && update.status == AgentStatus::Idle
            && update.unread;
        // Also when it never got to work: its omp did not start.
        let failed = entry.status != AgentStatus::Error && update.status == AgentStatus::Error && update.unread;
        entry.title = update.title;
        entry.status = update.status;
        entry.pending = update.pending_requests;
        if !update.unread {
            entry.finish_notified = false;
        }
        if update.pending_requests == 0 && update.status != AgentStatus::Waiting {
            entry.input_notified = false;
        }
        if failed {
            entry.finish_notified = true;
            return Some(Effect::Notify { title: format!("Agent failed: {}", display_title(&entry.title)), body: update.preview.unwrap_or_default() });
        }
        if !finished || entry.finish_notified {
            return None;
        }
        entry.finish_notified = true;
        if self.hold {
            self.held.insert(host);
            return Some(Effect::Held);
        }
        Some(Effect::Notify {
            title: format!("Agent finished: {}", display_title(&entry.title)),
            body: update.preview.unwrap_or_default(),
        })
    }

    fn on_request(&mut self, host: String, request: RequestLite) -> Option<Effect> {
        let entry = self.agents.entry((host, request.agent_id)).or_insert_with(|| Agent {
            title: String::new(),
            status: AgentStatus::Waiting,
            pending: 1,
            finish_notified: false,
            input_notified: false,
        });
        if entry.input_notified {
            return None;
        }
        entry.input_notified = true;
        let body = ["title", "message", "question"]
            .iter()
            .find_map(|key| request.payload.get(key).and_then(Value::as_str))
            .unwrap_or_default()
            .to_owned();
        Some(Effect::Notify { title: format!("Agent needs input: {}", display_title(&entry.title)), body })
    }

    /// Replaces a host's agents with a fresh listing (no notifications for baselines).
    fn on_snapshot(&mut self, host: String, agents: Vec<AgentLite>) {
        self.agents.retain(|(h, _), _| *h != host);
        for update in agents {
            let agent = Agent {
                title: update.title,
                status: update.status,
                pending: update.pending_requests,
                // State that predates the baseline never interrupts the user.
                finish_notified: update.unread,
                input_notified: update.pending_requests > 0 || update.status == AgentStatus::Waiting,
            };
            self.agents.insert((host.clone(), update.id), agent);
        }
        self.online.insert(host, true);
    }

    /// Without an answer everything is announced at once.
    fn on_poll(&mut self, answer: Option<Poll>) -> Option<Effect> {
        self.hold = answer.as_ref().is_some_and(|a| a.hold);
        let answer = answer?;
        self.held.clear();
        let Morning { title, body } = answer.message?;
        Some(Effect::Notify { title, body })
    }

    /// Tray summary line.
    fn label(&self) -> String {
        let (mut running, mut waiting) = (0usize, 0usize);
        for agent in self.agents.values() {
            if matches!(agent.status, AgentStatus::Running | AgentStatus::Starting) {
                running += 1;
            }
            if agent.status == AgentStatus::Waiting || agent.pending > 0 {
                waiting += 1;
            }
        }
        let needs = |w: usize| if w == 1 { "needs" } else { "need" };
        match (running, waiting) {
            (0, 0) => IDLE_LABEL.to_owned(),
            (r, 0) => format!("{r} running"),
            (0, w) => format!("{w} {} you", needs(w)),
            (r, w) => format!("{r} running · {w} {} you", needs(w)),
        }
    }
}

// ─── Tracker (side effects) ──────────────────────────────────────────────────────────────────

struct Tracker {
    app: AppHandle,
    status_item: MenuItem<Wry>,
    focused: Arc<AtomicBool>,
    conn: Conn,
    tx: mpsc::Sender<Input>,
    fleet: Fleet,
    label: String,
}

impl Tracker {
    async fn run(mut self, mut rx: mpsc::Receiver<Input>) {
        let tx = self.tx.clone();
        tauri::async_runtime::spawn(async move {
            let mut every = tokio::time::interval(POLL_EVERY);
            every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                every.tick().await;
                if tx.send(Input::Poll).await.is_err() {
                    return;
                }
            }
        });
        while let Some(input) = rx.recv().await {
            // Shown also while the user looks at the app: nothing there says it.
            let morning = matches!(input, Input::Polled(_));
            let effect = match input {
                Input::Event { name, host, json } => self.fleet.on_event(&name, host, &json),
                Input::Snapshot { host, agents } => {
                    self.fleet.on_snapshot(host, agents);
                    None
                }
                Input::Resync => Some(Effect::Snapshot(None)),
                Input::Poll => Some(Effect::Held),
                Input::Polled(answer) => self.fleet.on_poll(answer),
            };
            match effect {
                Some(Effect::Notify { title, body }) if morning || !self.focused.load(Ordering::Relaxed) => self.notify(title, &body),
                Some(Effect::Notify { .. }) => {}
                Some(Effect::Held) => {
                    let held = self.fleet.held.iter().cloned().collect();
                    tauri::async_runtime::spawn(poll(self.conn.clone(), held, self.tx.clone()));
                }
                Some(Effect::Snapshot(host)) => {
                    tauri::async_runtime::spawn(snapshot(self.conn.clone(), host, self.tx.clone()));
                }
                None => {}
            }
            self.refresh_tray();
        }
    }

    fn refresh_tray(&mut self) {
        let label = self.fleet.label();
        if label == self.label {
            return;
        }
        if let Err(err) = self.status_item.set_text(&label) {
            tracing::debug!("tray menu update failed: {err}");
        }
        if let Some(tray) = self.app.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(format!("Coocoo — {label}")));
        }
        self.label = label;
    }

    fn notify(&self, title: String, body: &str) {
        let mut builder = self.app.notification().builder().title(title);
        let body = truncate(body.trim(), NOTIFICATION_BODY_MAX);
        if !body.is_empty() {
            builder = builder.body(body);
        }
        if let Err(err) = builder.show() {
            tracing::debug!("notification failed: {err}");
        }
    }
}

fn parse<T: DeserializeOwned>(json: &str) -> Option<T> {
    serde_json::from_str::<Data<T>>(json).ok().map(|d| d.data)
}

fn display_title(title: &str) -> &str {
    if title.trim().is_empty() { "untitled agent" } else { title }
}

fn truncate(text: &str, max_chars: usize) -> String {
    match text.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &text[..end]),
        None => text.to_owned(),
    }
}

/// Percent-encodes everything outside RFC 3986 "unreserved" for a query value.
fn encode_query(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn agent_event(id: &str, status: &str, unread: bool, pending: u32) -> String {
        json!({
            "event": "agent.updated",
            "host": "h1",
            "data": {
                "id": id, "hostId": "h1", "title": "Fix login", "cwd": "/p", "status": status,
                "createdAt": 1, "lastActivityAt": 2, "unread": unread, "pendingRequests": pending,
                "preview": "All tests pass."
            }
        })
        .to_string()
    }

    fn update(fleet: &mut Fleet, id: &str, status: &str, unread: bool, pending: u32) -> Option<Effect> {
        fleet.on_event(events::AGENT_UPDATED, "h1".into(), &agent_event(id, status, unread, pending))
    }

    fn request(fleet: &mut Fleet, id: &str, agent: &str) -> Option<Effect> {
        let json = json!({
            "event": "agent.request", "host": "h1",
            "data": { "id": id, "agentId": agent, "method": "confirm", "payload": { "title": "Delete build/?" }, "createdAt": 3 }
        });
        fleet.on_event(events::AGENT_REQUEST, "h1".into(), &json.to_string())
    }

    #[test]
    fn finished_turn_notifies_once_per_unread_cycle() {
        let mut fleet = Fleet::default();
        assert_eq!(update(&mut fleet, "a", "running", false, 0), None);
        assert_eq!(fleet.label(), "1 running");
        let done = Effect::Notify { title: "Agent finished: Fix login".into(), body: "All tests pass.".into() };
        assert_eq!(update(&mut fleet, "a", "idle", true, 0), Some(done.clone()));
        // Follow-up turn while still unread: no second notification.
        assert_eq!(update(&mut fleet, "a", "running", true, 0), None);
        assert_eq!(update(&mut fleet, "a", "idle", true, 0), None);
        // Read, then a new turn finishes: notify again.
        assert_eq!(update(&mut fleet, "a", "idle", false, 0), None);
        assert_eq!(update(&mut fleet, "a", "running", false, 0), None);
        assert_eq!(update(&mut fleet, "a", "idle", true, 0), Some(done));
        assert_eq!(fleet.label(), IDLE_LABEL);
    }

    #[test]
    fn finished_turns_wait_for_the_morning_message_the_rest_does_not() {
        let mut fleet = Fleet::default();
        let poll = |json: Value| serde_json::from_value::<Option<Poll>>(json).unwrap();
        assert_eq!(fleet.on_poll(poll(json!({ "hold": true, "message": null }))), None);
        update(&mut fleet, "a", "running", false, 0);
        assert_eq!(update(&mut fleet, "a", "idle", true, 0), Some(Effect::Held));
        assert_eq!(fleet.held.iter().collect::<Vec<_>>(), ["h1"]);
        // It fails while the finished turn is still unread.
        update(&mut fleet, "a", "running", true, 0);
        assert!(matches!(update(&mut fleet, "a", "error", true, 0), Some(Effect::Notify { title, .. }) if title == "Agent failed: Fix login"));
        assert_eq!(update(&mut fleet, "a", "error", true, 0), None, "once");
        // Woken by a schedule, its omp does not even start.
        update(&mut fleet, "s", "hibernated", false, 0);
        assert!(matches!(update(&mut fleet, "s", "error", true, 0), Some(Effect::Notify { title, .. }) if title == "Agent failed: Fix login"));
        assert!(matches!(request(&mut fleet, "r", "b"), Some(Effect::Notify { .. })));
        let need = |alert: bool| json!({ "event": "needs.updated", "host": "h1", "data": { "need": { "projectName": "Shop" }, "alert": alert } }).to_string();
        let urgent = Effect::Notify { title: "Urgent: needs you now".into(), body: "Shop".into() };
        assert_eq!(fleet.on_event(events::NEEDS_UPDATED, "h1".into(), &need(true)), Some(urgent));
        assert_eq!(fleet.on_event(events::NEEDS_UPDATED, "h1".into(), &need(false)), None);
        let due = json!({ "event": "needs.updated", "host": "h1", "data": { "need": { "dueAt": 1000 }, "alert": true, "remind": true } }).to_string();
        let Some(Effect::Notify { title, .. }) = fleet.on_event(events::NEEDS_UPDATED, "h1".into(), &due) else { panic!("no reminder") };
        assert!(title.starts_with("Was due at "), "{title}");

        let quota = |over: bool| json!({ "event": "quota.updated", "host": "h1", "data": { "provider": "p", "until": 1, "agents": ["a", "b"], "over": over } }).to_string();
        assert!(matches!(fleet.on_event(events::QUOTA_UPDATED, "h1".into(), &quota(false)), Some(Effect::Notify { title, body }) if title.starts_with("p: limit reached until ") && body.starts_with("2 agents paused")));
        assert_eq!(fleet.on_event(events::QUOTA_UPDATED, "h2".into(), &quota(false).replace("h1", "h2")), None, "the same limit");
        assert_eq!(fleet.on_event(events::QUOTA_UPDATED, "h1".into(), &quota(true)), None);
        assert!(RELEVANT.contains(&events::QUOTA_UPDATED));

        let message = poll(json!({ "hold": true, "message": { "title": "1 thing for you today", "body": "1 finished turn", "hash": "#/", "tag": "morning" } }));
        assert_eq!(fleet.on_poll(message), Some(Effect::Notify { title: "1 thing for you today".into(), body: "1 finished turn".into() }));
        assert!(fleet.held.is_empty());
        // No answer (an older daemon): at once, as before.
        fleet.on_poll(None);
        update(&mut fleet, "c", "running", false, 0);
        assert!(matches!(update(&mut fleet, "c", "idle", true, 0), Some(Effect::Notify { .. })));
    }

    #[test]
    fn requests_notify_once_per_waiting_period() {
        let mut fleet = Fleet::default();
        update(&mut fleet, "a", "running", false, 0);
        let ask = Effect::Notify { title: "Agent needs input: Fix login".into(), body: "Delete build/?".into() };
        assert_eq!(request(&mut fleet, "r1", "a"), Some(ask.clone()));
        update(&mut fleet, "a", "waiting", false, 1);
        assert_eq!(fleet.label(), "1 needs you");
        assert_eq!(request(&mut fleet, "r2", "a"), None);
        update(&mut fleet, "a", "running", false, 0);
        assert_eq!(request(&mut fleet, "r3", "a"), Some(ask));
    }

    #[test]
    fn snapshots_set_baselines_and_hosts_going_offline_drop_agents() {
        let mut fleet = Fleet::default();
        let listing: Vec<AgentLite> = serde_json::from_value(json!([
            { "id": "a", "title": "A", "status": "waiting", "unread": false, "pendingRequests": 1 },
            { "id": "b", "title": "B", "status": "running", "unread": false },
            { "id": "c", "title": "C", "status": "idle", "unread": true }
        ]))
        .unwrap();
        fleet.on_snapshot("h1".into(), listing);
        assert_eq!(fleet.label(), "1 running · 1 needs you");
        // Already waiting at baseline time: no notification.
        assert_eq!(request(&mut fleet, "r1", "a"), None);

        let offline = json!({ "event": "host.updated", "host": "h1", "data": { "id": "h1", "online": false } });
        assert_eq!(fleet.on_event(events::HOST_UPDATED, "h1".into(), &offline.to_string()), None);
        assert_eq!(fleet.label(), IDLE_LABEL);
        let online = json!({ "event": "host.updated", "host": "h1", "data": { "id": "h1", "online": true } });
        assert_eq!(
            fleet.on_event(events::HOST_UPDATED, "h1".into(), &online.to_string()),
            Some(Effect::Snapshot(Some("h1".into())))
        );
    }

    #[test]
    fn query_values_are_percent_encoded() {
        assert_eq!(encode_query("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(encode_query("x+y/z="), "x%2By%2Fz%3D");
    }
}
