//! Messages on their way to an agent. omp acknowledges a prompt before the agent has it: it may
//! still sit in omp's queue when the process ends, or be dropped while omp prepares the turn
//! (compacts the context). So a message accepted for an agent stays in its outbox
//! (`outbox.json`) until it shows up in the session.
//!
//! - Messages go to omp one after another in the order they were accepted ([`Agent::sending`]).
//!   While omp prepares the turn one of them starts, the later ones wait here
//!   ([`Outbox::held`]): omp may drop that one, and they must not overtake it.
//! - The user message of the transcript ([`Outbox::seen`]) takes it out. When omp reports the
//!   prompt as over without one, the session file decides ([`arrived`]); a message that is not
//!   there either is sent once more, and then given up with an error in the chat.
//! - Messages the agent had not read when its process ended go to its next process: at once
//!   after a crash or a restart of the daemon, else (hibernated, stopped by the user) in front of
//!   the next message.
//!
//! Slash commands are not followed beyond omp's acknowledgement, as they leave no user message.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use coocoo_proto::util::{new_id, now_ms, read_json, truncate, write_json_atomic};
use coocoo_proto::{ApiError, ApiResult, FromAgent, ItemKind};
use omp_rpc::{Client, ImageContent, PromptStatus};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::Agents;
use crate::report::Topic;
use crate::state::{Agent, Delivery, Life, PendingPrompt};

/// `ApiError.code` of a call the process did not live to answer.
const GONE: &str = "unavailable";
const FILE: &str = "outbox.json";
/// The first time and once more.
const MAX_TRIES: u32 = 2;
/// Of a message given up, shown in the chat; a longer one is saved in a file, too.
const MAX_SHOWN: usize = 8 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Outgoing {
    pub id: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub images: Option<Vec<ImageContent>>,
    pub delivery: Delivery,
    /// How often it was handed to omp.
    #[serde(default)]
    pub tries: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Sent>,
    /// The agent was stopped or hibernated while the message was on its way: it does not start
    /// the agent by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub stopped: bool,
    /// [`PendingPrompt::watch`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch: Option<String>,
    /// [`PendingPrompt::goes_on`].
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub goes_on: bool,
    /// [`PendingPrompt::topic`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<Topic>,
    /// [`PendingPrompt::reports`].
    #[serde(default, skip_serializing_if = "crate::report::is_zero")]
    pub reports: u32,
    /// [`PendingPrompt::from`].
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<FromAgent>,
    /// Not from the user, and the model refused the agent's latest turn: it stays here until the
    /// agent goes on ([`crate::refusal`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits: bool,
    /// It counts in `State::outstanding`.
    #[serde(skip)]
    pub reserved: bool,
    /// Whoever left it has not noted yet that it is here ([`Agents::leave_message`]): not sent
    /// before that. The next daemon sends it in any case.
    #[serde(skip)]
    parked: bool,
    /// The running process has it.
    #[serde(skip)]
    flight: Option<Flight>,
}

/// What omp got for a message: its text with the notes put in front of it, and when.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Sent {
    pub text: String,
    pub at: i64,
}

#[derive(Debug, Clone)]
struct Flight {
    /// Id of the `prompt` command, which its `prompt_result` repeats.
    request: String,
    /// An aside may still be waiting inside omp when its prompt is over: decided once the
    /// session is settled.
    ended: Option<PromptStatus>,
    /// A user message appeared that is much like this one, so omp may have rewritten it.
    doubtful: bool,
    /// Being taken back by the user.
    withdrawn: bool,
    /// It starts a turn that has not begun.
    opening: bool,
}

/// Oldest first.
#[derive(Debug, Default)]
pub(crate) struct Outbox(Vec<Outgoing>);

/// A message the agent read.
pub(crate) struct Seen {
    /// It is out of the outbox; else omp may have rewritten it, and its prompt's end decides.
    pub sure: bool,
    pub watch: Option<String>,
    pub goes_on: bool,
    pub topic: Option<Topic>,
    pub reports: u32,
    /// Empty unless it is `sure`.
    pub from: Vec<FromAgent>,
}

/// A message the user takes back.
pub(crate) struct Withdrawn {
    pub id: String,
    pub watch: Option<String>,
    /// omp has it: [`Outbox::withdrawn`] follows with its answer. Else it is gone.
    pub with_omp: bool,
    /// It is gone and leaves its slot.
    pub reserved: bool,
}

/// What becomes of a message whose prompt is over although the agent has not read it.
#[derive(Debug, PartialEq)]
enum Fate {
    Again,
    GiveUp(String),
}

impl Outbox {
    /// Add a message that already counts as outstanding; `first`: in front of all others.
    pub fn push(&mut self, prompt: PendingPrompt, first: bool) -> String {
        let id = new_id();
        let PendingPrompt { message, images, delivery, watch, goes_on, topic, reports, from, waits } = prompt;
        let entry = Outgoing { id: id.clone(), message, images, delivery, tries: 0, sent: None, stopped: false, watch, goes_on, topic, reports, from, waits, reserved: !waits, parked: false, flight: None };
        self.0.insert(if first { 0 } else { self.0.len() }, entry);
        id
    }

    /// Add a message under the fixed `id`, held back until [`Outbox::release`]. `false`: it is here
    /// already.
    pub fn leave(&mut self, id: &str, message: String) -> bool {
        if self.has(id) {
            return false;
        }
        let entry = Outgoing {
            id: id.to_owned(),
            message,
            images: None,
            delivery: Delivery::FollowUp,
            tries: 0,
            sent: None,
            stopped: false,
            watch: None,
            goes_on: false,
            topic: None,
            reports: 0,
            from: Vec::new(),
            waits: false,
            reserved: false,
            parked: true,
            flight: None,
        };
        self.0.push(entry);
        true
    }

    /// The message `id` may go out now; its text, unless it was not held back.
    pub fn release(&mut self, id: &str) -> Option<String> {
        let entry = self.get(id).filter(|e| e.parked)?;
        entry.parked = false;
        Some(entry.message.clone())
    }

    pub fn has(&self, id: &str) -> bool {
        self.0.iter().any(|e| e.id == id)
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The message with this [`Outgoing::watch`] is here.
    pub fn holds(&self, watch: &str) -> bool {
        self.0.iter().any(|e| e.watch.as_deref() == Some(watch))
    }

    /// Reports among the messages the agent has not read: what they are for.
    pub fn reports(&self) -> impl Iterator<Item = &Option<Vec<String>>> {
        let unread = self.0.iter().filter(|e| !e.flight.as_ref().is_some_and(|f| f.doubtful));
        unread.filter_map(|e| match &e.topic {
            Some(Topic::Reports(orders)) => Some(orders),
            _ => None,
        })
    }

    fn get(&mut self, id: &str) -> Option<&mut Outgoing> {
        self.0.iter_mut().find(|e| e.id == id)
    }

    pub fn take(&mut self, id: &str) -> Option<Outgoing> {
        let at = self.0.iter().position(|e| e.id == id)?;
        Some(self.0.remove(at))
    }

    pub fn retain(&mut self, keep: impl FnMut(&Outgoing) -> bool) {
        self.0.retain(keep);
    }

    /// A turn is being prepared for one of the messages with omp; the others wait for it.
    fn held(&self) -> bool {
        self.0.iter().any(|e| e.flight.as_ref().is_some_and(|f| f.opening))
    }

    /// omp began a turn, also after a stop.
    pub fn turn_began(&mut self) {
        for entry in &mut self.0 {
            if let Some(flight) = &mut entry.flight {
                flight.opening = false;
                entry.stopped = false;
            }
        }
    }

    /// The next message to hand to omp.
    fn next(&mut self) -> Option<&mut Outgoing> {
        if self.held() {
            return None;
        }
        self.0.iter_mut().find(|e| e.flight.is_none() && !e.parked && !e.waits)
    }

    /// Messages no process has, which must not wait for the next one the agent gets.
    pub fn due(&self) -> bool {
        self.0.iter().any(|e| e.flight.is_none() && !e.stopped && !e.parked && !e.waits)
    }

    /// `id` goes to omp as `text` in the command `request`; `opening`: the agent is in no turn.
    pub fn launch(&mut self, id: &str, text: &str, request: &str, opening: bool) {
        if let Some(entry) = self.get(id) {
            entry.tries += 1;
            entry.stopped = false;
            entry.sent = Some(Sent { text: text.to_owned(), at: now_ms() });
            let opening = opening && !entry.slash();
            entry.flight = Some(Flight { request: request.to_owned(), ended: None, doubtful: false, withdrawn: false, opening });
        }
    }

    /// Messages no process has.
    pub fn unsent(&self) -> bool {
        self.0.iter().any(|e| e.flight.is_none() && !e.parked && !e.waits)
    }

    /// The agent goes on after a refusal.
    pub fn no_wait(&mut self) {
        for entry in &mut self.0 {
            entry.waits = false;
        }
    }

    /// Messages no process has give their slots back; how many.
    pub fn unreserve(&mut self) -> usize {
        self.0.iter_mut().filter(|e| e.flight.is_none()).map(|e| usize::from(std::mem::take(&mut e.reserved))).sum()
    }

    /// The process is gone: nothing is with omp any more.
    pub fn landed(&mut self) {
        for entry in &mut self.0 {
            (entry.flight, entry.reserved) = (None, false);
        }
    }

    /// The agent is being stopped or hibernated.
    fn stop(&mut self) {
        for entry in self.0.iter_mut().filter(|e| !e.waits) {
            entry.stopped = true;
        }
    }

    /// The agent read the user message `text`: which of these that was.
    pub fn seen(&mut self, text: &str) -> Option<Seen> {
        let flying = |e: &Outgoing| e.flight.is_some() && e.sent.as_ref().is_some_and(|sent| same(&sent.text, text));
        if let Some(at) = self.0.iter().position(flying) {
            let Outgoing { watch, goes_on, topic, reports, from, .. } = self.0.remove(at);
            return Some(Seen { sure: true, watch, goes_on, topic, reports, from });
        }
        let like = |e: &&mut Outgoing| e.flight.as_ref().is_some_and(|f| !f.doubtful) && e.sent.as_ref().is_some_and(|sent| alike(&sent.text, text));
        let entry = self.0.iter_mut().find(like)?;
        entry.flight.as_mut()?.doubtful = true;
        Some(Seen { sure: false, watch: entry.watch.clone(), goes_on: entry.goes_on, topic: entry.topic.clone(), reports: 0, from: Vec::new() })
    }

    /// The prompt of command `request` is over: the id of its message if the agent has not read
    /// it and omp will not give it to the agent any more.
    fn over(&mut self, request: Option<&str>, status: PromptStatus, settled: bool) -> Option<String> {
        let entry = self.0.iter_mut().find(|e| e.flight.as_ref().is_some_and(|f| Some(f.request.as_str()) == request))?;
        let flight = entry.flight.as_mut()?;
        if entry.delivery == Delivery::Aside && !settled && !flight.opening {
            flight.ended = Some(status);
            return None;
        }
        Some(entry.id.clone())
    }

    /// Asides whose prompt was over before the session was settled.
    fn left_over(&self) -> Vec<(String, PromptStatus)> {
        self.0.iter().filter_map(|e| Some((e.id.clone(), e.flight.as_ref()?.ended?))).collect()
    }

    /// The user takes back the queued message `text`.
    pub fn withdraw(&mut self, text: &str) -> Option<Withdrawn> {
        let at = self.0.iter().rposition(|e| same(e.text(), text))?;
        let entry = &mut self.0[at];
        let (id, watch, with_omp) = (entry.id.clone(), entry.watch.clone(), entry.flight.is_some());
        let reserved = entry.reserved && !with_omp;
        match &mut entry.flight {
            Some(flight) => flight.withdrawn = true,
            None => drop(self.0.remove(at)),
        }
        Some(Withdrawn { id, watch, with_omp, reserved })
    }

    pub fn withdrawn(&mut self, id: &str, removed: bool) {
        if removed {
            self.take(id);
        } else if let Some(flight) = self.get(id).and_then(|e| e.flight.as_mut()) {
            flight.withdrawn = false;
        }
    }

    /// Texts omp does not have, for the user: steering messages and the others.
    pub fn waiting(&self, live: bool) -> (Vec<String>, Vec<String>) {
        if live && !self.held() {
            // About to go out.
            return Default::default();
        }
        let texts = |steer: bool| self.0.iter().filter(|e| e.flight.is_none() && (e.delivery == Delivery::Steer) == steer).map(|e| e.text().to_owned()).collect();
        (texts(true), texts(false))
    }
}

impl Outgoing {
    fn text(&self) -> &str {
        self.sent.as_ref().map_or(&self.message, |sent| &sent.text)
    }

    fn slash(&self) -> bool {
        self.message.trim_start().starts_with('/')
    }

    fn fate(&self, status: PromptStatus, error: Option<String>) -> Fate {
        if status == PromptStatus::Error {
            return Fate::GiveUp(error.unwrap_or_else(|| "the turn failed before it began".to_owned()));
        }
        if self.stopped {
            return Fate::GiveUp("the agent was stopped before it read it".to_owned());
        }
        if self.tries >= MAX_TRIES {
            return Fate::GiveUp("omp dropped it twice".to_owned());
        }
        Fate::Again
    }
}

/// Splits `text` at omp's placeholders for secret values (`$$SEC1$$`, `$$NAME_AB12:U$$`).
fn around_placeholders(text: &str) -> Vec<&str> {
    let (mut parts, mut start, mut from) = (Vec::new(), 0, 0);
    while let Some(open) = text[from..].find("$$").map(|i| from + i) {
        let name = &text[open + 2..];
        let len = name.find(|c: char| !(c.is_ascii_uppercase() || c.is_ascii_digit() || matches!(c, '_' | ':'))).unwrap_or(name.len());
        if len > 0 && name[len..].starts_with("$$") {
            parts.push(&text[start..open]);
            start = open + 2 + len + 2;
            from = start;
        } else {
            from = open + 1;
        }
    }
    parts.push(&text[start..]);
    parts
}

/// Whether the user message `got` is the prompt `sent`; omp may have masked secrets in it.
fn same(sent: &str, got: &str) -> bool {
    let (sent, got) = (sent.trim(), got.trim());
    if sent == got {
        return true;
    }
    let parts = around_placeholders(got);
    let [first, middle @ .., last] = parts.as_slice() else { return false };
    let Some(mut rest) = sent.strip_prefix(first).and_then(|rest| rest.strip_suffix(last)) else { return false };
    middle.iter().all(|part| match rest.find(part) {
        Some(at) => {
            rest = &rest[at + part.len()..];
            true
        }
        None => false,
    })
}

/// Whether at least half of `sent` is at the beginning and the end of `got`.
fn alike(sent: &str, got: &str) -> bool {
    let (sent, got) = (sent.trim().as_bytes(), got.trim().as_bytes());
    let common = |a: &mut dyn Iterator<Item = (&u8, &u8)>| a.take_while(|(x, y)| x == y).count();
    let head = common(&mut sent.iter().zip(got));
    let tail = common(&mut sent[head..].iter().rev().zip(got[head..].iter().rev()));
    2 * (head + tail) >= sent.len()
}

/// Whether one of the session files has the user message `sent`, from when it was sent or later.
fn arrived(files: &[PathBuf], sent: &Sent) -> bool {
    files.iter().any(|file| {
        let Ok(file) = std::fs::File::open(file) else { return false };
        let mut reader = BufReader::with_capacity(1 << 16, file);
        let mut line = Vec::new();
        loop {
            line.clear();
            match reader.read_until(b'\n', &mut line) {
                Ok(0) | Err(_) => return false,
                Ok(_) => {}
            }
            if is_message(&line, sent) {
                return true;
            }
        }
    })
}

fn is_message(line: &[u8], sent: &Sent) -> bool {
    let role = br#""user""#;
    // The role comes before the content; most lines are long tool results, not worth parsing.
    if !line[..line.len().min(1024)].windows(role.len()).any(|w| w == role) {
        return false;
    }
    let Ok(entry) = serde_json::from_slice::<Value>(line) else { return false };
    let message = &entry["message"];
    if message["role"] != "user" || message["timestamp"].as_i64().is_some_and(|at| at < sent.at) {
        return false;
    }
    match &message["content"] {
        Value::String(text) => same(&sent.text, text),
        Value::Array(parts) => same(&sent.text, &parts.iter().filter_map(|p| p["text"].as_str()).collect::<String>()),
        _ => false,
    }
}

pub(crate) fn load(dir: &Path) -> Outbox {
    match read_json(&dir.join(FILE)) {
        Ok(entries) => Outbox(entries.unwrap_or_default()),
        Err(err) => {
            tracing::warn!(dir = %dir.display(), %err, "unreadable outbox");
            Outbox::default()
        }
    }
}

/// Write `outbox.json` from the current state (blocking).
pub(crate) fn save(agent: &Agent) {
    if let Err(err) = try_save(agent) {
        tracing::warn!(agent = %agent.id, %err, "failed to persist the outbox");
    }
}

pub(crate) fn try_save(agent: &Agent) -> std::io::Result<()> {
    let _guard = agent.outbox_write.lock();
    let entries = {
        let st = agent.state.lock();
        if st.deleted {
            return Ok(());
        }
        st.outbox.0.clone()
    };
    let path = agent.dir.join(FILE);
    if entries.is_empty() {
        std::fs::remove_file(&path).or_else(|err| if err.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(err) })
    } else {
        write_json_atomic(&path, &entries)
    }
}

pub(crate) async fn save_off(agent: &Arc<Agent>) {
    let agent = agent.clone();
    let _ = tokio::task::spawn_blocking(move || save(&agent)).await;
}

impl Agents {
    /// Send a prompt whose `outstanding` slot is reserved (`State::begin_prompt`), starting the
    /// agent's process first when it has none; what waits for the agent goes before it, or after
    /// it with `first`. An error means that this prompt will not reach the agent. The caller
    /// holds `agent.sending`.
    pub(crate) async fn deliver(self: &Arc<Self>, agent: &Arc<Agent>, prompt: PendingPrompt, first: bool) -> ApiResult<()> {
        let waits = prompt.waits;
        let id = {
            let mut st = agent.state.lock();
            st.arriving = None;
            if let Some(Topic::Reports(orders)) = &prompt.topic {
                st.handed(orders);
            }
            st.outbox.push(prompt, first)
        };
        self.changed(agent);
        if waits {
            save_off(agent).await;
            // Unless the agent went on meanwhile.
            self.wake_if_due(agent);
            return Ok(());
        }
        if self.hold_back(agent).await {
            return Ok(());
        }
        let sent = match self.ensure_live(agent).await {
            Ok(client) => self.send_waiting(agent, &client, Some(&id)).await,
            Err(err) => Err(err),
        };
        // What omp took is written down already. The sender is not kept waiting for nothing: the
        // agent may be done before it learns that the message is on its way.
        let unwritten = {
            let mut st = agent.state.lock();
            if sent.is_err() {
                if st.outbox.take(&id).is_some_and(|entry| entry.reserved) {
                    st.cancel_prompt();
                }
                true
            } else {
                st.outbox.get(&id).is_some_and(|entry| entry.tries == 0)
            }
        };
        if unwritten {
            save_off(agent).await;
        }
        self.changed(agent);
        sent
    }

    /// Hand `client` every message no process has yet, oldest first, as far as none is held back.
    /// An error means that omp did not take the message `own`. Refused messages are out of the
    /// outbox; what a process that ended meanwhile did not take stays.
    async fn send_waiting(self: &Arc<Self>, agent: &Arc<Agent>, client: &Arc<Client>, own: Option<&str>) -> ApiResult<()> {
        let mut result = Ok(());
        loop {
            // Here the model is known, also of a new agent.
            if self.hold_back(agent).await {
                return result;
            }
            let entry = {
                let mut st = agent.state.lock();
                if !st.proc.as_ref().is_some_and(|proc| Arc::ptr_eq(&proc.client, client)) {
                    let untaken = own.and_then(|own| st.outbox.get(own)).is_some_and(|e| e.tries == 0);
                    return if untaken { Err(ApiError::new(GONE, "the agent process exited")) } else { result };
                }
                let Some(entry) = st.outbox.next() else { return result };
                let reserved = std::mem::replace(&mut entry.reserved, true);
                let entry = entry.clone();
                if !reserved {
                    st.begin_prompt();
                }
                entry
            };
            if entry.tries > 0 && self.settle_earlier_try(agent, &entry).await {
                continue;
            }
            let prompt = PendingPrompt::new(entry.message.clone(), entry.images.clone(), entry.delivery);
            let sent = self.send_prompt(agent, client.clone(), prompt, Some(&entry)).await;
            match sent {
                Ok(()) if entry.slash() => {
                    {
                        let mut st = agent.state.lock();
                        if let Some(entry) = st.outbox.take(&entry.id) {
                            st.has_read(entry.watch, entry.goes_on, entry.topic, 0);
                        }
                    }
                    save_off(agent).await;
                }
                Ok(()) => {}
                Err(err) => {
                    let gone = err.code == GONE;
                    {
                        let mut st = agent.state.lock();
                        if let Some(entry) = st.outbox.get(&entry.id) {
                            // `send_prompt` gave its slot back.
                            (entry.flight, entry.reserved) = (None, false);
                        }
                    }
                    if gone {
                        // `entry` as it was before this try.
                        let untaken = own.is_some_and(|own| {
                            if own == entry.id { entry.tries == 0 } else { agent.state.lock().outbox.get(own).is_some_and(|e| e.tries == 0) }
                        });
                        return if untaken { Err(err) } else { result };
                    }
                    agent.state.lock().outbox.take(&entry.id);
                    save_off(agent).await;
                    if own == Some(entry.id.as_str()) {
                        result = Err(err);
                    } else {
                        self.give_up_off(agent, entry, err.message).await;
                    }
                }
            }
        }
    }

    /// `entry` was with a process that ended: whether that settles it, as the agent read it then
    /// or as it was sent often enough.
    async fn settle_earlier_try(self: &Arc<Self>, agent: &Arc<Agent>, entry: &Outgoing) -> bool {
        let files = agent.state.lock().session_files();
        let sent = entry.sent.clone();
        let read = tokio::task::spawn_blocking(move || sent.is_some_and(|sent| arrived(&files, &sent))).await.unwrap_or(false);
        if !read && entry.tries < MAX_TRIES {
            return false;
        }
        let resumed = {
            let mut st = agent.state.lock();
            st.outbox.take(&entry.id);
            st.cancel_prompt();
            if read && st.resuming {
                st.has_read(entry.watch.clone(), entry.goes_on, entry.topic.clone(), 0);
            }
            st.resuming
        };
        save_off(agent).await;
        self.changed(agent);
        if read && !resumed && entry.watch.is_some() {
            // Nobody tells the agent to go on with it.
            let (me, agent, watch) = (self.clone(), agent.clone(), entry.watch.clone());
            let told = move || me.report_undone(&agent, watch, "the agent's process ended while it worked on your message".to_owned());
            let _ = tokio::task::spawn_blocking(told).await;
        }
        if !read {
            self.give_up_off(agent, entry.clone(), "the agent's process ended twice before it read it".to_owned()).await;
        }
        true
    }

    async fn give_up_off(self: &Arc<Self>, agent: &Arc<Agent>, entry: Outgoing, why: String) {
        let (me, agent) = (self.clone(), agent.clone());
        let _ = tokio::task::spawn_blocking(move || me.give_up(&agent, &entry, &why)).await;
    }

    /// Say in the chat that `entry` did not reach the agent, and why (blocking).
    fn give_up(&self, agent: &Arc<Agent>, entry: &Outgoing, why: &str) {
        tracing::warn!(agent = %agent.id, why, "message not delivered");
        self.report_undone(agent, entry.watch.clone(), format!("your message did not reach it: {why}"));
        if !entry.stopped {
            let mut st = agent.state.lock();
            st.summary.error.get_or_insert_with(|| format!("a message did not reach the agent: {why}"));
            st.sync();
        }
        let mut text = truncate(&entry.message, MAX_SHOWN);
        if text.len() < entry.message.len() {
            // Nothing the user wrote is lost, also not the end.
            match crate::long_message::keep(agent, &entry.message) {
                Ok(path) => text.push_str(&format!("\n\n[The whole message is in `{}`.]", path.display())),
                Err(err) => {
                    tracing::warn!(agent = %agent.id, %err, "cannot save a message that was not delivered");
                    text.clone_from(&entry.message);
                }
            }
        }
        if let Some(images) = entry.images.as_ref().map(Vec::len).filter(|n| *n > 0) {
            text.push_str(&format!("\n\n[With {images} image(s), which are not kept.]"));
        }
        self.push_item_blocking(agent, ItemKind::Error, format!("Message not delivered: {why}. Send it again if it still matters:\n\n{text}"));
        self.changed(agent);
    }

    /// Start `agent`'s process if it has none, and send what waits for it.
    pub(crate) async fn start_agent(self: &Arc<Self>, agent: &Arc<Agent>) {
        let _turn = agent.sending.lock().await;
        self.start_and_send(agent).await;
    }

    /// [`Self::start_agent`] in the background if messages are due. `crashed`: the last process
    /// just died, which is reported only when nothing is due (any more).
    pub(crate) fn wake_waiting(&self, agent: &Arc<Agent>, crashed: bool) {
        let Some(me) = self.me.upgrade() else { return };
        let agent = agent.clone();
        self.handle().spawn(async move {
            let _turn = agent.sending.lock().await;
            if me.draining.load(Ordering::Acquire) {
                // The next daemon sends it.
                return;
            }
            let (life, due) = {
                let st = agent.state.lock();
                (st.life, st.outbox.due())
            };
            if due && life != Life::Stopped {
                me.start_and_send(&agent).await;
            } else if crashed && life == Life::Crashed {
                me.run_ended(&agent);
                me.report_turn_end(&agent, None);
            }
        });
    }

    /// `agent` is being stopped or hibernated: what it has not read does not start it again.
    pub(crate) async fn hold_outbox(&self, agent: &Arc<Agent>) {
        {
            let mut st = agent.state.lock();
            // What waits for the end of a limit goes out then.
            if st.outbox.is_empty() || st.summary.paused.is_some() {
                return;
            }
            st.outbox.stop();
        }
        save_off(agent).await;
    }

    /// Send what was held back, if anything.
    pub(crate) fn wake_if_due(&self, agent: &Arc<Agent>) {
        if agent.state.lock().outbox.due() {
            self.wake_waiting(agent, false);
        }
    }

    /// The caller holds `agent.sending`.
    pub(crate) async fn start_and_send(self: &Arc<Self>, agent: &Arc<Agent>) {
        if self.hold_back(agent).await {
            return;
        }
        let err = match self.ensure_live(agent).await {
            Ok(client) => {
                let _ = self.send_waiting(agent, &client, None).await;
                return;
            }
            Err(err) => err,
        };
        // The first message of an agent that cannot start: its sender learns that it failed.
        // Messages it had got before wait for a start that succeeds.
        let untried: Vec<Outgoing> = {
            let mut st = agent.state.lock();
            let (untried, waiting) = std::mem::take(&mut st.outbox.0).into_iter().partition(|e| e.tries == 0 && !e.waits);
            st.outbox.0 = waiting;
            untried
        };
        if untried.is_empty() {
            return;
        }
        save_off(agent).await;
        for entry in untried {
            self.give_up_off(agent, entry, err.message.clone()).await;
        }
    }

    /// The prompt of command `request` is over with `status`, or (without a status) the session
    /// is settled. Messages omp dropped are sent again or given up. Called on the agent's event
    /// thread before the state counts the prompt as done; one sent again has a slot reserved, so
    /// the agent does not count as finished in between. Returns whether that is `request`'s own.
    /// What a paused agent has not read waits here for the end of the limit.
    pub(crate) fn prompt_over(&self, agent: &Arc<Agent>, request: Option<&str>, status: Option<PromptStatus>, settled: bool, error: Option<&str>) -> bool {
        let (own, unread, files) = {
            let mut st = agent.state.lock();
            if st.outbox.is_empty() {
                return false;
            }
            let own = status.and_then(|status| Some((st.outbox.over(request, status, settled)?, status)));
            let mut unread = if settled { st.outbox.left_over() } else { Vec::new() };
            if let Some(own) = &own {
                unread.retain(|(id, _)| *id != own.0);
                unread.insert(0, own.clone());
            }
            (own.map(|(id, _)| id), unread, st.session_files())
        };
        if unread.is_empty() {
            return false;
        }
        let mut own_again = false;
        for (id, status) in unread {
            let Some(entry) = agent.state.lock().outbox.get(&id).cloned() else { continue };
            // Without a flight the process ended meanwhile, and the next one gets it.
            let Some(flight) = &entry.flight else { continue };
            if flight.withdrawn {
                agent.state.lock().outbox.take(&id);
                self.report_undone(agent, entry.watch, crate::report::TAKEN_BACK.to_owned());
                continue;
            }
            if flight.doubtful || entry.slash() || entry.sent.as_ref().is_none_or(|sent| arrived(&files, sent)) {
                let mut st = agent.state.lock();
                st.outbox.take(&id);
                if !flight.doubtful {
                    // Else noted when it was seen.
                    st.has_read(entry.watch, entry.goes_on, entry.topic, 0);
                }
                continue;
            }
            {
                let mut st = agent.state.lock();
                if st.summary.paused.is_some() && !entry.stopped {
                    if let Some(entry) = st.outbox.get(&id) {
                        (entry.flight, entry.reserved, entry.tries) = (None, false, entry.tries - 1);
                    }
                    continue;
                }
            }
            match entry.fate(status, error.map(str::to_owned)) {
                Fate::Again => {
                    tracing::warn!(agent = %agent.id, "omp dropped a message; sending it again");
                    let mut st = agent.state.lock();
                    st.begin_prompt();
                    if let Some(entry) = st.outbox.get(&id) {
                        (entry.flight, entry.reserved) = (None, true);
                    }
                    own_again |= own.as_ref() == Some(&id);
                }
                Fate::GiveUp(why) => {
                    agent.state.lock().outbox.take(&id);
                    self.give_up(agent, &entry, &why);
                }
            }
        }
        save(agent);
        self.wake_if_due(agent);
        own_again
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prompt(message: &str, delivery: Delivery) -> PendingPrompt {
        PendingPrompt::new(message.into(), None, delivery)
    }

    /// An outbox whose messages are all with omp, as commands `r0`, `r1`…
    fn flying(messages: &[(&str, Delivery)]) -> Outbox {
        let mut outbox = Outbox::default();
        for (i, (text, delivery)) in messages.iter().enumerate() {
            let id = outbox.push(prompt(text, *delivery), false);
            outbox.launch(&id, text, &format!("r{i}"), false);
        }
        outbox
    }

    #[test]
    fn a_message_leaves_when_the_agent_reads_it() {
        let mut outbox = flying(&[("one two", Delivery::FollowUp), ("same", Delivery::FollowUp), ("same", Delivery::FollowUp)]);
        let mut seen = |text: &str| outbox.seen(text).is_some_and(|seen| seen.sure);
        assert!(seen("same\n"));
        assert!(seen("same") && !seen("same"), "each message counts once");
        assert_eq!(outbox.0.len(), 1);
        assert!(!outbox.0[0].flight.as_ref().unwrap().doubtful);
        assert!(outbox.seen("one  two").is_some_and(|seen| !seen.sure) && outbox.0[0].flight.as_ref().unwrap().doubtful, "rewritten by omp?");
    }

    #[test]
    fn an_aside_is_decided_once_the_session_is_settled() {
        let mut outbox = flying(&[("queued", Delivery::FollowUp), ("aside", Delivery::Aside)]);
        assert!(outbox.over(Some("r0"), PromptStatus::Aborted, false).is_some());
        assert!(outbox.over(Some("r1"), PromptStatus::Completed, false).is_none());
        assert_eq!(outbox.left_over().len(), 1);
        assert!(outbox.over(Some("other"), PromptStatus::Aborted, true).is_none());
        assert!(outbox.over(None, PromptStatus::Aborted, true).is_none());
    }

    #[test]
    fn a_dropped_message_is_sent_once_more_unless_the_user_stopped_it() {
        let mut outbox = flying(&[("m", Delivery::FollowUp)]);
        assert_eq!(outbox.0[0].fate(PromptStatus::Aborted, None), Fate::Again);
        assert_eq!(outbox.0[0].fate(PromptStatus::Error, Some("no key".into())), Fate::GiveUp("no key".into()));
        outbox.landed();
        assert!(outbox.due());
        outbox.stop();
        assert!(!outbox.due(), "waits for the next message");
        assert!(matches!(outbox.0[0].fate(PromptStatus::Aborted, None), Fate::GiveUp(_)));
        let id = outbox.0[0].id.clone();
        outbox.launch(&id, "m", "r9", false);
        assert!(matches!(outbox.0[0].fate(PromptStatus::Completed, None), Fate::GiveUp(_)), "twice is enough");
    }

    #[test]
    fn later_messages_wait_until_the_turn_of_the_first_began() {
        let mut outbox = Outbox::default();
        let first = outbox.push(prompt("one", Delivery::FollowUp), false);
        outbox.push(prompt("two", Delivery::FollowUp), false);
        assert_eq!(outbox.waiting(true), (vec![], vec![]));
        outbox.launch(&first, "one", "r0", true);
        assert!(outbox.next().is_none());
        assert_eq!(outbox.waiting(true), (vec![], vec!["two".to_owned()]), "shown as queued");
        outbox.turn_began();
        assert_eq!(outbox.next().unwrap().message, "two");
        assert!(outbox.withdraw("two").is_some_and(|w| !w.with_omp) && outbox.withdraw("one").is_some_and(|w| w.with_omp));
        assert_eq!(outbox.0.len(), 1);
    }

    #[test]
    fn masked_secrets_do_not_hide_a_message() {
        assert!(same("use sk-1 and pw-2 now", "use $$SEC1$$ and $$DB_A1B2:U$$ now"));
        assert!(same("sk-1", "$$SEC1$$"));
        assert!(!same("use sk-1 and pw-2 now", "use $$SEC1$$ or $$SEC2$$ now"));
        assert!(!same("costs $$5$$", "costs 5"));
        assert!(!same("weiter", "weiter so"));
        assert!(!same("ab", "a$$SEC1$$ab"));
        assert!(same("ä$$ü", "ä$$ü ") && !same("ä$$ü", "ä$$ö"));
    }

    #[test]
    fn the_session_file_tells_a_message_from_an_earlier_equal_one() {
        let file = std::env::temp_dir().join(format!("coocoo-outbox-{}.jsonl", new_id()));
        let line = |at: i64, text: &str| serde_json::json!({ "type": "message", "message": { "role": "user", "content": [{ "type": "text", "text": text }], "timestamp": at } }).to_string();
        std::fs::write(&file, format!("{}\n{}\n", line(10, "weiter"), line(30, "zwei\n„Zeilen“"))).unwrap();
        let files = [file.clone()];
        let has = |text: &str, at| arrived(&files, &Sent { text: text.into(), at });
        assert!(has("weiter", 10) && !has("weiter", 20));
        assert!(has("zwei\n„Zeilen“", 20) && !has("drei", 0));
        assert!(!arrived(&[file.with_extension("gone")], &Sent { text: "weiter".into(), at: 0 }));
        std::fs::remove_file(file).unwrap();
    }
}
