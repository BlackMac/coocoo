//! OpenAI-compatible HTTP API for agents, so tools that speak the Chat Completions API can talk
//! to any agent of the fleet:
//!
//! - `GET /v1/models`, `POST /v1/chat/completions`: every agent is a "model" (its id);
//! - `GET /agents/{id}/v1/models`, `POST /agents/{id}/v1/chat/completions`: one agent as the
//!   base URL, `model` is ignored.
//!
//! An agent keeps its own conversation: only the last user message of a request is sent, as a
//! prompt, and the answer is the assistant text of the turn it starts (tool calls and thinking
//! left out). The token is the daemon's (`Authorization: Bearer <token>`).

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use coocoo_proto::bus::BusEvent;
use coocoo_proto::insights::{Actor, Origin};
use coocoo_proto::{
    AgentStatus, AgentSummary, ApiError, ApiResult, EventEnvelope, ImageInput, ItemKind, TimelineDelta, TimelineEvent,
    TimelinePage, events,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::{self, error::RecvError};

use crate::app::{App, Caller};
use crate::server::constant_time_eq;

/// Requests carry images as base64; a peer link takes frames up to 16 MiB.
const MAX_BODY: usize = 16 << 20;
/// How often the agent's status is read again while no event arrives.
const RECHECK: Duration = Duration::from_secs(5);
/// SSE comment interval, so proxies and clients keep the stream open through long tool runs.
const KEEP_ALIVE: Duration = Duration::from_secs(15);

pub(crate) fn routes() -> Router<Arc<App>> {
    Router::new()
        .route("/v1/models", get(models_all))
        .route("/v1/chat/completions", post(chat_any))
        .route("/agents/{id}/v1/models", get(models_one))
        .route("/agents/{id}/v1/chat/completions", post(chat_one))
        .layer(DefaultBodyLimit::max(MAX_BODY))
}

// ─── Errors ───────────────────────────────────────────────────────────────────────────────────

/// An error in OpenAI's shape: `{ "error": { "message", "type", "code" } }`.
pub(crate) struct Fail(StatusCode, String);

impl From<ApiError> for Fail {
    fn from(e: ApiError) -> Self {
        let status = match e.code.as_str() {
            "invalid_params" | "unknown_method" => StatusCode::BAD_REQUEST,
            "unauthorized" => StatusCode::UNAUTHORIZED,
            "forbidden" => StatusCode::FORBIDDEN,
            "not_found" => StatusCode::NOT_FOUND,
            "conflict" => StatusCode::CONFLICT,
            "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        Fail(status, e.message)
    }
}

impl IntoResponse for Fail {
    fn into_response(self) -> Response {
        let kind = match self.0 {
            StatusCode::UNAUTHORIZED => "authentication_error",
            StatusCode::NOT_FOUND => "not_found_error",
            s if s.is_client_error() => "invalid_request_error",
            _ => "server_error",
        };
        let code = self.0.canonical_reason().unwrap_or("error").to_lowercase().replace(' ', "_");
        (self.0, axum::Json(json!({ "error": { "message": self.1, "type": kind, "code": code } }))).into_response()
    }
}

fn bad(message: impl Into<String>) -> Fail {
    Fail(StatusCode::BAD_REQUEST, message.into())
}

pub(crate) fn authorize(app: &App, headers: &HeaderMap) -> Result<(), Fail> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .unwrap_or_default();
    if constant_time_eq(token.as_bytes(), app.token.as_bytes()) {
        Ok(())
    } else {
        Err(Fail(StatusCode::UNAUTHORIZED, "missing or invalid token: send the Coocoo token as `Authorization: Bearer <token>`".into()))
    }
}

// ─── Routing into the daemon ──────────────────────────────────────────────────────────────────

/// Calls a method as a user would from a client, on this daemon (`host` = `None`) or a peer.
pub(crate) async fn call(app: &Arc<App>, host: Option<&str>, method: &str, params: Value) -> ApiResult<Value> {
    let caller = Caller {
        origin: Some(Origin { actor: Actor::User, device: None, client_id: None, agent_id: None, fleet: false, improver: None }),
        ..app.detached_caller()
    };
    app.call(&caller, host.map(str::to_owned), method, params).await?.into_value()
}

fn decode<T: serde::de::DeserializeOwned>(v: Value) -> ApiResult<T> {
    serde_json::from_value(v).map_err(ApiError::internal)
}

/// Ids and names of the peers that are online.
fn online_peers(app: &App) -> Vec<(String, String)> {
    app.peers.read().iter().map(|p| p.info()).filter(|h| h.online).map(|h| (h.id, h.name)).collect()
}

/// Every agent of the fleet that can take a prompt, with the name of its host.
async fn fleet_agents(app: &Arc<App>) -> ApiResult<Vec<(String, AgentSummary)>> {
    let local_name = app.config.lock().name.clone();
    let local: Vec<AgentSummary> = decode(call(app, None, "agents.list", json!({})).await?)?;
    let peers = online_peers(app);
    let remote = futures_util::future::join_all(peers.iter().map(|(id, _)| call(app, Some(id), "agents.list", json!({})))).await;
    let mut all: Vec<(String, AgentSummary)> = local.into_iter().map(|a| (local_name.clone(), a)).collect();
    for ((_, name), list) in peers.into_iter().zip(remote) {
        // An unreachable peer just contributes no agents.
        if let Ok(list) = list.and_then(decode::<Vec<AgentSummary>>) {
            all.extend(list.into_iter().map(|a| (name.clone(), a)));
        }
    }
    all.retain(|(_, a)| a.status != AgentStatus::Stopped);
    Ok(all)
}

/// The agent `id` and its host (`None` = this daemon).
async fn locate(app: &Arc<App>, id: &str) -> Result<(Option<String>, AgentSummary), Fail> {
    if let Some(summary) = app.agents.summary(id) {
        return Ok((None, summary));
    }
    let peers = online_peers(app);
    let lists = futures_util::future::join_all(peers.iter().map(|(host, _)| call(app, Some(host), "agents.list", json!({})))).await;
    for ((host, _), list) in peers.into_iter().zip(lists) {
        if let Some(found) = list.and_then(decode::<Vec<AgentSummary>>).ok().and_then(|l| l.into_iter().find(|a| a.id == id)) {
            return Ok((Some(host), found));
        }
    }
    Err(Fail(StatusCode::NOT_FOUND, format!("no agent `{id}` in the fleet (the model is an agent id, see GET /v1/models)")))
}

// ─── /models ──────────────────────────────────────────────────────────────────────────────────

fn model(host_name: &str, a: &AgentSummary) -> Value {
    json!({ "id": a.id, "object": "model", "created": a.created_at / 1000, "owned_by": host_name, "name": a.title })
}

async fn models_all(State(app): State<Arc<App>>, headers: HeaderMap) -> Result<Response, Fail> {
    authorize(&app, &headers)?;
    let agents = fleet_agents(&app).await?;
    let data: Vec<Value> = agents.iter().map(|(host, a)| model(host, a)).collect();
    Ok(axum::Json(json!({ "object": "list", "data": data })).into_response())
}

async fn models_one(State(app): State<Arc<App>>, Path(id): Path<String>, headers: HeaderMap) -> Result<Response, Fail> {
    authorize(&app, &headers)?;
    let (host, a) = locate(&app, &id).await?;
    let host_name = match &host {
        None => app.config.lock().name.clone(),
        Some(h) => app.peer(h).map(|p| p.info().name).unwrap_or_else(|| h.clone()),
    };
    Ok(axum::Json(json!({ "object": "list", "data": [model(&host_name, &a)] })).into_response())
}

// ─── /chat/completions ────────────────────────────────────────────────────────────────────────

#[derive(Deserialize)]
struct ChatRequest {
    #[serde(default)]
    model: Option<String>,
    messages: Vec<ChatMessage>,
    #[serde(default)]
    stream: bool,
}

#[derive(Deserialize)]
struct ChatMessage {
    role: String,
    #[serde(default)]
    content: Value,
}

/// Text and images of the last user message.
fn last_user_message(messages: &[ChatMessage]) -> Result<(String, Vec<ImageInput>), Fail> {
    let m = messages.iter().rev().find(|m| m.role == "user").ok_or_else(|| bad("`messages` has no user message"))?;
    let mut text = String::new();
    let mut images = Vec::new();
    match &m.content {
        Value::String(s) => text.push_str(s),
        Value::Array(parts) => {
            for part in parts {
                match part["type"].as_str() {
                    Some("text") => {
                        if !text.is_empty() {
                            text.push('\n');
                        }
                        text.push_str(part["text"].as_str().unwrap_or_default());
                    }
                    Some("image_url") => {
                        let url = part["image_url"]["url"].as_str().or_else(|| part["image_url"].as_str()).unwrap_or_default();
                        images.push(data_url(url)?);
                    }
                    other => return Err(bad(format!("unsupported content part type {other:?}; use text and image_url"))),
                }
            }
        }
        _ => return Err(bad("the user message has no content")),
    }
    if text.trim().is_empty() && images.is_empty() {
        return Err(bad("the user message is empty"));
    }
    Ok((text, images))
}

/// `data:<mime>;base64,<data>` as an image for the agent; other URLs are not fetched.
fn data_url(url: &str) -> Result<ImageInput, Fail> {
    let (head, data) = url
        .strip_prefix("data:")
        .and_then(|rest| rest.split_once(','))
        .ok_or_else(|| bad("images must be data: URLs (data:image/png;base64,…)"))?;
    let mime = head.strip_suffix(";base64").ok_or_else(|| bad("image data URLs must be base64"))?;
    if !mime.starts_with("image/") {
        return Err(bad(format!("{mime} is not an image")));
    }
    Ok(ImageInput { mime_type: mime.to_owned(), data: data.to_owned() })
}

async fn chat_any(State(app): State<Arc<App>>, headers: HeaderMap, body: Bytes) -> Result<Response, Fail> {
    chat(app, headers, body, None).await
}

async fn chat_one(State(app): State<Arc<App>>, Path(id): Path<String>, headers: HeaderMap, body: Bytes) -> Result<Response, Fail> {
    chat(app, headers, body, Some(id)).await
}

async fn chat(app: Arc<App>, headers: HeaderMap, body: Bytes, fixed: Option<String>) -> Result<Response, Fail> {
    authorize(&app, &headers)?;
    let req: ChatRequest = serde_json::from_slice(&body).map_err(|e| bad(format!("invalid request body: {e}")))?;
    let id = match fixed.or(req.model.filter(|m| !m.trim().is_empty())) {
        Some(id) => id.trim().to_owned(),
        None => return Err(bad("`model` must be an agent id (see GET /v1/models)")),
    };
    let (message, images) = last_user_message(&req.messages)?;
    let (host, agent) = locate(&app, &id).await?;
    match agent.status {
        AgentStatus::Running | AgentStatus::Starting | AgentStatus::Waiting => {
            let status = serde_json::to_value(agent.status).ok().and_then(|v| v.as_str().map(str::to_owned)).unwrap_or_default();
            return Err(Fail(StatusCode::CONFLICT, format!("agent `{id}` is busy ({status}); send again once its turn ended")));
        }
        AgentStatus::Stopped => return Err(Fail(StatusCode::CONFLICT, format!("agent `{id}` is archived"))),
        AgentStatus::Idle | AgentStatus::Error | AgentStatus::Hibernated => {}
    }
    let mut turn = Turn::start(app, host, id.clone(), message, images).await?;
    let completion = format!("chatcmpl-{}", coocoo_proto::util::new_id());
    let created = coocoo_proto::util::now_ms() / 1000;
    if req.stream {
        return Ok(stream(turn, completion, id, created).into_response());
    }
    let mut content = String::new();
    while let Some(piece) = turn.next().await {
        content.push_str(&piece);
    }
    Ok(axum::Json(json!({
        "id": completion,
        "object": "chat.completion",
        "created": created,
        "model": id,
        "choices": [{ "index": 0, "message": { "role": "assistant", "content": content }, "finish_reason": "stop" }],
    }))
    .into_response())
}

/// The turn as Server-Sent Events: OpenAI's `chat.completion.chunk`s, then `[DONE]`.
fn stream(turn: Turn, completion: String, model: String, created: i64) -> Sse<impl futures_util::Stream<Item = Result<Event, Infallible>>> {
    let chunk = move |delta: Value, finish: Option<&str>| {
        Event::default().data(
            json!({
                "id": completion,
                "object": "chat.completion.chunk",
                "created": created,
                "model": model,
                "choices": [{ "index": 0, "delta": delta, "finish_reason": finish }],
            })
            .to_string(),
        )
    };
    enum Phase {
        Start,
        Body,
        Finish,
        Done,
    }
    let events = futures_util::stream::unfold((turn, Phase::Start), move |(mut turn, phase)| {
        let chunk = chunk.clone();
        async move {
            let event = match phase {
                Phase::Start => (chunk(json!({ "role": "assistant", "content": "" }), None), Phase::Body),
                Phase::Body => match turn.next().await {
                    Some(piece) => (chunk(json!({ "content": piece }), None), Phase::Body),
                    None => (chunk(json!({}), Some("stop")), Phase::Finish),
                },
                Phase::Finish => (Event::default().data("[DONE]"), Phase::Done),
                Phase::Done => return None,
            };
            Some((Ok(event.0), (turn, event.1)))
        }
    });
    Sse::new(events).keep_alive(KeepAlive::new().interval(KEEP_ALIVE))
}

// ─── Following a turn ─────────────────────────────────────────────────────────────────────────

/// One turn of an agent, started by a prompt: yields the assistant text as it streams.
struct Turn {
    app: Arc<App>,
    /// `None` = this daemon.
    host: Option<String>,
    /// The agent's host id, to match events.
    host_id: String,
    id: String,
    /// Timeline items up to this one were there before the prompt.
    start_seq: u64,
    rx: broadcast::Receiver<Arc<BusEvent>>,
    /// Text passed on so far, per assistant item of the turn.
    texts: HashMap<String, String>,
    /// The item the last text came from: a new one is set apart by a blank line.
    current: Option<String>,
    /// Text ready to hand out.
    out: String,
    /// The latest error the agent reported (`AgentSummary.error`).
    error: Option<String>,
    ended: bool,
}

impl Turn {
    async fn start(app: Arc<App>, host: Option<String>, id: String, message: String, images: Vec<ImageInput>) -> Result<Turn, Fail> {
        // Subscribed before the prompt so nothing it causes is missed.
        let rx = app.emitter.subscribe();
        let last: TimelinePage = decode(call(&app, host.as_deref(), "agents.timeline", json!({ "id": id, "limit": 1 })).await?)?;
        let start_seq = last.items.last().map_or(0, |i| i.seq);
        call(&app, host.as_deref(), "agents.prompt", json!({ "id": id, "message": message, "images": images })).await?;
        let host_id = host.clone().unwrap_or_else(|| app.host_id.clone());
        Ok(Turn {
            app,
            host,
            host_id,
            id,
            start_seq,
            rx,
            texts: HashMap::new(),
            current: None,
            out: String::new(),
            error: None,
            ended: false,
        })
    }

    /// The next piece of the answer; `None` once the turn ended and everything was handed out.
    async fn next(&mut self) -> Option<String> {
        loop {
            if !self.out.is_empty() {
                return Some(std::mem::take(&mut self.out));
            }
            if self.ended {
                return None;
            }
            if let Err(err) = self.step().await {
                self.note(&format!("Coocoo lost track of the agent: {}", err.message));
                self.ended = true;
            }
        }
    }

    /// Waits for the next relevant event (or the recheck interval) and acts on it.
    async fn step(&mut self) -> ApiResult<()> {
        let event = match tokio::time::timeout(RECHECK, self.rx.recv()).await {
            Err(_) => return self.check().await,
            Ok(Err(RecvError::Lagged(_))) => {
                // Missed events: take the text from the timeline instead.
                self.catch_up().await?;
                return self.check().await;
            }
            Ok(Err(RecvError::Closed)) => return Err(ApiError::unavailable("the daemon is shutting down")),
            Ok(Ok(event)) => event,
        };
        if event.host != self.host_id || !event.json.contains(self.id.as_str()) {
            return Ok(());
        }
        let data = || serde_json::from_str::<EventEnvelope>(&event.json).map(|e| e.data).ok();
        match event.name.as_str() {
            events::AGENT_TIMELINE => {
                let Some(ev) = data().and_then(|d| serde_json::from_value::<TimelineEvent>(d).ok()) else { return Ok(()) };
                if ev.agent_id == self.id && ev.item.kind == ItemKind::Assistant && ev.item.seq > self.start_seq {
                    self.absorb(&ev.item.id, ev.item.text.as_deref().unwrap_or_default());
                }
            }
            events::AGENT_DELTA => {
                let Some(d) = data().and_then(|d| serde_json::from_value::<TimelineDelta>(d).ok()) else { return Ok(()) };
                // Only items known as this turn's assistant text (not thinking).
                if d.agent_id == self.id && self.texts.contains_key(&d.item_id) {
                    self.push(&d.item_id, &d.text);
                }
            }
            events::AGENT_UPDATED => {
                let Some(s) = data().and_then(|d| serde_json::from_value::<AgentSummary>(d).ok()) else { return Ok(()) };
                if s.id == self.id {
                    self.error = s.error;
                    return self.check().await;
                }
            }
            events::AGENT_REMOVED if data().is_some_and(|d| d["id"] == self.id.as_str()) => {
                self.note("The agent was deleted.");
                self.ended = true;
            }
            _ => {}
        }
        Ok(())
    }

    /// Reads the agent's status now (an event may predate the prompt) and ends the turn once it
    /// is over or waits for the user.
    async fn check(&mut self) -> ApiResult<()> {
        let output = call(&self.app, self.host.as_deref(), "agents.output", json!({ "id": self.id })).await?;
        let status: AgentStatus = decode(output["status"].clone())?;
        match status {
            // It goes on by itself, but not while a client keeps its request open.
            AgentStatus::Running | AgentStatus::Starting if output["paused"].is_object() => {
                self.catch_up().await?;
                let until = output["paused"]["until"].as_i64().and_then(|ms| jiff::Timestamp::from_millisecond(ms).ok()).map(|t| t.to_string()).unwrap_or_default();
                self.note(&format!("The agent is paused until {until} at a limit of its model provider and goes on by itself then."));
                self.ended = true;
                return Ok(());
            }
            AgentStatus::Running | AgentStatus::Starting => return Ok(()),
            AgentStatus::Idle | AgentStatus::Hibernated | AgentStatus::Stopped | AgentStatus::Waiting | AgentStatus::Error => {}
        }
        self.catch_up().await?;
        match status {
            AgentStatus::Waiting => self.note("The agent is waiting for your answer in Coocoo; answer it there."),
            AgentStatus::Error => {
                let error = self.error.clone().unwrap_or_else(|| "unknown error".to_owned());
                self.note(&format!("The turn failed: {}", error.lines().next().unwrap_or_default()));
            }
            _ => {}
        }
        self.ended = true;
        Ok(())
    }

    /// Takes the assistant text of the turn from the timeline, for what the events missed.
    async fn catch_up(&mut self) -> ApiResult<()> {
        let mut items = Vec::new();
        let mut before: Option<u64> = None;
        loop {
            let mut params = json!({ "id": self.id, "limit": 200 });
            if let Some(b) = before {
                params["before"] = json!(b);
            }
            let page: TimelinePage = decode(call(&self.app, self.host.as_deref(), "agents.timeline", params).await?)?;
            let oldest = page.items.first().map(|i| i.seq);
            let more = page.has_more && oldest.is_some_and(|s| s > self.start_seq + 1);
            items.splice(0..0, page.items.into_iter().filter(|i| i.seq > self.start_seq));
            if !more {
                break;
            }
            before = oldest;
        }
        for item in items.iter().filter(|i| i.kind == ItemKind::Assistant) {
            self.absorb(&item.id, item.text.as_deref().unwrap_or_default());
        }
        Ok(())
    }

    /// The item's whole text so far: passes on what is new.
    fn absorb(&mut self, item: &str, text: &str) {
        let seen = self.texts.entry(item.to_owned()).or_default();
        if text.len() > seen.len() && text.starts_with(seen.as_str()) {
            let new = text[seen.len()..].to_owned();
            self.push(item, &new);
        }
    }

    fn push(&mut self, item: &str, text: &str) {
        if text.is_empty() {
            return;
        }
        if self.current.as_deref() != Some(item) {
            if self.current.is_some() {
                self.out.push_str("\n\n");
            }
            self.current = Some(item.to_owned());
        }
        self.out.push_str(text);
        self.texts.entry(item.to_owned()).or_default().push_str(text);
    }

    /// A note from Coocoo after the agent's text.
    fn note(&mut self, text: &str) {
        if self.current.is_some() || !self.out.is_empty() {
            self.out.push_str("\n\n");
        }
        self.out.push_str(&format!("[Coocoo: {text}]"));
        self.current = Some(String::new());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn msg(role: &str, content: Value) -> ChatMessage {
        ChatMessage { role: role.to_owned(), content }
    }

    #[test]
    fn takes_the_last_user_message() {
        let messages = [
            msg("system", json!("be brief")),
            msg("user", json!("first")),
            msg("assistant", json!("ok")),
            msg("user", json!([{ "type": "text", "text": "look" }, { "type": "image_url", "image_url": { "url": "data:image/png;base64,AAAA" } }])),
        ];
        let (text, images) = last_user_message(&messages).ok().unwrap();
        assert_eq!(text, "look");
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].mime_type, "image/png");
        assert_eq!(images[0].data, "AAAA");

        assert!(last_user_message(&[msg("system", json!("x"))]).is_err());
        assert!(last_user_message(&[msg("user", json!("  "))]).is_err());
        let remote = [msg("user", json!([{ "type": "image_url", "image_url": { "url": "https://x/y.png" } }]))];
        assert!(last_user_message(&remote).is_err());
    }
}
