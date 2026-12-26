//! Other agents' requests for an agent that manages them (a project's coordinator, a persona's
//! assistant): it knows what they ask, answers for the user, or passes a request on to the user.
//!
//! - **Knowing**: an agent it handed work to that opens a dialog is reported to it with the
//!   request itself ([`request_view`]: kind, questions, options, defaults, the form) and the
//!   agent's text leading up to it ([`lead_text`]); `coocoo_output`, `coocoo_wait` and
//!   `coocoo_agents` show the open requests the same way.
//! - **Answering** (`coocoo_request_answer`): the answer goes to the agent like the user's would
//!   ([`Agents::answer_dialog`]) and both chats say who gave it. Refused for secrets, for
//!   permissions (tool and plan approvals) and for Coocoo's own confirmations: those are the
//!   user's alone.
//! - **Relaying** (`coocoo_request_relay`): a copy of the request ([`UiRequest::relay`]) waits in
//!   the manager's chat (`State::relays`), rendered like the original. Whichever copy is answered
//!   first answers the agent; closing the original closes every copy ([`Agents::request_closed`])
//!   with a note in the manager's chat and a report of the outcome. A secret's value goes from
//!   the dialog to the store only (`secrets.provide`); the manager learns "saved" or "declined".
//! - **Linked hosts**: the Fleet Coordinator acts on the requests in other coordinators' chats
//!   ([`crate::fleet`]), their own and copies they passed on, which stand for the original. A copy
//!   of another host's request carries that host (`relay.hostId`); its answer is forwarded there,
//!   and what became of the original comes back through [`crate::mailbox`].
//! - **Restarts**: a copy outlives the daemon with its original ([`crate::kept`]). Where that one
//!   died with it (a permission), the next start closes the copy with a note and marks the asking
//!   agent ([`RelayAgain`]): the request it opens in its resumed turn is passed on to the same
//!   chat again.

use std::borrow::Cow;
use std::sync::Arc;

use coocoo_proto::util::{new_id, now_ms, truncate};
use coocoo_proto::{ApiError, ApiResult, ItemKind, RequestRelay, UiRequest, events};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::Agents;
use crate::coordinator::Manages;
use crate::report::{Outcome, Report};
use crate::state::{Agent, Life};

/// Longest note a manager adds to a relayed request, in characters.
const NOTE_CHARS: usize = 1000;
/// Longest text leading up to a request that a report quotes, in bytes.
const LEAD_BYTES: usize = 4000;
/// Longest answer quoted in notes and reports, in bytes.
const ANSWER_BYTES: usize = 2000;
/// Data URIs (images in a form) longer than this are left out of what an agent reads.
const DATA_URI_BYTES: usize = 200;

/// The relay of this agent's request was cut off by a restart: pass its next request on to
/// `owner_id` again (`meta.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RelayAgain {
    pub owner_id: String,
    /// The owner's host, when it is a linked one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Who answered a request.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum By {
    /// The user, in the asking agent's chat.
    User,
    /// The user, in the chat of the agent (id) that passed the request on.
    Relay(String),
    /// A managing agent (id), for the user.
    Agent(String),
}

/// How a request was closed.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum End {
    /// Answered; `answer` is readable text ([`answer_text`]; for a secret only that it was saved).
    Answered { answer: String, by: By },
    /// Dismissed (a secret: declined).
    Dismissed(By),
    /// omp or the tool call withdrew it (abort, timeout).
    Withdrawn,
    /// It went with the agent's process (hibernation, archive, crash).
    Gone,
    /// The daemon goes down: relayed copies are settled on the next start.
    Shutdown,
}

/// A permission only the user grants: a tool or plan approval.
pub(crate) fn approval(request: &UiRequest) -> bool {
    request.method == "select" && (request.payload.get("approval") == Some(&Value::Bool(true)) || request.payload.get("planFilePath").is_some_and(Value::is_string))
}

fn payload_str<'a>(request: &'a UiRequest, key: &str) -> Option<&'a str> {
    request.payload.get(key).and_then(Value::as_str)
}

/// `request`'s answer `body` (omp reply without `type`/`id`) as readable text, cut to a length
/// for notes and reports.
pub(crate) fn answer_text(request: &UiRequest, body: &Map<String, Value>) -> String {
    truncate(&answer_in_full(request, body), ANSWER_BYTES)
}

pub(crate) fn answer_in_full(request: &UiRequest, body: &Map<String, Value>) -> String {
    if body.get("cancelled") == Some(&Value::Bool(true)) {
        return "dismissed".to_owned();
    }
    if let Some(confirmed) = body.get("confirmed").and_then(Value::as_bool) {
        let (yes, no) = (payload_str(request, "yesLabel").unwrap_or("Yes"), payload_str(request, "noLabel").unwrap_or("No"));
        (if confirmed { yes } else { no }).to_owned()
    } else if let Some(value) = body.get("value").and_then(Value::as_str) {
        value.to_owned()
    } else if let Some(answers) = body.get("answers").and_then(Value::as_array) {
        let questions = request.payload.get("questions").and_then(Value::as_array);
        let lines: Vec<String> = answers
            .iter()
            .map(|a| {
                let id = a.get("id").and_then(Value::as_str).unwrap_or_default();
                let question = questions
                    .into_iter()
                    .flatten()
                    .find(|q| q.get("id").and_then(Value::as_str) == Some(id))
                    .and_then(|q| q.get("question").and_then(Value::as_str))
                    .unwrap_or(id);
                let mut picked: Vec<&str> = a.get("selectedOptions").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).collect();
                if let Some(custom) = a.get("customInput").and_then(Value::as_str).map(str::trim).filter(|c| !c.is_empty()) {
                    picked.push(custom);
                }
                format!("{question} → {}", picked.join(", "))
            })
            .collect();
        lines.join("\n")
    } else if let Some(data) = body.get("data").and_then(Value::as_object) {
        let fields: Vec<String> = data
            .iter()
            .map(|(name, value)| match value {
                Value::String(s) => format!("{name}: {s}"),
                other => format!("{name}: {other}"),
            })
            .collect();
        fields.join("; ")
    } else {
        Value::Object(body.clone()).to_string()
    }
}

/// `text` without the bulk of long data URIs (images of a form).
fn strip_data_uris(text: &str) -> Cow<'_, str> {
    if !text.contains("data:") {
        return Cow::Borrowed(text);
    }
    let mut out = String::with_capacity(text.len().min(4096));
    let mut rest = text;
    while let Some(at) = rest.find("data:") {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = tail.find(['"', '\'', ')', ' ', '>', '\n']).unwrap_or(tail.len());
        out.push_str(if end > DATA_URI_BYTES { "data:…" } else { &tail[..end] });
        rest = &tail[end..];
    }
    out.push_str(rest);
    Cow::Owned(out)
}

fn strip_value(value: &mut Value) {
    match value {
        Value::String(s) => {
            if let Cow::Owned(stripped) = strip_data_uris(s) {
                *s = stripped;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(strip_value),
        Value::Object(map) => map.values_mut().for_each(strip_value),
        _ => {}
    }
}

/// How a managing agent answers `request`, for its view.
fn answer_hint(request: &UiRequest) -> &'static str {
    if request.method == "secret" {
        return "Only the user can give a secret: pass it on with coocoo_request_relay (you never see the value).";
    }
    if approval(request) {
        return "A permission only the user grants: pass it on with coocoo_request_relay.";
    }
    match request.method.as_str() {
        "ask" => "coocoo_request_answer with response {\"answers\": [{\"id\": <question id>, \"selectedOptions\": [<option labels>], \"customInput\": <own text, optional>}]}, one entry per question; or {\"cancelled\": true}. Or pass it on with coocoo_request_relay.",
        "select" => "coocoo_request_answer with response {\"value\": <one of options>}; or {\"cancelled\": true}. Or pass it on with coocoo_request_relay.",
        "confirm" => "coocoo_request_answer with response {\"confirmed\": true | false}; or {\"cancelled\": true}. Or pass it on with coocoo_request_relay.",
        "input" | "editor" => "coocoo_request_answer with response {\"value\": <text>}; or {\"cancelled\": true}. Or pass it on with coocoo_request_relay.",
        "form" => "coocoo_request_answer with response {\"data\": {<control name>: <value; a list for a group of checkboxes; true for a lone checkbox>}}; or {\"cancelled\": true}. Or pass it on with coocoo_request_relay.",
        _ => "Pass it on with coocoo_request_relay.",
    }
}

/// An open request as an agent reads it: id, kind, when, and what it asks (the dialog's content
/// with its options and defaults; images left out). `manager`: with how to answer it.
pub(crate) fn request_view(request: &UiRequest, manager: bool) -> Value {
    let mut view = Map::new();
    view.insert("requestId".to_owned(), Value::String(request.id.clone()));
    view.insert("kind".to_owned(), Value::String(request.method.clone()));
    if let Ok(at) = jiff::Timestamp::from_millisecond(request.created_at) {
        view.insert("since".to_owned(), Value::String(at.to_string()));
    }
    if let Value::Object(payload) = &request.payload {
        for (key, value) in payload {
            if matches!(key.as_str(), "type" | "id" | "method" | "timeout" | "projectId" | "toolCallId" | "parentToolCallId" | crate::kept::OWN) {
                continue;
            }
            let mut value = value.clone();
            strip_value(&mut value);
            view.insert(key.clone(), value);
        }
    }
    if manager {
        view.insert("answerWith".to_owned(), Value::String(answer_hint(request).to_owned()));
    }
    Value::Object(view)
}

/// The newest text the agent wrote in its current turn: what leads up to a request.
pub(crate) fn lead_text(agent: &Agent) -> Option<String> {
    let tail = agent.timeline.lock().tail();
    for item in tail.iter().rev() {
        match item.kind {
            ItemKind::User => break,
            ItemKind::Assistant => {
                if let Some(text) = item.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
                    return Some(truncate(text, LEAD_BYTES));
                }
            }
            _ => {}
        }
    }
    None
}

/// Check that `body` answers `request` (for an answer by an agent: the user's dialogs check
/// themselves).
pub(crate) fn check_response(request: &UiRequest, body: &Map<String, Value>) -> ApiResult<()> {
    let bad = |why: String| Err(ApiError::invalid(why));
    if body.get("cancelled") == Some(&Value::Bool(true)) {
        return Ok(());
    }
    let strings = |value: Option<&Value>| -> Vec<String> {
        value.and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect()
    };
    match request.method.as_str() {
        "ask" => {
            let Some(answers) = body.get("answers").and_then(Value::as_array) else {
                return bad("an `ask` request is answered with {\"answers\": [...]}, one entry per question".to_owned());
            };
            let questions = request.payload.get("questions").and_then(Value::as_array).cloned().unwrap_or_default();
            for q in &questions {
                let id = q.get("id").and_then(Value::as_str).unwrap_or_default();
                let labels = q.get("options").and_then(Value::as_array).into_iter().flatten().filter_map(|o| o.get("label").and_then(Value::as_str)).collect::<Vec<_>>();
                let Some(answer) = answers.iter().find(|a| a.get("id").and_then(Value::as_str) == Some(id)) else {
                    return bad(format!("question `{id}` has no answer"));
                };
                let picked = strings(answer.get("selectedOptions"));
                if let Some(unknown) = picked.iter().find(|p| !labels.contains(&p.as_str())) {
                    return bad(format!("question `{id}` has no option `{unknown}`; its options are {labels:?} (put anything else into customInput)"));
                }
                if picked.len() > 1 && q.get("multi") != Some(&Value::Bool(true)) {
                    return bad(format!("question `{id}` takes one option"));
                }
                let custom = answer.get("customInput").and_then(Value::as_str).is_some_and(|c| !c.trim().is_empty());
                if picked.is_empty() && !custom {
                    return bad(format!("question `{id}` needs an option or customInput"));
                }
            }
            if let Some(stray) = answers.iter().filter_map(|a| a.get("id").and_then(Value::as_str)).find(|id| !questions.iter().any(|q| q.get("id").and_then(Value::as_str) == Some(id))) {
                return bad(format!("there is no question `{stray}`"));
            }
            Ok(())
        }
        "select" => {
            let options = strings(request.payload.get("options"));
            match body.get("value").and_then(Value::as_str) {
                Some(value) if options.iter().any(|o| o == value) => Ok(()),
                _ => bad(format!("a `select` request is answered with {{\"value\": <one of {options:?}>}}")),
            }
        }
        "confirm" if body.get("confirmed").is_some_and(Value::is_boolean) => Ok(()),
        "confirm" => bad("a `confirm` request is answered with {\"confirmed\": true | false}".to_owned()),
        "input" | "editor" if body.get("value").is_some_and(Value::is_string) => Ok(()),
        "input" | "editor" => bad(format!("an `{}` request is answered with {{\"value\": <text>}}", request.method)),
        "form" if body.get("data").is_some_and(Value::is_object) => Ok(()),
        "form" => bad("a `form` request is answered with {\"data\": {<control name>: <value>}}".to_owned()),
        other => bad(format!("a `{other}` request cannot be answered here")),
    }
}

impl Agents {
    /// `agent` opened `request` for the user: whoever it works for hears of it, and a relay a
    /// restart cut off is offered again.
    pub(crate) fn request_opened(&self, agent: &Arc<Agent>, request: &UiRequest) {
        self.report_waiting(agent, request);
        self.relay_again(agent, request);
    }

    /// A dialog of `agent` was closed: log it, say in its chat who answered for the user, and
    /// close the copies other agents passed on, telling them how it ended.
    pub(crate) fn request_closed(&self, agent: &Agent, request: &UiRequest, end: End) {
        let (kind, reason, by) = match &end {
            End::Answered { by, .. } => ("request.answer", None, Some(by)),
            End::Dismissed(by) => ("request.cancel", Some("user"), Some(by)),
            End::Withdrawn => ("request.cancel", Some("omp"), None),
            End::Gone | End::Shutdown => ("request.cancel", Some("process"), None),
        };
        self.record_agent(agent, kind, |event| {
            let mut event = event.ms(now_ms() - request.created_at).meta("method", request.method.as_str());
            if let Some(reason) = reason {
                event = event.meta("reason", reason);
            }
            match by {
                Some(By::Relay(_)) => event.meta("by", "relay"),
                Some(By::Agent(_)) => event.meta("by", "agent"),
                _ => event,
            }
        });
        if end == End::Shutdown {
            return;
        }
        let Ok(agent) = self.get(&agent.id) else { return };
        let title_of = |id: &str| self.agent_label(id);
        let secret = (request.method == "secret").then(|| payload_str(request, "name").unwrap_or("the secret").to_owned());
        // Who decided in the user's name, in the asking agent's chat.
        let attribution = match (&end, &secret) {
            (End::Answered { by: By::Relay(owner), .. }, Some(name)) => Some(format!("The user saved {name} in the chat of {}.", title_of(owner))),
            (End::Answered { answer, by: By::Relay(owner) }, None) => Some(format!("Answered by the user in the chat of {}: {answer}", title_of(owner))),
            (End::Answered { answer, by: By::Agent(owner) }, _) => Some(format!("Answered by {} for the user: {answer}", title_of(owner))),
            (End::Dismissed(By::Relay(owner)), _) => Some(format!("Dismissed by the user in the chat of {}.", title_of(owner))),
            _ => None,
        };
        if let Some(text) = attribution {
            self.notice_later(&agent, text);
        }
        let title = crate::report::title(&agent.summary().title);
        let closed_report = |text: String| Report {
            agent_id: agent.id.clone(),
            title: title.clone(),
            outcome: Outcome::Closed,
            text: Some(text),
            error: None,
            quiet: false,
            at: now_ms(),
            request_id: Some(request.id.clone()),
            host: None,
            more: false,
            trails: Vec::new(),
            foreign: false,
            orders: None,
        };
        self.mail_closed(&agent.id, &request.id, |owner| {
            let (notice, report) = closed_texts(&end, secret.as_deref(), owner, &title, &title_of);
            (notice, report.map(closed_report))
        });
        for owner in self.relay_owners(&agent.id, &request.id) {
            let copies: Vec<UiRequest> = {
                let mut st = owner.state.lock();
                let (closed, kept) = std::mem::take(&mut st.relays).into_iter().partition(|r| is_copy_of(r, &agent.id, &request.id));
                st.relays = kept;
                st.sync();
                closed
            };
            for copy in &copies {
                self.emit_resolved(&owner.id, &copy.id);
            }
            let (notice, report) = closed_texts(&end, secret.as_deref(), &owner.id, &title, &title_of);
            self.notice_later(&owner, notice);
            if let Some(text) = report {
                {
                    let mut st = owner.state.lock();
                    let quiet = st.awaiting.iter().any(|a| a.agent_id == agent.id && a.quiet) || self.on_round(&owner.id);
                    st.reports.push(Report { quiet, ..closed_report(text) });
                }
                self.deliver_reports(&owner);
            }
            self.changed(&owner);
        }
    }

    /// Agents that passed on request `request_id` of `agent_id`.
    fn relay_owners(&self, agent_id: &str, request_id: &str) -> Vec<Arc<Agent>> {
        self.agents.read().values().filter(|a| a.state.lock().relays.iter().any(|r| is_copy_of(r, agent_id, request_id))).cloned().collect()
    }

    /// Where the copy `relay_id` in `owner`'s chat comes from; `None` when it is none.
    pub(crate) fn relay_of(&self, owner: &Agent, relay_id: &str) -> Option<RequestRelay> {
        owner.state.lock().relays.iter().find(|r| r.id == relay_id).and_then(|r| r.relay.clone())
    }

    /// Close the copy `relay_id` in `owner`'s chat whose original is gone without a word (a
    /// race with its answer).
    pub(crate) fn drop_relay(&self, owner: &Arc<Agent>, relay_id: &str) {
        let dropped = {
            let mut st = owner.state.lock();
            let before = st.relays.len();
            st.relays.retain(|r| r.id != relay_id);
            st.sync();
            st.relays.len() != before
        };
        if dropped {
            self.emit_resolved(&owner.id, relay_id);
            self.changed(owner);
        }
    }

    /// `owner` was archived or deleted: the copies in its chat go (the originals stay open).
    pub(crate) fn relays_owner_gone(&self, owner: &Arc<Agent>) {
        let copies = {
            let mut st = owner.state.lock();
            let copies = std::mem::take(&mut st.relays);
            st.sync();
            copies
        };
        for copy in &copies {
            self.emit_resolved(&owner.id, &copy.id);
        }
        if !copies.is_empty() {
            self.changed(owner);
        }
    }

    /// Open requests of agent `id` (its own dialogs, not copies it passed on).
    pub(crate) fn open_requests(&self, id: &str) -> Vec<UiRequest> {
        self.get(id).map(|a| a.state.lock().dialogs().cloned().collect()).unwrap_or_default()
    }

    /// Copies agent `id` passed on, as `(copy id, where from)`.
    pub(crate) fn relayed_by(&self, id: &str) -> Vec<(String, RequestRelay)> {
        let Ok(agent) = self.get(id) else { return Vec::new() };
        let st = agent.state.lock();
        st.relays.iter().filter_map(|r| Some((r.id.clone(), r.relay.clone()?))).collect()
    }

    /// The open request `request_id` of `agent` (titled `title`) that a managing agent may act
    /// on: not one of Coocoo's own confirmations.
    pub(crate) fn open_request(&self, agent: &Agent, title: &str, request_id: &str) -> ApiResult<UiRequest> {
        let request = agent.state.lock().dialogs().find(|r| r.id == request_id).cloned();
        let request = request.ok_or_else(|| {
            ApiError::not_found(format_args!("open request {request_id} of “{title}” (it was answered or withdrawn; coocoo_output shows what is open)"))
        })?;
        if self.confirmations.lock().contains_key(request_id) {
            return Err(ApiError::invalid(
                "this is Coocoo's own confirmation of something an agent asked it to do: only the user answers it, in that chat",
            ));
        }
        Ok(request)
    }

    /// `coocoo_request_answer` for the tool of `caller`.
    pub(crate) fn request_answer_tool(&self, caller: &str, target: &str, request_id: &str, response: Value) -> ApiResult<String> {
        let me = self.get(caller)?.summary();
        let manages = self.handle().block_on(self.manages(&me));
        self.answer_for_user(&me.id, manages, target, request_id, response)
    }

    /// `caller` (managing what `manages` says) answers request `request_id` of `target` for the
    /// user.
    pub(crate) fn answer_for_user(&self, caller: &str, manages: Manages, target: &str, request_id: &str, response: Value) -> ApiResult<String> {
        let me = self.get(caller)?.summary();
        self.managed(&me, manages, target)?;
        self.answer_open(&self.get(target)?, request_id, response, caller)
    }

    /// The agent `by` answers open request `request_id` of `agent` for the user; the caller has
    /// checked that it may act for this agent. What is the user's alone is refused.
    pub(crate) fn answer_open(&self, agent: &Arc<Agent>, request_id: &str, response: Value, by: &str) -> ApiResult<String> {
        let title = agent.summary().title;
        let request = self.open_request(agent, &title, request_id)?;
        if request.method == "secret" {
            return Err(ApiError::invalid(
                "a secret request: only the user can give the value, and you never see it. Pass it on with coocoo_request_relay",
            ));
        }
        if approval(&request) {
            return Err(ApiError::invalid("a permission (tool or plan approval): only the user grants it. Pass it on with coocoo_request_relay"));
        }
        let Value::Object(body) = response else {
            return Err(ApiError::invalid("`response` must be an object"));
        };
        check_response(&request, &body)?;
        let answer = self.answer_dialog(agent, request_id, body, By::Agent(by.to_owned()))?;
        Ok(format!(
            "Answered “{title}”'s request for the user: {answer}. Both chats show it as your answer, so the user sees what you decided in their name."
        ))
    }

    /// `coocoo_request_relay` for the tool of `caller`.
    pub(crate) fn request_relay_tool(&self, caller: &str, target: &str, request_id: &str, note: Option<String>) -> ApiResult<String> {
        let me = self.get(caller)?.summary();
        let manages = self.handle().block_on(self.manages(&me));
        self.relay_for_user(&me.id, manages, target, request_id, note)
    }

    /// `caller` passes request `request_id` of `target` on to the user in its own chat.
    pub(crate) fn relay_for_user(&self, caller: &str, manages: Manages, target: &str, request_id: &str, note: Option<String>) -> ApiResult<String> {
        let me = self.get(caller)?.summary();
        self.managed(&me, manages, target)?;
        self.relay_open(caller, &self.get(target)?, request_id, note)
    }

    /// The agent `caller` of this host passes open request `request_id` of `agent` on to the user;
    /// the caller has checked that it may act for this agent.
    pub(crate) fn relay_open(&self, caller: &str, agent: &Arc<Agent>, request_id: &str, note: Option<String>) -> ApiResult<String> {
        let title = &agent.summary().title;
        let request = self.open_request(agent, title, request_id)?;
        let owner = self.get(caller)?;
        let Some(copy) = self.add_relay(&owner, &request, title, clean_note(note), None) else {
            return Ok(format!("“{title}”'s request {request_id} already waits in your chat."));
        };
        // It may have been answered in between: then the copy must not linger.
        if !agent.state.lock().dialogs().any(|r| r.id == request_id) {
            self.drop_relay(&owner, &copy.id);
            return Err(ApiError::conflict(format!("“{title}”'s request {request_id} was answered or withdrawn meanwhile")));
        }
        self.notice_later(agent, format!("Passed on to the user in the chat of {}.", self.agent_label(caller)));
        Ok(self.passed_on(caller, title, request.method == "secret"))
    }

    /// What the tool of `caller` says after passing a request of `title` on.
    pub(crate) fn passed_on(&self, caller: &str, title: &str, secret: bool) -> String {
        let outcome = if secret { "whether the user saved the secret or declined (never the value)" } else { "the user's answer" };
        let round = if self.on_round(caller) {
            " Nobody is watching now (daily round): it waits until the user comes."
        } else {
            ""
        };
        format!(
            "Passed on: the dialog waits in your chat, marked as coming from “{title}”, and stays answerable in its own chat; the first answer counts. Coocoo reports the outcome to you ({outcome}). Tell the user briefly and end your turn.{round}"
        )
    }

    /// Put a copy of `request` (of the agent titled `title`, on the linked host `host` or this
    /// one) into `owner`'s chat. `None` when it is there already or `owner` is archived.
    pub(crate) fn add_relay(&self, owner: &Arc<Agent>, request: &UiRequest, title: &str, note: Option<String>, host: Option<&str>) -> Option<UiRequest> {
        let copy = UiRequest {
            id: new_id(),
            agent_id: owner.id.clone(),
            method: request.method.clone(),
            payload: request.payload.clone(),
            created_at: now_ms(),
            relay: Some(RequestRelay {
                agent_id: request.agent_id.clone(),
                agent_title: title.to_owned(),
                request_id: request.id.clone(),
                host_id: host.map(str::to_owned),
                note,
            }),
        };
        {
            let mut st = owner.state.lock();
            if st.deleted || st.life == Life::Stopped || st.relays.iter().any(|r| is_copy_of(r, &request.agent_id, &request.id)) {
                return None;
            }
            st.relays.push(copy.clone());
            st.stretch = None;
            st.sync();
        }
        self.emitter.emit(events::AGENT_REQUEST, &copy);
        self.record_agent(owner, "request.relay", |event| event.meta("method", copy.method.as_str()));
        self.changed(owner);
        Some(copy)
    }

    /// `agent`'s relay was cut off by a restart: pass `request` on to the same chat again.
    fn relay_again(&self, agent: &Arc<Agent>, request: &UiRequest) {
        if request.relay.is_some() || self.confirmations.lock().contains_key(&request.id) {
            return;
        }
        let again = std::mem::take(&mut agent.state.lock().relay_again);
        if again.is_empty() {
            return;
        }
        self.changed(agent);
        let title = agent.summary().title;
        for RelayAgain { owner_id, host, note } in again {
            if let Some(host) = host {
                if self.follows(crate::fleet::Lead::Fleet, &host, &owner_id) {
                    self.mail_relay_again(&host, &owner_id, request, &title, note);
                }
                continue;
            }
            let Ok(owner) = self.get(&owner_id) else { continue };
            if self.add_relay(&owner, request, &title, note, None).is_some() {
                self.notice_later(&owner, format!("“{title}” asks again after the restart: passed on here again."));
            }
        }
    }

    /// A turn of `agent` ended: a relay to offer again applies to that turn only.
    pub(crate) fn relay_turn_ended(&self, agent: &Arc<Agent>) {
        if !std::mem::take(&mut agent.state.lock().relay_again).is_empty() {
            self.changed(agent);
        }
    }

    /// After a start: a copy whose original did not outlive the daemon is closed with a note, and
    /// the asking agent's next request is passed on again.
    pub(crate) fn relays_after_restart(&self) {
        self.remote_relays_after_restart();
        let all: Vec<Arc<Agent>> = self.agents.read().values().cloned().collect();
        let open = self.dialogs_open();
        for owner in &all {
            let copies = {
                let mut st = owner.state.lock();
                // The dialogs of a linked host may well have outlived this daemon.
                let alive = |r: &RequestRelay| r.host_id.is_some() || open.contains(&(r.agent_id.clone(), r.request_id.clone()));
                let (kept, copies) = std::mem::take(&mut st.relays).into_iter().partition(|r| r.relay.as_ref().is_some_and(alive));
                st.relays = kept;
                st.sync();
                let copies: Vec<UiRequest> = copies;
                copies
            };
            if copies.is_empty() {
                continue;
            }
            for relay in copies.into_iter().filter_map(|c| c.relay) {
                if let Ok(target) = self.get(&relay.agent_id) {
                    let marked = {
                        let mut st = target.state.lock();
                        let alive = !st.deleted && st.life != Life::Stopped;
                        if alive {
                            st.relay_again.push(RelayAgain { owner_id: owner.id.clone(), host: None, note: relay.note.clone() });
                        }
                        alive
                    };
                    if marked {
                        self.changed(&target);
                    }
                }
                self.notice_later(owner, cut_off_notice(&format!("“{}”", relay.agent_title)));
            }
            self.changed(owner);
        }
    }

    /// Every open dialog of this host's agents, as `(agent id, request id)`.
    pub(crate) fn dialogs_open(&self) -> std::collections::HashSet<(String, String)> {
        self.agents.read().values().flat_map(|a| a.state.lock().dialogs().map(|r| (a.id.clone(), r.id.clone())).collect::<Vec<_>>()).collect()
    }

    /// A notice in `agent`'s chat, written off the caller's thread.
    pub(crate) fn notice_later(&self, agent: &Arc<Agent>, text: String) {
        let Some(me) = self.me.upgrade() else { return };
        let agent = agent.clone();
        self.handle().spawn(async move {
            me.push_item(&agent, ItemKind::Notice, text).await;
        });
    }
}

/// For the chat a request of `title` was passed on to, when that agent's host restarted.
pub(crate) fn cut_off_notice(title: &str) -> String {
    format!("{title}'s request you passed on was cut off when Coocoo restarted. When it asks again, the new request is passed on here again.")
}

pub(crate) fn clean_note(note: Option<String>) -> Option<String> {
    note.map(|n| n.trim().chars().take(NOTE_CHARS).collect::<String>()).filter(|n| !n.is_empty())
}

fn is_copy_of(copy: &UiRequest, agent_id: &str, request_id: &str) -> bool {
    copy.relay.as_ref().is_some_and(|r| r.agent_id == agent_id && r.request_id == request_id)
}

/// What closing a copy says in its owner's chat, and the report the owner gets (none when it
/// answered itself). `secret`: the requested secret's name.
fn closed_texts(end: &End, secret: Option<&str>, owner: &str, title: &str, title_of: &dyn Fn(&str) -> String) -> (String, Option<String>) {
    // Where it was answered, in the owner's chat and in its report.
    let place = |by: &By, mine: &str| match by {
        By::User => " in its own chat".to_owned(),
        By::Relay(id) if id == owner => mine.to_owned(),
        By::Relay(id) => format!(" in the chat of {}", title_of(id)),
        By::Agent(id) => format!(" (by {})", title_of(id)),
    };
    match (end, secret) {
        (End::Answered { by, .. }, Some(name)) => (
            format!("The user saved {name} for “{title}”{}.", place(by, " here")),
            Some(format!("The user saved the secret {name}{}. You do not see its value; “{title}” gets it as ${name}.", place(by, " in your chat"))),
        ),
        (End::Answered { by: By::Agent(id), answer }, None) if id == owner => (format!("Answered “{title}”'s request for the user: {answer}"), None),
        (End::Answered { by: By::Agent(id), answer }, None) => (
            format!("“{title}”'s request was answered by {}: {answer}", title_of(id)),
            Some(format!("It was answered for the user by {}: {answer}", title_of(id))),
        ),
        (End::Answered { by, answer }, None) => (
            format!("“{title}”'s request was answered{}: {answer}", place(by, " here")),
            Some(format!("The user answered the request you passed on{}: {answer}", place(by, " in your chat"))),
        ),
        (End::Dismissed(by), Some(name)) => (
            format!("The user declined to give {name} to “{title}”{}.", place(by, " here")),
            Some(format!("The user declined to provide the secret {name}{}.", place(by, " in your chat"))),
        ),
        (End::Dismissed(by), None) => (
            format!("“{title}”'s request was dismissed{}.", place(by, " here")),
            Some(format!("The user dismissed the request you passed on{}.", place(by, " in your chat"))),
        ),
        (End::Withdrawn, _) => (
            format!("“{title}” withdrew its request (its turn was aborted or the dialog timed out)."),
            Some("The agent withdrew the request you passed on (its turn was aborted or the dialog timed out); the copy in your chat is closed.".to_owned()),
        ),
        (End::Gone | End::Shutdown, _) => (
            format!("“{title}”'s request is gone: its process ended."),
            Some("The request you passed on is gone: the agent's process ended (hibernated, archived or crashed); the copy in your chat is closed.".to_owned()),
        ),
    }
}

#[cfg(test)]
pub(crate) mod tests;
