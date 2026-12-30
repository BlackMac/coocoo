//! Dialogs that outlive the daemon. An agent that waits for the user in a dialog waits in a tool
//! call of its process, which ends with the daemon (update, restart, crash). The dialog stays
//! open for the user all the same:
//!
//! - Open dialogs are in `meta.json` ([`crate::state::Meta::dialogs`]). The next daemon shows them
//!   again with the same ids ([`crate::state::State::kept`]), so copies passed on to other chats
//!   ([`crate::relay`]), also on linked hosts, stay valid. The agent counts as waiting, starts no
//!   process and costs nothing meanwhile.
//! - The answer goes to the agent as a message with the question and the answer, which wakes it.
//!   It is in the outbox before the dialog is taken out of `meta.json`, under an id made of the
//!   dialog's: whenever the daemon dies in between, the agent gets it once.
//! - An agent that gets another message before the answer is told that its question is still open
//!   ([`wrap`]), so it does not ask it twice.
//! - Not kept is what only makes sense inside the tool call: permissions (tool and plan approvals)
//!   and Coocoo's own confirmations. Those agents are told that the restart cut them off
//!   ([`crate::restart`]) and ask again.

use std::path::PathBuf;
use std::sync::Arc;

use coocoo_proto::util::truncate;
use coocoo_proto::{ApiError, ApiResult, ItemKind, SecretFormat, UiRequest};
use serde_json::{Map, Value};

use crate::relay::{By, End};
use crate::secret::{FileSpec, SetSpec};
use crate::state::{Agent, State};
use crate::{Agents, outbox, write_meta};

/// Longest form quoted to the agent that asked it, in bytes.
const FORM_BYTES: usize = 4000;

const OPEN: &str = "[Coocoo: the user has not answered yet what you asked before Coocoo restarted (";
const CLOSE: &str = "). It stays open and the answer comes as a message: do not ask it again.]\n\n";

/// Payload key of Coocoo's own dialogs, which an answer after a restart would not reach.
pub(crate) const OWN: &str = "coocoo";

/// Whether `request` can be answered without the process that opened it.
pub(crate) fn keepable(request: &UiRequest) -> bool {
    request.relay.is_none() && !crate::relay::approval(request) && request.payload.get(OWN) != Some(&Value::Bool(true))
}

/// Id of the message that brings the answer to `request_id`.
fn message_id(request_id: &str) -> String {
    format!("answer:{request_id}")
}

/// `message` with what is still open in front ([`strip`] takes it off for the chat).
pub(crate) fn wrap(open: &str, message: &str) -> String {
    format!("{OPEN}{}{CLOSE}{message}", crate::report::title(open))
}

pub(crate) fn strip(text: &str) -> &str {
    text.strip_prefix(OPEN).and_then(|rest| rest.split_once(CLOSE)).map_or(text, |(_, message)| message)
}

/// One line for `request`.
fn short(request: &UiRequest) -> String {
    let text = |key: &str| request.payload.get(key).and_then(Value::as_str);
    let first = match request.method.as_str() {
        "secret" => text("name").map(|name| format!("the secret {name}")),
        "form" => Some("a form".to_owned()),
        "ask" => request.payload.pointer("/questions/0/question").and_then(Value::as_str).map(|q| format!("“{q}”")),
        _ => text("title").map(|title| format!("“{title}”")),
    };
    truncate(&first.unwrap_or_else(|| "a question".to_owned()), 200)
}

/// What `request` asked, for the agent that asked it.
fn question(request: &UiRequest) -> String {
    let text = |key: &str| request.payload.get(key).and_then(Value::as_str);
    match request.method.as_str() {
        "ask" => {
            let questions = request.payload.get("questions").and_then(Value::as_array);
            questions.into_iter().flatten().filter_map(|q| q.get("question").and_then(Value::as_str)).map(|q| format!("- {q}")).collect::<Vec<_>>().join("\n")
        }
        "form" => truncate(text("html").unwrap_or_default(), FORM_BYTES),
        "secret" => format!("the secret {}", text("name").unwrap_or_default()),
        _ => match text("message") {
            Some(message) => format!("{}\n{message}", text("title").unwrap_or_default()),
            None => text("title").unwrap_or_default().to_owned(),
        },
    }
}

/// What `request` asks, for somebody who reads about it elsewhere (Markdown).
pub(crate) fn shown(request: &UiRequest) -> String {
    let text = |key: &str| request.payload.get(key).and_then(Value::as_str);
    let asked = match request.method.as_str() {
        "ask" => {
            let questions = request.payload.get("questions").and_then(Value::as_array);
            questions.into_iter().flatten().filter_map(|q| q.get("question").and_then(Value::as_str)).collect::<Vec<_>>().join("\n\n")
        }
        "form" => crate::board::strip_html(text("html").unwrap_or_default()),
        "secret" => format!("It needs the secret {}.", text("name").unwrap_or_default()),
        _ => [text("title"), text("message")].into_iter().flatten().collect::<Vec<_>>().join("\n\n"),
    };
    truncate(&asked, FORM_BYTES)
}

/// The message that brings an answer. Its first line is known to the usage log as Coocoo's own
/// (`prompts.rs` in `coocoo-insights`).
fn answer_message(request: &UiRequest, answer: &str) -> String {
    format!(
        "[Coocoo: the user's answer to what you asked before Coocoo restarted]\n\n\
         The restart ended the dialog you had open, so the answer comes as this message. You asked:\n\n{}\n\n{answer}\n\n\
         Go on where you left off and do not ask this again. Whatever else ran in that turn was cut off too: check its state first.",
        question(request)
    )
}

impl State {
    /// The daemon goes down with this agent's process, whose open dialogs are `requests`: keep what
    /// outlives it. The rest is returned.
    pub(crate) fn keep_dialogs(&mut self, requests: Vec<UiRequest>) -> Vec<UiRequest> {
        let (kept, rest) = requests.into_iter().partition(keepable);
        self.kept.extend::<Vec<_>>(kept);
        self.sync();
        rest
    }

    /// After a start: a dialog whose answer is on its way already is not open any more.
    pub(crate) fn drop_answered(&mut self) {
        let outbox = &self.outbox;
        self.kept.retain(|r| !outbox.has(&message_id(&r.id)));
        self.sync();
    }

    /// The oldest dialog still open from before a restart, as one line.
    pub(crate) fn still_open(&self) -> Option<String> {
        self.kept.first().map(short)
    }
}

impl Agents {
    /// Whether `request_id` of `agent` is a kept dialog.
    pub(crate) fn is_kept(&self, agent: &Agent, request_id: &str) -> bool {
        agent.state.lock().kept.iter().any(|r| r.id == request_id)
    }

    /// Answer the kept dialog `request_id` of `agent` with `body` (omp's reply without `type`/`id`)
    /// on behalf of `by`; returns the answer as readable text. Blocking (two small files).
    pub(crate) fn answer_kept(&self, agent: &Arc<Agent>, request_id: &str, body: &Map<String, Value>, by: By) -> ApiResult<String> {
        let request = self.take_kept(agent, request_id)?;
        let answer = crate::relay::answer_text(&request, body);
        let (text, end) = if body.get("cancelled") == Some(&Value::Bool(true)) {
            ("The user dismissed it without an answer.".to_owned(), End::Dismissed(by))
        } else {
            let who = match &by {
                By::Agent(id) => format!("{} answered for the user", self.agent_label(id)),
                _ => "The user answered".to_owned(),
            };
            (format!("{who}:\n\n{}", crate::relay::answer_in_full(&request, body)), End::Answered { answer: answer.clone(), by })
        };
        self.settle_kept(agent, request, &text, end)?;
        Ok(answer)
    }

    /// The first answer counts: whoever takes the dialog out of the list gives it.
    fn take_kept(&self, agent: &Agent, request_id: &str) -> ApiResult<UiRequest> {
        agent
            .state
            .lock()
            .resolve_kept(request_id)
            .ok_or_else(|| ApiError::not_found(format_args!("request {request_id} (answered or withdrawn)")))
    }

    /// `request` was taken out of the kept ones: hand `agent` the `answer` and close it as `end`.
    fn settle_kept(&self, agent: &Arc<Agent>, request: UiRequest, answer: &str, end: End) -> ApiResult<()> {
        let message = answer_message(&request, answer);
        let id = message_id(&request.id);
        if let Err(err) = self.leave_message(agent, &id, message) {
            let mut st = agent.state.lock();
            st.kept.insert(0, request);
            st.sync();
            return Err(err);
        }
        // Only now, as the answer is on disk.
        write_meta(agent);
        self.emit_resolved(&agent.id, &request.id);
        self.request_closed(agent, &request, end);
        self.send_left(agent, &id);
        Ok(())
    }

    /// `secrets.provide` for a kept request: save the value, tell the agent only that it is there.
    pub(crate) async fn provide_kept(self: &Arc<Self>, agent: &Arc<Agent>, request_id: &str, value: String, by: By) -> ApiResult<Value> {
        let request = self.take_kept(agent, request_id)?;
        let summary = agent.summary();
        let text = |pointer: &str| request.payload.pointer(pointer).and_then(Value::as_str).map(str::to_owned);
        let name = text("/name").unwrap_or_default();
        let file = text("/file/path").map(|rel| {
            let format = request.payload.pointer("/file/format").and_then(|f| serde_json::from_value::<SecretFormat>(f.clone()).ok()).unwrap_or(SecretFormat::Dotenv);
            (PathBuf::from(&summary.cwd), FileSpec { rel, format })
        });
        let saved = match &summary.project_id {
            None => Err(ApiError::conflict("the agent left its project")),
            Some(project_id) => {
                let spec = SetSpec {
                    project_id: project_id.clone(),
                    name: name.clone(),
                    value: Some(value),
                    file,
                    by: Some(coocoo_proto::AgentRef { id: summary.id.clone(), title: summary.title.clone(), host_id: None }),
                };
                let me = self.clone();
                tokio::task::spawn_blocking(move || me.save_secret(spec)).await.map_err(ApiError::internal).and_then(|saved| saved)
            }
        };
        if let Err(err) = saved {
            // Still open: the user may try again.
            let mut st = agent.state.lock();
            st.kept.insert(0, request);
            st.sync();
            return Err(err);
        }
        let started = agent.state.lock().is_live();
        if started {
            // Its process began without the value.
            agent.state.lock().secret_restart.push(name.clone());
        }
        let answer = if started {
            format!("The user saved {name}. Your process started before that: end your turn with a one-line note, and Coocoo restarts your session and tells you when to go on. Never print, echo or re-encode its value.")
        } else {
            format!("The user saved {name}: use ${name} (or the file you asked for). Never print, echo or re-encode its value.")
        };
        let (me, agent) = (self.clone(), agent.clone());
        let settled = move || me.settle_kept(&agent, request, &answer, End::Answered { answer: "saved".to_owned(), by });
        tokio::task::spawn_blocking(settled).await.map_err(ApiError::internal)??;
        Ok(Value::Object(Map::new()))
    }

    // ─── messages that must arrive exactly once ───────────────────────────────────────────

    /// Put `message` for `agent` into its outbox under the fixed `id`, on disk, and hold it back
    /// until [`Agents::send_left`], so the caller can note first that it is there. If the daemon
    /// dies before, the next one sends it. Nothing happens when it is there already. Blocking.
    pub(crate) fn leave_message(&self, agent: &Agent, id: &str, message: String) -> ApiResult<()> {
        {
            let mut st = agent.state.lock();
            if st.deleted || st.life == crate::state::Life::Stopped {
                return Err(ApiError::conflict("the agent is archived"));
            }
            if !st.outbox.leave(id, message) {
                return Ok(());
            }
        }
        outbox::try_save(agent).map_err(|err| {
            agent.state.lock().outbox.take(id);
            ApiError::internal(format!("cannot store the message for the agent: {err}"))
        })
    }

    /// Bring a message its caller has stored to agent `to`, or, when that was archived in between,
    /// to `stand_in`: it is left there, `noted` writes down who has it (`None`: nobody), and then it
    /// goes out. If the daemon dies on the way, the caller does this again and it still arrives
    /// once. Blocking.
    pub(crate) fn hand_message(
        &self,
        id: &str,
        to: &str,
        stand_in: impl FnOnce() -> Option<Arc<Agent>>,
        message: impl Fn(&Agent) -> String,
        noted: impl FnOnce(Option<&Arc<Agent>>) -> ApiResult<()>,
    ) -> ApiResult<()> {
        let leave = |agent: Arc<Agent>| self.leave_message(&agent, id, message(&agent)).map(|()| agent);
        let left = self.get(to).and_then(leave).or_else(|err| stand_in().filter(|a| a.id != to).map_or(Err(err), leave));
        if let Err(err) = noted(left.as_ref().ok()) {
            // The next start does it again; the message is not sent twice, as it has its id.
            tracing::warn!(message = %id, %err, "could not note that a message was handed over");
        }
        self.send_left(&left?, id);
        Ok(())
    }

    /// Send what [`Agents::leave_message`] left under `id`: after the agent's turn, or it is woken.
    pub(crate) fn send_left(&self, agent: &Arc<Agent>, id: &str) {
        let message = {
            let mut st = agent.state.lock();
            // Going on in a fresh session settles it, as with any message.
            if st.cut.take().is_some() {
                st.cut_images = None;
                st.summary.fresh_undo = None;
            }
            st.outbox.release(id)
        };
        let Some(message) = message else { return };
        self.record_own_prompt(&agent.id, &message);
        if self.rounds.lock().remove(&agent.id) && self.is_improver(&agent.id) {
            self.improver_round(true);
        }
        self.changed(agent);
        self.wake_waiting(agent, false);
    }

    /// Drop what `agent` still asked from before a restart, as it goes (archived, deleted).
    pub(crate) fn drop_kept(&self, agent: &Agent) {
        let kept = {
            let mut st = agent.state.lock();
            let kept = std::mem::take(&mut st.kept);
            st.sync();
            kept
        };
        self.requests_dropped(agent, &kept);
    }

    /// Say in the chat of every agent whose dialog outlived the daemon why it still waits.
    pub(crate) fn note_kept(&self) {
        let waiting: Vec<Arc<Agent>> = self.agents.read().values().filter(|a| !a.state.lock().kept.is_empty()).cloned().collect();
        for agent in waiting {
            let Some(me) = self.me.upgrade() else { return };
            self.handle().spawn(async move {
                let text = "Coocoo restarted. The question above is still open: the agent goes on when you answer it.";
                // Once per restart is enough, also when nothing happened in between.
                let told = agent.timeline.lock().tail().last().is_some_and(|item| item.text.as_deref() == Some(text));
                if !told {
                    me.push_item(&agent, ItemKind::Notice, text.to_owned()).await;
                }
            });
        }
    }
}

#[cfg(test)]
mod tests;
