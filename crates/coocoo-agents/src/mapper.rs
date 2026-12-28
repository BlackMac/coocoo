//! Translates omp RPC notifications into timeline items and agent state effects.
//!
//! Pure with respect to I/O: every output goes through a [`Sink`], so the mapping is unit
//! tested with recorded frames. Streaming text deltas are coalesced into at most one
//! `agent.delta` per [`DELTA_WINDOW`]; subagent progress into one unpersisted tool item update
//! per [`PROGRESS_WINDOW`].

use std::collections::HashMap;
use std::time::{Duration, Instant};

use coocoo_proto::util::{now_ms, truncate};
use coocoo_proto::{ItemKind, SlashCommand, SlashSubcommand, Subagent, TimelineImage, TimelineItem, ToolCall, ToolStatus, ToolWait, WaitKind};
use omp_rpc::{
    AgentMessage, AssistantContent, AssistantMessage, AssistantMessageEvent, AvailableSlashCommand, ExtensionUiRequest, ImageContent, MessageContent, NotifyType,
    PromptStatus, RpcAgentEvent, RpcNotification, StopReason, SubagentLifecyclePayload, SubagentLifecycleStatus,
    SubagentProgressPayload, UserContent,
};
use serde_json::{Map, Value};

use crate::timeline::has_running;
use crate::wait::{WAIT, WaitTracker, wait_reason};

/// Coalescing window for streaming text.
pub(crate) const DELTA_WINDOW: Duration = Duration::from_millis(50);
/// Subagents report progress on every tool step; clients see at most one update per window.
pub(crate) const PROGRESS_WINDOW: Duration = Duration::from_secs(1);
pub(crate) const MAX_ARGS: usize = 4 * 1024;
pub(crate) const MAX_OUTPUT: usize = 8 * 1024;
const MAX_ACTIVITY: usize = 160;
/// Of a provider's words on a refusal.
const MAX_EXPLANATION: usize = 600;
const SERVICES_ENDED: &str = "launch-completion";
/// omp's messages that make an agent go on after its answer: what it left running is done.
const WAKES: [&str; 4] = ["async-result", "async-notify", SERVICES_ENDED, "irc:incoming"];
/// Finished tool calls kept for subagent frames that arrive after the call returned.
const RECENT_TOOLS: usize = 16;

/// omp's catalog in Coocoo's wire shape.
pub(crate) fn slash_commands(commands: Vec<AvailableSlashCommand>) -> Vec<SlashCommand> {
    let commands = commands
        .into_iter()
        .map(|c| SlashCommand {
            name: c.name,
            source: c.source.as_str().to_owned(),
            aliases: c.aliases.unwrap_or_default(),
            description: c.description.filter(|d| !d.trim().is_empty()),
            hint: c.input.and_then(|i| i.hint).filter(|h| !h.trim().is_empty()),
            subcommands: c
                .subcommands
                .unwrap_or_default()
                .into_iter()
                .map(|s| SlashSubcommand { name: s.name, description: s.description, usage: s.usage })
                .collect(),
        })
        .collect();
    crate::slash::filter(commands)
}

/// Text without ANSI escape sequences (omp formats command output for a terminal).
fn strip_ansi(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
            continue;
        }
        match chars.next() {
            // CSI: parameters and intermediates, then one final byte in @..~.
            Some('[') => {
                for c in chars.by_ref() {
                    if ('@'..='~').contains(&c) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ST (ESC \).
            Some(']') => {
                while let Some(c) = chars.next() {
                    if c == '\u{7}' || (c == '\u{1b}' && chars.next_if_eq(&'\\').is_some()) {
                        break;
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// A state change derived from an omp frame.
#[derive(Debug, Clone)]
pub(crate) enum Effect {
    /// Store a user message or tool result image as `images/<name>`; the `Upsert` of its item
    /// follows.
    SaveImage { name: String, bytes: Vec<u8> },
    /// Insert or replace a timeline item (persisted + `agent.timeline`).
    Upsert(TimelineItem),
    /// Replace a tool item's live subagent progress (`agent.timeline`, memory only; the next
    /// `Upsert` of the item persists the state at that point).
    Progress(TimelineItem),
    /// Streaming text for a partial item (`agent.delta`, memory only).
    Delta { item_id: String, text: String },
    /// A run started (`agent_start`).
    AgentStart,
    /// One prompt completed (`prompt_result`).
    PromptResult { request: Option<String>, status: PromptStatus, settled: bool, error: Option<String> },
    /// The agent read a user message, here as omp has it.
    Read(String),
    /// Nothing can wake the session any more (`session_settled`).
    Settled,
    /// A dialog the user has to answer.
    Request { id: String, method: String, payload: Value },
    /// A dialog was cancelled by omp.
    Resolve { id: String },
    SubagentStarted(String),
    SubagentEnded(String),
    Queue { steering: Vec<String>, follow_up: Vec<String>, live_steered: usize },
    Thinking(String),
    /// Full visible text of the latest assistant message.
    Output(String),
    /// Whether the agent has given its answer: how its latest message ended one, and the error.
    /// `None`: it works on.
    Answer(Option<(PromptStatus, Option<String>)>),
    /// Session state changed in a way only `get_state` reports (todos, model).
    Refresh,
    TodosCleared,
    /// omp's slash-command catalog (`available_commands_update`).
    Commands(Vec<SlashCommand>),
    /// `/rename` changed the session title (`session_info_update`).
    Title(String),
    /// A tool call started (counted per turn for the usage log).
    ToolStarted,
    /// omp retries a failed model request (`attempt` counts from 1).
    RetryStart { attempt: i64 },
    /// The retries ended: the request went through (`ok`) or they were exhausted.
    RetryEnd { ok: bool, error: Option<String> },
    /// The model answered a request.
    Responded,
    /// An automatic compaction ended (`ok` = it neither failed nor was aborted).
    Compaction { ok: bool },
    /// The model refused to answer; the `Answer` that follows has the error.
    Refused(Refused),
    /// omp switched to its fallback model; the `Refresh` that follows picks the model up.
    ModelFallback,
}

/// A refusal of the model's safety filter, as omp reports it.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Refused {
    pub category: Option<String>,
    pub explanation: Option<String>,
    /// It came before any text or tool call.
    pub clean: bool,
}

/// The refusal in a failed `message`: omp's `stopDetails`, or the words it has for providers
/// without them.
fn refused(message: &AssistantMessage) -> Option<Refused> {
    if message.stop_reason != Some(StopReason::Error) {
        return None;
    }
    let text = |key: &str| message.extra.get("stopDetails")?.get(key)?.as_str().map(str::trim).filter(|s| !s.is_empty()).map(|s| truncate(s, MAX_EXPLANATION));
    let words = message.error_message.as_deref().unwrap_or_default();
    let known = matches!(text("type").as_deref(), Some("refusal" | "sensitive")) || words.contains("Content flagged by safety filters") || words.ends_with("finish_reason: content_filter");
    known.then(|| Refused { category: text("category"), explanation: text("explanation"), clean: true })
}

/// Tests compare effects structurally; `TimelineItem` itself has no `PartialEq`.
#[cfg(test)]
impl PartialEq for Effect {
    fn eq(&self, other: &Self) -> bool {
        format!("{self:?}") == format!("{other:?}")
    }
}

/// Receives the mapper's output.
pub(crate) trait Sink {
    /// Next timeline `seq` for this agent.
    fn seq(&mut self) -> u64;
    fn effect(&mut self, effect: Effect);
}

struct Block {
    item: TimelineItem,
    /// The item was upserted at least once (it is created on its first non-empty text).
    emitted: bool,
    /// The block ended (`text_end`/`thinking_end`); `message_end` only re-sends changed text.
    done: bool,
}

struct RunningTool {
    item: TimelineItem,
    started: Instant,
}

#[derive(Default)]
pub(crate) struct Mapper {
    /// Streaming assistant/thinking blocks by `(messageId, contentIndex)`.
    blocks: HashMap<(String, i64), Block>,
    tools: HashMap<String, RunningTool>,
    /// Recently finished tool calls, oldest first: async `task` calls return before their
    /// subagents report, and detached subagents outlive the call. Calls with running subagents
    /// are never evicted.
    finished: Vec<(String, TimelineItem)>,
    pending_delta: Option<(String, String)>,
    delta_since: Option<Instant>,
    /// Tool calls with subagent progress not yet sent, and when the first of it arrived.
    progress_dirty: Vec<String>,
    progress_since: Option<Instant>,
    compaction: Option<TimelineItem>,
    retry: Option<TimelineItem>,
    /// An error item was already shown for the current run.
    error_shown: bool,
    /// The run's latest message was refused: [`crate::refusal`] says so once the turn is over.
    refused: bool,
    /// What `wait` calls wait for.
    waits: WaitTracker,
}

fn new_item(sink: &mut dyn Sink, kind: ItemKind, text: Option<String>, partial: bool) -> TimelineItem {
    let seq = sink.seq();
    TimelineItem { seq, id: seq.to_string(), ts: now_ms(), kind, text, tool: None, partial, images: Vec::new(), from: Vec::new(), quiet: None }
}

/// Attach decoded images to `item` as `<seq>-<index>.<ext>` and have them stored.
fn attach_images(sink: &mut dyn Sink, item: &mut TimelineItem, images: Vec<DecodedImage>) {
    for (index, (mime, ext, bytes)) in images.into_iter().enumerate() {
        let name = format!("{}-{index}.{ext}", item.seq);
        let (width, height) = crate::image::dimensions(&bytes).unzip();
        item.images.push(TimelineImage { name: name.clone(), mime, size: bytes.len() as u64, width, height, subagent: None, tool_call: None, title: None });
        sink.effect(Effect::SaveImage { name, bytes });
    }
}

fn notice(sink: &mut dyn Sink, kind: ItemKind, text: String) {
    let item = new_item(sink, kind, Some(text), false);
    sink.effect(Effect::Upsert(item));
}

/// omp notices/notifications: `info` is transient status chatter (e.g. tool mounts at startup)
/// and stays out of the timeline; warnings become notices, errors error items.
fn leveled_notice(sink: &mut dyn Sink, level: NotifyType, text: String) {
    match level {
        NotifyType::Info => tracing::debug!(message = %text, "omp info notice"),
        NotifyType::Warning => notice(sink, ItemKind::Notice, text),
        NotifyType::Error => notice(sink, ItemKind::Error, text),
    }
}

impl Mapper {
    pub fn new() -> Self {
        Self::default()
    }

    /// When buffered streaming text or subagent progress must be flushed.
    pub fn deadline(&self) -> Option<Instant> {
        let delta = self.delta_since.map(|since| since + DELTA_WINDOW);
        let progress = self.progress_since.map(|since| since + PROGRESS_WINDOW);
        match (delta, progress) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Emit buffered streaming text, and subagent progress once its window has passed.
    pub fn flush(&mut self, sink: &mut dyn Sink) {
        self.delta_since = None;
        if let Some((item_id, text)) = self.pending_delta.take()
            && !text.is_empty()
        {
            sink.effect(Effect::Delta { item_id, text });
        }
        if self.progress_since.is_some_and(|since| since.elapsed() >= PROGRESS_WINDOW) {
            self.progress_since = None;
            for call in std::mem::take(&mut self.progress_dirty) {
                if let Some(item) = self.owner(&call) {
                    sink.effect(Effect::Progress(item.clone()));
                }
            }
        }
    }

    /// The process is gone: finish every streaming item.
    pub fn finish(&mut self, sink: &mut dyn Sink) {
        self.flush(sink);
        let mut blocks: Vec<Block> = self.blocks.drain().map(|(_, b)| b).filter(|b| b.emitted && !b.done).collect();
        blocks.sort_by_key(|b| b.item.seq);
        for mut block in blocks {
            block.item.partial = false;
            sink.effect(Effect::Upsert(block.item));
        }
        let mut tools: Vec<RunningTool> = self.tools.drain().map(|(_, t)| t).collect();
        tools.sort_by_key(|t| t.item.seq);
        for mut tool in tools {
            crate::timeline::settle(&mut tool.item);
            sink.effect(Effect::Upsert(tool.item));
        }
        let finished = std::mem::take(&mut self.finished);
        for (_, mut item) in finished {
            if has_running(&item) {
                crate::timeline::settle(&mut item);
                sink.effect(Effect::Upsert(item));
            }
        }
        self.progress_dirty.clear();
        self.progress_since = None;
        for mut item in [self.compaction.take(), self.retry.take()].into_iter().flatten() {
            item.partial = false;
            sink.effect(Effect::Upsert(item));
        }
    }

    pub fn handle(&mut self, notification: RpcNotification, sink: &mut dyn Sink) {
        match notification {
            RpcNotification::RpcAgentEvent(event) => self.agent_event(event, sink),
            RpcNotification::PromptResult(result) => {
                self.flush(sink);
                let error = result.error.map(|e| e.message);
                match result.status {
                    PromptStatus::Error if !self.error_shown && !self.refused => {
                        let text = error.clone().unwrap_or_else(|| "The turn failed".to_owned());
                        if pauses(&text) {
                            notice(sink, ItemKind::Notice, crate::provider_error::read(&text, now_ms()).message);
                        } else {
                            notice(sink, ItemKind::Error, text);
                        }
                        self.error_shown = true;
                    }
                    PromptStatus::Aborted => notice(sink, ItemKind::Notice, "Aborted".to_owned()),
                    _ => {}
                }
                sink.effect(Effect::PromptResult { request: result.id, status: result.status, settled: result.session_settled, error });
            }
            RpcNotification::SessionSettled(_) => {
                self.flush(sink);
                sink.effect(Effect::Settled);
            }
            RpcNotification::ExtensionUiRequest(request) => self.ui_request(request, sink),
            RpcNotification::ExtensionError(err) => notice(
                sink,
                ItemKind::Error,
                format!("Extension error ({}) in {}: {}", err.event, err.extension_path, err.error),
            ),
            RpcNotification::SubagentLifecycle(event) => {
                let id = event.payload.id.clone();
                sink.effect(match event.payload.status {
                    SubagentLifecycleStatus::Started => Effect::SubagentStarted(id),
                    _ => Effect::SubagentEnded(id),
                });
                self.subagent_lifecycle(event.payload, sink);
            }
            RpcNotification::SubagentProgress(event) => self.subagent_progress(event.payload),
            RpcNotification::AvailableCommandsUpdate(update) => sink.effect(Effect::Commands(slash_commands(update.commands))),
            RpcNotification::CommandOutput(out) => {
                self.flush(sink);
                let text = strip_ansi(&out.text);
                if !text.trim().is_empty() {
                    notice(sink, ItemKind::Command, truncate(text.trim_end(), MAX_OUTPUT));
                }
            }
            // `/switch`, `/effort`… changed the model or thinking level.
            RpcNotification::ConfigUpdate(_) => sink.effect(Effect::Refresh),
            RpcNotification::SessionInfoUpdate(info) => {
                if let Some(title) = info.title.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()) {
                    sink.effect(Effect::Title(title));
                }
            }
            RpcNotification::RpcFrameError(err) => {
                tracing::warn!(error = %err.error, original = ?err.original_type, "omp dropped an oversized frame");
            }
            _ => {}
        }
    }

    /// The tool item a subagent belongs to: a running tool call, or a recently finished one.
    fn owner(&mut self, call_id: &str) -> Option<&mut TimelineItem> {
        match self.tools.get_mut(call_id) {
            Some(tool) => Some(&mut tool.item),
            None => self.finished.iter_mut().rev().find(|(id, _)| id == call_id).map(|(_, item)| item),
        }
    }

    /// Started/finished subagents change the tool item persistently.
    fn subagent_lifecycle(&mut self, p: SubagentLifecyclePayload, sink: &mut dyn Sink) {
        let Some(call) = p.parent_tool_call_id else { return };
        let Some(item) = self.owner(&call) else { return };
        let Some(tool) = item.tool.as_mut() else { return };
        let done = p.status != SubagentLifecycleStatus::Started;
        let status = if done { p.status.as_str() } else { "running" }.to_owned();
        let sub = match tool.subagents.iter().position(|s| s.id == p.id) {
            Some(i) => &mut tool.subagents[i],
            None => {
                tool.subagents.push(new_subagent(p.id, p.agent, now_ms()));
                tool.subagents.last_mut().expect("pushed")
            }
        };
        sub.status = status;
        if p.description.is_some() {
            sub.description = p.description;
        }
        if p.session_file.is_some() {
            sub.session_file = p.session_file;
        }
        if done {
            sub.ended_at = Some(now_ms());
            sub.activity = None;
        }
        let item = item.clone();
        self.progress_dirty.retain(|c| *c != call);
        sink.effect(Effect::Upsert(item));
    }

    /// Progress (current tool, counts, cost) only updates memory; [`Self::flush`] sends it.
    fn subagent_progress(&mut self, p: SubagentProgressPayload) {
        let Some(call) = p.parent_tool_call_id else { return };
        let progress = &p.progress;
        let Some(id) = progress.get("id").and_then(Value::as_str) else { return };
        let Some(item) = self.owner(&call) else { return };
        let Some(tool) = item.tool.as_mut() else { return };
        let sub = match tool.subagents.iter().position(|s| s.id == id) {
            Some(i) => &mut tool.subagents[i],
            None => {
                tool.subagents.push(new_subagent(id.to_owned(), p.agent, now_ms()));
                tool.subagents.last_mut().expect("pushed")
            }
        };
        if sub.status != "running" {
            return;
        }
        if sub.description.is_none() {
            sub.description = progress.get("description").and_then(Value::as_str).map(str::to_owned);
        }
        if sub.session_file.is_none() {
            sub.session_file = p.session_file;
        }
        let doing = activity(progress);
        sub.activity.clone_from(&doing);
        sub.tool_count = progress.get("toolCount").and_then(Value::as_u64).map(|n| n as u32);
        sub.cost_usd = progress.get("cost").and_then(Value::as_f64);
        sub.model = progress.get("resolvedModelIdentity").or_else(|| progress.get("resolvedModel")).and_then(Value::as_str).map(str::to_owned);
        if !self.progress_dirty.contains(&call) {
            self.progress_dirty.push(call);
        }
        // The same sign of life on a call that waits for it.
        for (call, tool) in &mut self.tools {
            let targets = tool.item.tool.as_mut().and_then(|t| t.wait.as_mut()).map(|w| &mut w.targets);
            for target in targets.into_iter().flatten().filter(|t| t.kind == WaitKind::Subagent && t.id == id) {
                target.activity.clone_from(&doing);
                target.last_output_at = Some(now_ms());
                if !self.progress_dirty.contains(call) {
                    self.progress_dirty.push(call.clone());
                }
            }
        }
        self.progress_since.get_or_insert_with(Instant::now);
    }

    /// An update of a running `wait`: other jobs are stored and sent at once, their output
    /// times at the pace of progress.
    fn wait_update(&mut self, call: &str, result: &Value, sink: &mut dyn Sink) {
        let Some(item) = self.tools.get_mut(call).map(|t| &mut t.item) else { return };
        let ts = item.ts;
        let Some(wait) = item.tool.as_mut().and_then(|t| t.wait.as_mut()) else { return };
        let ids = |wait: &ToolWait| wait.targets.iter().map(|t| (t.kind, t.id.clone())).collect::<Vec<_>>();
        let (before, since) = (ids(wait), wait.since);
        self.waits.updated(wait, result, ts);
        if ids(wait) != before || wait.since != since {
            sink.effect(Effect::Upsert(item.clone()));
        } else {
            if !self.progress_dirty.iter().any(|c| c == call) {
                self.progress_dirty.push(call.to_owned());
            }
            self.progress_since.get_or_insert_with(Instant::now);
        }
    }

    fn ui_request(&mut self, request: ExtensionUiRequest, sink: &mut dyn Sink) {
        let (id, method) = match &request {
            ExtensionUiRequest::Select(r) => (r.id.clone(), "select"),
            ExtensionUiRequest::Confirm(r) => (r.id.clone(), "confirm"),
            ExtensionUiRequest::Input(r) => (r.id.clone(), "input"),
            ExtensionUiRequest::Editor(r) => (r.id.clone(), "editor"),
            ExtensionUiRequest::Ask(r) => (r.id.clone(), "ask"),
            ExtensionUiRequest::Form(r) => (r.id.clone(), "form"),
            ExtensionUiRequest::Cancel(r) => {
                sink.effect(Effect::Resolve { id: r.target_id.clone() });
                return;
            }
            ExtensionUiRequest::Notify(r) => {
                leveled_notice(sink, r.notify_type.unwrap_or(NotifyType::Info), r.message.clone());
                return;
            }
            ExtensionUiRequest::OpenUrl(r) => {
                let mut text = format!("Open {}", r.launch_url.as_deref().unwrap_or(&r.url));
                if let Some(instructions) = &r.instructions {
                    text.push_str(" — ");
                    text.push_str(instructions);
                }
                notice(sink, ItemKind::Notice, text);
                return;
            }
            // Terminal presentation surfaces (status line, widgets, title, editor text).
            ExtensionUiRequest::SetStatus(_)
            | ExtensionUiRequest::SetWidget(_)
            | ExtensionUiRequest::SetTitle(_)
            | ExtensionUiRequest::SetEditorText(_) => return,
        };
        let payload = serde_json::to_value(&request).unwrap_or(Value::Null);
        sink.effect(Effect::Request { id, method: method.to_owned(), payload });
    }

    fn agent_event(&mut self, event: RpcAgentEvent, sink: &mut dyn Sink) {
        match event {
            RpcAgentEvent::AgentStart(_) => {
                (self.error_shown, self.refused) = (false, false);
                // Finished blocks of earlier runs whose message_end never arrived.
                self.blocks.retain(|_, b| !b.done);
                self.waits.run_started();
                sink.effect(Effect::AgentStart);
            }
            RpcAgentEvent::MessageUpdate(update) => {
                let message_id = update.message_id.unwrap_or_default();
                match update.assistant_message_event {
                    AssistantMessageEvent::TextDelta(e) => {
                        self.delta(sink, &message_id, e.content_index.unwrap_or(0), ItemKind::Assistant, e.delta.as_deref())
                    }
                    AssistantMessageEvent::TextEnd(e) => {
                        self.end_block(sink, &message_id, e.content_index.unwrap_or(0), ItemKind::Assistant, e.content)
                    }
                    AssistantMessageEvent::ThinkingDelta(e) => {
                        self.delta(sink, &message_id, e.content_index.unwrap_or(0), ItemKind::Thinking, e.delta.as_deref())
                    }
                    AssistantMessageEvent::ThinkingEnd(e) => {
                        self.end_block(sink, &message_id, e.content_index.unwrap_or(0), ItemKind::Thinking, e.content)
                    }
                    _ => {}
                }
            }
            RpcAgentEvent::MessageEnd(end) => self.message_end(sink, end.message_id.unwrap_or_default(), end.message),
            RpcAgentEvent::ToolExecutionStart(start) => {
                self.flush(sink);
                let intent = start.intent.or_else(|| {
                    start.args.as_ref().and_then(|a| a.get("i")).and_then(Value::as_str).map(str::to_owned)
                });
                let args = start.args.as_ref().map_or_else(String::new, |a| truncate(&a.to_string(), MAX_ARGS));
                let mut item = new_item(sink, ItemKind::Tool, None, true);
                let mut wait = self.waits.started(&start.tool_name, start.args.as_ref(), item.ts);
                if let Some(wait) = &mut wait {
                    wait.reason = wait_reason(start.args.as_ref(), intent.as_deref());
                }
                item.tool = Some(ToolCall {
                    name: start.tool_name,
                    intent,
                    args,
                    status: ToolStatus::Running,
                    output: None,
                    duration_ms: None,
                    subagents: Vec::new(),
                    wait,
                });
                sink.effect(Effect::Upsert(item.clone()));
                sink.effect(Effect::ToolStarted);
                self.tools.insert(start.tool_call_id, RunningTool { item, started: Instant::now() });
            }
            RpcAgentEvent::ToolExecutionUpdate(update) => {
                if update.tool_name == WAIT
                    && let Some(result) = &update.partial_result
                {
                    self.wait_update(&update.tool_call_id, result, sink);
                }
            }
            RpcAgentEvent::ToolExecutionEnd(end) => {
                self.flush(sink);
                let (mut item, duration) = match self.tools.remove(&end.tool_call_id) {
                    Some(tool) => (tool.item, Some(tool.started.elapsed().as_millis() as u64)),
                    None => {
                        let mut item = new_item(sink, ItemKind::Tool, None, false);
                        item.tool = Some(ToolCall {
                            name: end.tool_name.clone(),
                            intent: None,
                            args: String::new(),
                            status: ToolStatus::Running,
                            output: None,
                            duration_ms: None,
                            subagents: Vec::new(),
                            wait: None,
                        });
                        (item, None)
                    }
                };
                item.partial = false;
                if let Some(tool) = &mut item.tool {
                    tool.status = if end.is_error == Some(true) { ToolStatus::Error } else { ToolStatus::Ok };
                    tool.output = end.result.as_ref().map(|r| truncate(&tool_output(r), MAX_OUTPUT));
                    tool.duration_ms = duration;
                    if let Some(result) = &end.result {
                        self.waits.note_result(&tool.name, &tool.args, tool.intent.as_deref(), result, item.ts);
                    }
                    if let Some(wait) = &mut tool.wait {
                        self.waits.ended(wait, end.result.as_ref(), item.ts, now_ms());
                    }
                }
                self.progress_dirty.retain(|c| *c != end.tool_call_id);
                // Screenshots and viewed images, as the agent got them (Images panel).
                if let Some(result) = &end.result {
                    attach_images(sink, &mut item, tool_images(result));
                }
                self.finished.push((end.tool_call_id.clone(), item.clone()));
                if self.finished.len() > RECENT_TOOLS
                    && let Some(oldest) = self.finished.iter().position(|(_, item)| !has_running(item))
                {
                    self.finished.remove(oldest);
                }
                sink.effect(Effect::Upsert(item));
                if end.tool_name == "todo" {
                    sink.effect(Effect::Refresh);
                }
            }
            RpcAgentEvent::AutoCompactionStart(_) => {
                let item = match self.compaction.take() {
                    Some(item) => item,
                    None => new_item(sink, ItemKind::Notice, None, true),
                };
                let item = TimelineItem { text: Some("Compacting context…".to_owned()), partial: true, ..item };
                sink.effect(Effect::Upsert(item.clone()));
                self.compaction = Some(item);
            }
            RpcAgentEvent::AutoCompactionEnd(end) => {
                let mut item = match self.compaction.take() {
                    Some(item) => item,
                    None => new_item(sink, ItemKind::Notice, None, false),
                };
                item.partial = false;
                if end.skipped != Some(true) {
                    sink.effect(Effect::Compaction { ok: !end.aborted && end.error_message.is_none() });
                }
                item.text = Some(if end.aborted {
                    "Compaction aborted".to_owned()
                } else if end.skipped == Some(true) {
                    "Compaction skipped".to_owned()
                } else if let Some(err) = end.error_message {
                    item.kind = ItemKind::Error;
                    format!("Compaction failed: {err}")
                } else if let Some(result) = end.result {
                    format!("Context compacted ({} tokens summarized)", result.tokens_before)
                } else {
                    "Context compacted".to_owned()
                });
                sink.effect(Effect::Upsert(item));
                sink.effect(Effect::Refresh);
            }
            RpcAgentEvent::AutoRetryStart(start) => {
                let item = match self.retry.take() {
                    Some(item) => item,
                    None => new_item(sink, ItemKind::Notice, None, true),
                };
                let text = format!(
                    "Retrying in {}s (attempt {}/{}): {}",
                    (start.delay_ms + 999) / 1000,
                    start.attempt,
                    start.max_attempts,
                    start.error_message
                );
                let item = TimelineItem { text: Some(text), partial: true, ..item };
                sink.effect(Effect::Upsert(item.clone()));
                sink.effect(Effect::RetryStart { attempt: start.attempt });
                self.retry = Some(item);
            }
            RpcAgentEvent::AutoRetryEnd(end) => {
                let mut item = match self.retry.take() {
                    Some(item) => item,
                    None => new_item(sink, ItemKind::Notice, None, false),
                };
                item.partial = false;
                if end.success {
                    item.text = Some(format!("Recovered after {} attempt(s)", end.attempt));
                } else if self.refused {
                    item.kind = ItemKind::Notice;
                    item.text = Some("Refused again".to_owned());
                } else {
                    let error = end.final_error.as_deref().unwrap_or("request failed");
                    let limit = pauses(error);
                    item.kind = if limit { ItemKind::Notice } else { ItemKind::Error };
                    item.text = Some(if limit { crate::provider_error::read(error, now_ms()).message } else { format!("Retries exhausted: {error}") });
                    self.error_shown = true;
                }
                sink.effect(Effect::Upsert(item));
                sink.effect(Effect::RetryEnd { ok: end.success, error: end.final_error });
            }
            RpcAgentEvent::RetryFallbackApplied(e) => {
                let why = if self.refused { " after a refusal, as omp's own settings say. The whole chat goes to that model" } else { "" };
                notice(sink, ItemKind::Notice, format!("Switched model {} → {}{why}", e.from, e.to));
                sink.effect(Effect::ModelFallback);
                sink.effect(Effect::Refresh);
            }
            RpcAgentEvent::ModelChanged(_) => sink.effect(Effect::Refresh),
            RpcAgentEvent::ThinkingLevelChanged(e) => {
                if let Some(level) = e.thinking_level {
                    sink.effect(Effect::Thinking(level.as_str().to_owned()));
                }
            }
            RpcAgentEvent::Notice(e) => leveled_notice(sink, e.level, e.message),
            RpcAgentEvent::QueueUpdate(q) => sink.effect(Effect::Queue {
                steering: q.steering,
                follow_up: q.follow_up,
                live_steered: usize::try_from(q.live_steered).unwrap_or(0),
            }),
            RpcAgentEvent::TodoAutoClear(_) => sink.effect(Effect::TodosCleared),
            RpcAgentEvent::IrcMessage(irc) => {
                if let Some(details) = &irc.message.details {
                    self.waits.reply_arrived(details);
                }
                let text = irc.message.content.map(content_text).unwrap_or_default();
                if !text.is_empty() {
                    notice(sink, ItemKind::Notice, text);
                }
            }
            _ => {}
        }
    }

    fn delta(&mut self, sink: &mut dyn Sink, message_id: &str, index: i64, kind: ItemKind, delta: Option<&str>) {
        let Some(delta) = delta.filter(|d| !d.is_empty()) else { return };
        let key = (message_id.to_owned(), index);
        let block = self.blocks.entry(key).or_insert_with(|| Block {
            item: new_item(sink, kind, Some(String::new()), true),
            emitted: false,
            done: false,
        });
        block.item.text.get_or_insert_with(String::new).push_str(delta);
        if !block.emitted {
            block.emitted = true;
            let item = block.item.clone();
            if self.pending_delta.as_ref().is_some_and(|(id, _)| *id != item.id) {
                self.flush(sink);
            }
            sink.effect(Effect::Upsert(item));
            return;
        }
        let item_id = block.item.id.clone();
        match &mut self.pending_delta {
            Some((id, text)) if *id == item_id => text.push_str(delta),
            _ => {
                self.flush(sink);
                self.pending_delta = Some((item_id, delta.to_owned()));
                self.delta_since = Some(Instant::now());
            }
        }
    }

    fn end_block(&mut self, sink: &mut dyn Sink, message_id: &str, index: i64, kind: ItemKind, content: Option<String>) {
        self.flush(sink);
        let key = (message_id.to_owned(), index);
        let block = self.blocks.remove(&key);
        if let Some(done) = self.finish_block(sink, block, kind, content) {
            self.blocks.insert(key, done);
        }
    }

    /// Finalize a block with its complete text. Returns the finished block (kept until
    /// `message_end` so the final message does not duplicate it).
    fn finish_block(&mut self, sink: &mut dyn Sink, block: Option<Block>, kind: ItemKind, content: Option<String>) -> Option<Block> {
        let text = content.or_else(|| block.as_ref().and_then(|b| b.item.text.clone()));
        if block.as_ref().is_some_and(|b| b.done && b.item.text == text) {
            return block;
        }
        let emitted = block.as_ref().is_some_and(|b| b.emitted);
        if !emitted && text.as_deref().is_none_or(|t| t.trim().is_empty()) {
            return block;
        }
        let mut item = match block {
            Some(block) => block.item,
            None => new_item(sink, kind, None, false),
        };
        item.text = text;
        item.partial = false;
        sink.effect(Effect::Upsert(item.clone()));
        Some(Block { item, emitted: true, done: true })
    }

    fn message_end(&mut self, sink: &mut dyn Sink, message_id: String, message: AgentMessage) {
        self.flush(sink);
        match message {
            AgentMessage::User(user) => {
                if user.synthetic == Some(true) {
                    return;
                }
                let read = match &user.content {
                    Some(MessageContent::UserContentList(parts)) => {
                        parts.iter().filter_map(|part| if let UserContent::Text(t) = part { t.text.as_deref() } else { None }).collect()
                    }
                    Some(MessageContent::String(text)) => text.clone(),
                    None => String::new(),
                };
                sink.effect(Effect::Read(read));
                let (text, images) = match user.content {
                    Some(MessageContent::UserContentList(parts)) => user_parts(parts),
                    Some(MessageContent::String(text)) => (text, Vec::new()),
                    None => (String::new(), Vec::new()),
                };
                // The first prompt of a fresh session comes back with its handoff note in front;
                // the chat shows that at the `contextCut` item. Forum mentions and what became of
                // entries in “Needs you” have a notice of their own, and who renamed the agent knows it.
                let text = crate::kept::strip(crate::own_name::strip(crate::needs::strip(crate::forum::strip(crate::handoff::strip(&text))))).to_owned();
                if text.is_empty() && images.is_empty() {
                    return;
                }
                let mut item = new_item(sink, ItemKind::User, Some(text).filter(|t| !t.is_empty()), false);
                attach_images(sink, &mut item, images);
                sink.effect(Effect::Upsert(item));
            }
            AgentMessage::Assistant(assistant) => {
                let mut visible = String::new();
                let mut works_on = assistant.stop_reason == Some(StopReason::ToolUse);
                let refused = refused(&assistant);
                for (index, content) in assistant.content.unwrap_or_default().into_iter().enumerate() {
                    let block = self.blocks.remove(&(message_id.clone(), index as i64));
                    match content {
                        AssistantContent::Text(text) => {
                            let text = text.text.unwrap_or_default();
                            if !text.trim().is_empty() {
                                if !visible.is_empty() {
                                    visible.push_str("\n\n");
                                }
                                visible.push_str(&text);
                            }
                            self.finish_block(sink, block, ItemKind::Assistant, Some(text));
                        }
                        AssistantContent::Thinking(thinking) => {
                            self.finish_block(sink, block, ItemKind::Thinking, thinking.thinking);
                        }
                        other => {
                            works_on |= matches!(other, AssistantContent::ToolCall(_));
                            self.finish_block(sink, block, ItemKind::Assistant, None);
                        }
                    }
                }
                // Blocks the final message no longer lists (should not happen) are closed too.
                let stale: Vec<(String, i64)> = self.blocks.keys().filter(|(id, _)| *id == message_id).cloned().collect();
                for key in stale {
                    let block = self.blocks.remove(&key);
                    self.finish_block(sink, block, ItemKind::Assistant, None);
                }
                self.refused = refused.is_some();
                if let Some(refused) = refused {
                    sink.effect(Effect::Refused(Refused { clean: visible.is_empty() && !works_on, ..refused }));
                }
                if !visible.is_empty() {
                    sink.effect(Effect::Output(visible));
                }
                let status = match assistant.stop_reason {
                    Some(StopReason::Error) => PromptStatus::Error,
                    Some(StopReason::Aborted) => PromptStatus::Aborted,
                    _ => PromptStatus::Completed,
                };
                let ended = status != PromptStatus::Completed || !works_on;
                sink.effect(Effect::Answer(ended.then(|| (status, assistant.error_message.clone()))));
                if assistant.stop_reason == Some(StopReason::Error) {
                    let text = assistant.error_message.unwrap_or_else(|| "The model request failed".to_owned());
                    // omp says right after it whether it retries or gives up.
                    if !pauses(&text) && !self.refused {
                        notice(sink, ItemKind::Error, text);
                        self.error_shown = true;
                    }
                } else if status == PromptStatus::Completed {
                    sink.effect(Effect::Responded);
                }
            }
            AgentMessage::Custom(custom) => {
                let kind = custom.custom_type.as_deref().unwrap_or_default();
                if WAKES.contains(&kind) {
                    sink.effect(Effect::Answer(None));
                }
                if kind == SERVICES_ENDED
                    && let Some(details) = &custom.details
                {
                    self.waits.services_ended(details);
                }
            }
            _ => {}
        }
    }
}

/// A limit whose end is known: the agent pauses ([`crate::quota`]), nothing failed.
fn pauses(error: &str) -> bool {
    crate::provider_error::read(error, now_ms()).until.is_some()
}

fn new_subagent(id: String, agent: String, started_at: i64) -> Subagent {
    Subagent {
        id,
        agent,
        description: None,
        status: "running".to_owned(),
        started_at,
        ended_at: None,
        activity: None,
        tool_count: None,
        cost_usd: None,
        model: None,
        session_file: None,
    }
}

/// One line on what a subagent is doing, from omp's `AgentProgress`: the running tool with its
/// intent (or its argument preview), else the last intent it stated.
fn activity(progress: &Map<String, Value>) -> Option<String> {
    let text = |key: &str| progress.get(key).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty());
    let line = match text("currentTool") {
        Some(tool) => match text("currentToolIntent").or_else(|| text("currentToolArgs")) {
            Some(detail) => format!("{tool} · {detail}"),
            None => tool.to_owned(),
        },
        None => text("lastIntent")?.to_owned(),
    };
    Some(truncate(&line.replace('\n', " "), MAX_ACTIVITY))
}

/// `[N image(s)]`, standing in for images that are not shown.
fn image_marker(text: &mut String, images: usize) {
    if images > 0 {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("[{images} image{}]", if images == 1 { "" } else { "s" }));
    }
}

/// Text parts joined by newlines, and the image parts. Audio attachments (omp ≥ 19.8) are not
/// stored; the text says how many there were.
fn split_parts(parts: Vec<UserContent>) -> (String, Vec<ImageContent>) {
    let mut text = String::new();
    let mut images = Vec::new();
    let mut audio = 0;
    for part in parts {
        match part {
            UserContent::Text(t) => {
                if let Some(t) = t.text {
                    if !text.is_empty() {
                        text.push('\n');
                    }
                    text.push_str(&t);
                }
            }
            UserContent::Image(image) => images.push(image),
            UserContent::Audio(_) => audio += 1,
        }
    }
    if audio > 0 {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&format!("[{audio} audio clip{}]", if audio == 1 { "" } else { "s" }));
    }
    (text, images)
}

/// A decoded image: MIME type, file extension, bytes.
pub(crate) type DecodedImage = (String, &'static str, Vec<u8>);

/// An image of an accepted type with valid base64 data.
fn decode_image(mime: Option<String>, data: Option<&str>) -> Option<DecodedImage> {
    use base64::Engine as _;
    let mime = mime?;
    let ext = crate::image::ext(&mime)?;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data?.as_bytes()).ok()?;
    Some((mime, ext, bytes))
}

/// Text of a user message and its images. Images of an unknown type or with broken data are
/// left out and summarized in the text instead.
fn user_parts(parts: Vec<UserContent>) -> (String, Vec<DecodedImage>) {
    let (mut text, raw) = split_parts(parts);
    let total = raw.len();
    let images: Vec<_> = raw.into_iter().filter_map(|image| decode_image(image.mime_type, image.data.as_deref())).collect();
    image_marker(&mut text, total - images.len());
    (text, images)
}

/// Visible text of user/custom content; images are summarized.
pub(crate) fn content_text(content: MessageContent) -> String {
    match content {
        MessageContent::String(text) => text,
        MessageContent::UserContentList(parts) => {
            let (mut text, images) = split_parts(parts);
            image_marker(&mut text, images.len());
            text
        }
    }
}

/// Text of a tool result (`{content: [{type:"text", text}], details}`), or its JSON.
pub(crate) fn tool_output(result: &Value) -> String {
    if let Some(text) = result.as_str() {
        return text.to_owned();
    }
    if let Some(parts) = result.get("content").and_then(Value::as_array) {
        let mut out = String::new();
        for part in parts {
            let piece = match part.get("type").and_then(Value::as_str) {
                Some("text") => part.get("text").and_then(Value::as_str).unwrap_or_default(),
                Some("image") => "[image]",
                _ => continue,
            };
            if !out.is_empty() {
                out.push('\n');
            }
            out.push_str(piece);
        }
        return out;
    }
    result.to_string()
}

/// Image parts of a tool result (`{content: [{type:"image", data, mimeType}]}`) that decode;
/// the others stay `[image]` in its text only.
pub(crate) fn tool_images(result: &Value) -> Vec<DecodedImage> {
    let Some(parts) = result.get("content").and_then(Value::as_array) else { return Vec::new() };
    parts
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("image"))
        .filter_map(|part| {
            let mime = part.get("mimeType").and_then(Value::as_str).map(str::to_owned);
            decode_image(mime, part.get("data").and_then(Value::as_str))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[derive(Default)]
    struct Recorder {
        next: u64,
        effects: Vec<Effect>,
    }

    impl Sink for Recorder {
        fn seq(&mut self) -> u64 {
            self.next += 1;
            self.next
        }
        fn effect(&mut self, effect: Effect) {
            self.effects.push(effect);
        }
    }

    impl Recorder {
        fn upserts(&self) -> Vec<&TimelineItem> {
            self.effects.iter().filter_map(|e| if let Effect::Upsert(i) = e { Some(i) } else { None }).collect()
        }
        /// Final version of every item, in seq order.
        fn items(&self) -> Vec<TimelineItem> {
            let mut map = std::collections::BTreeMap::new();
            for item in self.upserts() {
                map.insert(item.seq, item.clone());
            }
            map.into_values().collect()
        }
    }

    fn feed(mapper: &mut Mapper, rec: &mut Recorder, frames: &str) {
        for line in frames.lines().filter(|l| !l.trim().is_empty()) {
            let value: Value = serde_json::from_str(line).unwrap();
            if value.get("type").and_then(Value::as_str) == Some("response") {
                continue;
            }
            mapper.handle(RpcNotification::from_value(value).unwrap(), rec);
        }
        mapper.flush(rec);
    }

    /// Frames recorded from `omp --mode rpc` (v18.12.3, `messageUpdates: "delta"`): a prompt
    /// that runs `echo hi` through bash and answers "pong".
    const RECORDED: &str = include_str!("testdata/bash_pong.jsonl");

    #[test]
    fn recorded_turn_maps_to_user_tool_assistant() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        feed(&mut mapper, &mut rec, RECORDED);
        let items = rec.items();
        let kinds: Vec<ItemKind> = items.iter().map(|i| i.kind).collect();
        assert_eq!(kinds, vec![ItemKind::User, ItemKind::Tool, ItemKind::Assistant], "{items:#?}");
        assert!(items[0].text.as_deref().unwrap().contains("echo hi"));
        let tool = items[1].tool.as_ref().unwrap();
        assert_eq!(tool.name, "bash");
        assert_eq!(tool.intent.as_deref(), Some("Running echo command"));
        assert_eq!(tool.args, r#"{"command":"echo hi"}"#);
        assert_eq!(tool.status, ToolStatus::Ok);
        assert_eq!(tool.output.as_deref(), Some("hi\n"));
        assert!(tool.duration_ms.is_some());
        assert_eq!(items[2].text.as_deref(), Some("pong"));
        assert!(items.iter().all(|i| !i.partial));

        let lifecycle: Vec<&Effect> = rec
            .effects
            .iter()
            .filter(|e| matches!(e, Effect::AgentStart | Effect::PromptResult { .. } | Effect::Settled | Effect::Output(_)))
            .collect();
        assert_eq!(
            lifecycle,
            vec![
                &Effect::AgentStart,
                &Effect::Output("pong".into()),
                &Effect::PromptResult { request: Some("p1".into()), status: PromptStatus::Completed, settled: true, error: None },
                &Effect::Settled,
            ]
        );
        // `setWidget` presentation frames are ignored.
        assert!(!rec.effects.iter().any(|e| matches!(e, Effect::Request { .. })));
        assert_eq!(rec.effects.iter().filter(|e| matches!(e, Effect::ToolStarted)).count(), 1, "one tool call");
    }

    #[test]
    fn an_answer_is_a_message_without_tool_calls_that_nothing_follows() {
        let mut rec = Recorder::default();
        let said = |stop: &str, content: &str| format!(r#"{{"type":"message_end","message":{{"role":"assistant","content":[{content}],"stopReason":"{stop}"}},"messageId":"a"}}"#);
        let text = r#"{"type":"text","text":"x"}"#;
        let call = r#"{"type":"text","text":"x"},{"type":"toolCall","id":"c","name":"bash","arguments":{}}"#;
        let custom = |kind: &str| format!(r#"{{"type":"message_end","message":{{"role":"custom","customType":"{kind}","content":"x","display":false,"timestamp":1}},"messageId":"c"}}"#);
        let frames = [said("toolUse", call), said("stop", text), custom("eval-state-context"), custom("async-result"), said("aborted", text), said("length", call)];
        feed(&mut Mapper::new(), &mut rec, &frames.join("\n"));
        let answers: Vec<Option<PromptStatus>> =
            rec.effects.iter().filter_map(|e| if let Effect::Answer(a) = e { Some(a.as_ref().map(|(status, _)| *status)) } else { None }).collect();
        assert_eq!(answers, [None, Some(PromptStatus::Completed), None, Some(PromptStatus::Aborted), None]);
    }

    #[test]
    fn streaming_deltas_are_coalesced() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let frames = r#"
{"type":"message_update","messageId":"m1","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_start","contentIndex":0}}
{"type":"message_update","messageId":"m1","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Hel"}}
{"type":"message_update","messageId":"m1","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"lo "}}
{"type":"message_update","messageId":"m1","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"wor"}}
{"type":"message_update","messageId":"m1","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"ld"}}
"#;
        for line in frames.lines().filter(|l| !l.is_empty()) {
            mapper.handle(RpcNotification::from_value(serde_json::from_str(line).unwrap()).unwrap(), &mut rec);
        }
        // First text creates the partial item; the rest is buffered until the window closes.
        assert_eq!(rec.upserts().len(), 1);
        assert_eq!(rec.upserts()[0].text.as_deref(), Some("Hel"));
        assert!(rec.upserts()[0].partial);
        assert!(mapper.deadline().is_some());
        assert!(!rec.effects.iter().any(|e| matches!(e, Effect::Delta { .. })));
        mapper.flush(&mut rec);
        assert_eq!(rec.effects.last(), Some(&Effect::Delta { item_id: "1".into(), text: "lo world".into() }));
        assert!(mapper.deadline().is_none());

        let end = r#"{"type":"message_update","messageId":"m1","message":{"role":"assistant"},"assistantMessageEvent":{"type":"text_end","contentIndex":0,"content":"Hello world"}}"#;
        mapper.handle(RpcNotification::from_value(serde_json::from_str(end).unwrap()).unwrap(), &mut rec);
        let last = rec.upserts().last().cloned().unwrap().clone();
        assert_eq!((last.id.as_str(), last.text.as_deref(), last.partial), ("1", Some("Hello world"), false));
    }

    #[test]
    fn dialogs_errors_and_crash_cleanup() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let frames = r#"
{"type":"agent_start"}
{"type":"extension_ui_request","id":"ui1","method":"confirm","title":"Run?","message":"rm -rf build"}
{"type":"extension_ui_request","id":"ui2","method":"cancel","targetId":"ui1"}
{"type":"extension_ui_request","id":"ui3","method":"notify","message":"heads up","notifyType":"warning"}
{"type":"notice","level":"info","message":"xd://: mounted mcp__example"}
{"type":"tool_execution_start","toolCallId":"t1","toolName":"bash","args":{"command":"sleep 100","i":"Sleeping"}}
{"type":"auto_retry_start","attempt":1,"maxAttempts":3,"delayMs":2000,"errorMessage":"overloaded"}
{"type":"auto_retry_end","success":false,"attempt":3,"finalError":"overloaded"}
{"type":"prompt_result","id":"req_1","agentInvoked":true,"status":"error","sessionSettled":true,"error":{"message":"overloaded","retryable":true}}
{"type":"subagent_lifecycle","payload":{"id":"Sub1","agent":"task","agentSource":"bundled","status":"started","index":0}}
"#;
        feed(&mut mapper, &mut rec, frames);
        let request = rec.effects.iter().find_map(|e| match e {
            Effect::Request { id, method, payload } => Some((id.clone(), method.clone(), payload.clone())),
            _ => None,
        });
        let (id, method, payload) = request.unwrap();
        assert_eq!((id.as_str(), method.as_str()), ("ui1", "confirm"));
        assert_eq!(payload["type"], "extension_ui_request");
        assert_eq!(payload["message"], "rm -rf build");
        assert!(rec.effects.contains(&Effect::Resolve { id: "ui1".into() }));
        assert!(rec.effects.contains(&Effect::SubagentStarted("Sub1".into())));
        assert!(rec.effects.contains(&Effect::ToolStarted));
        assert!(rec.effects.contains(&Effect::RetryStart { attempt: 1 }));
        assert!(rec.effects.contains(&Effect::RetryEnd { ok: false, error: Some("overloaded".into()) }));
        assert!(rec.effects.contains(&Effect::PromptResult {
            request: Some("req_1".into()),
            status: PromptStatus::Error,
            settled: true,
            error: Some("overloaded".into())
        }));

        mapper.finish(&mut rec);
        let items = rec.items();
        let texts: Vec<(ItemKind, Option<&str>)> = items.iter().map(|i| (i.kind, i.text.as_deref())).collect();
        assert_eq!(
            texts,
            vec![
                (ItemKind::Notice, Some("heads up")),
                (ItemKind::Tool, None),
                (ItemKind::Error, Some("Retries exhausted: overloaded")),
            ],
            "the failed prompt must not add a second error item"
        );
        let tool = items[1].tool.as_ref().unwrap();
        assert_eq!(tool.intent.as_deref(), Some("Sleeping"));
        assert_eq!(tool.status, ToolStatus::Error);
        assert!(!items[1].partial);
    }

    #[test]
    fn subagents_live_on_their_task_call() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let progress = |tool: &str| {
            format!(
                r#"{{"type":"subagent_progress","payload":{{"index":0,"agent":"task","agentSource":"bundled","task":"t","parentToolCallId":"c1","sessionFile":"/s/A.jsonl","progress":{{"id":"A","status":"running","currentTool":"{tool}","currentToolIntent":"Reading docs","toolCount":3,"cost":0.02,"resolvedModel":"anthropic/x"}}}}}}"#
            )
        };
        let frames = format!(
            r#"
{{"type":"tool_execution_start","toolCallId":"c1","toolName":"task","args":{{"tasks":[]}}}}
{{"type":"subagent_lifecycle","payload":{{"id":"A","agent":"task","agentSource":"bundled","status":"started","index":0,"description":"Docs","parentToolCallId":"c1"}}}}
{{"type":"subagent_lifecycle","payload":{{"id":"B","agent":"scout","agentSource":"bundled","status":"started","index":1,"parentToolCallId":"c1","detached":true}}}}
{}
{}
"#,
            progress("grep"),
            progress("read")
        );
        for line in frames.lines().filter(|l| !l.trim().is_empty()) {
            mapper.handle(RpcNotification::from_value(serde_json::from_str(line).unwrap()).unwrap(), &mut rec);
        }
        // Progress is held back for the window, then sent once with the latest state, unpersisted.
        assert!(!rec.effects.iter().any(|e| matches!(e, Effect::Progress(_))));
        mapper.progress_since = Some(Instant::now() - PROGRESS_WINDOW);
        mapper.flush(&mut rec);
        let live: Vec<&TimelineItem> = rec.effects.iter().filter_map(|e| if let Effect::Progress(i) = e { Some(i) } else { None }).collect();
        assert_eq!(live.len(), 1);
        let a = &live[0].tool.as_ref().unwrap().subagents[0];
        assert_eq!(
            (a.description.as_deref(), a.activity.as_deref(), a.tool_count, a.model.as_deref(), a.session_file.as_deref()),
            (Some("Docs"), Some("read · Reading docs"), Some(3), Some("anthropic/x"), Some("/s/A.jsonl"))
        );

        // The call returns while B (detached) still runs, and an async C only reports afterwards;
        // both still update the call's item.
        let rest = r#"
{"type":"subagent_lifecycle","payload":{"id":"A","agent":"task","agentSource":"bundled","status":"completed","index":0,"parentToolCallId":"c1"}}
{"type":"tool_execution_end","toolCallId":"c1","toolName":"task","result":{"content":[{"type":"text","text":"ok"}]},"isError":false}
{"type":"subagent_lifecycle","payload":{"id":"C","agent":"task","agentSource":"bundled","status":"started","index":2,"parentToolCallId":"c1"}}
{"type":"subagent_lifecycle","payload":{"id":"B","agent":"scout","agentSource":"bundled","status":"failed","index":1,"parentToolCallId":"c1"}}
"#;
        feed(&mut mapper, &mut rec, rest);
        let items = rec.items();
        let tool = items[0].tool.as_ref().unwrap();
        let states: Vec<(&str, &str, bool, bool)> =
            tool.subagents.iter().map(|s| (s.id.as_str(), s.status.as_str(), s.ended_at.is_some(), s.activity.is_some())).collect();
        assert_eq!(states, [("A", "completed", true, false), ("B", "failed", true, false), ("C", "running", false, false)]);
        assert_eq!(tool.status, ToolStatus::Ok);
        assert!(has_running(&items[0]), "C still runs");
        mapper.finish(&mut rec);
        let c = rec.items()[0].tool.as_ref().unwrap().subagents[2].clone();
        assert_eq!(c.status, "aborted", "the process went away");
    }

    #[test]
    fn slash_command_catalog_and_output() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let frames = "{\"type\":\"available_commands_update\",\"commands\":[{\"name\":\"fast\",\"source\":\"builtin\",\"description\":\"Toggle fast mode\",\"input\":{\"hint\":\"[on|off]\"},\"subcommands\":[{\"name\":\"on\"},{\"name\":\"off\"}]},{\"name\":\"review\",\"source\":\"skill\",\"aliases\":[\"r\"],\"description\":\"\"}]}\n\
{\"type\":\"command_output\",\"text\":\"Context: \\u001b[1m\\u001b[38;5;39m42%\\u001b[22m\\u001b[39m used\\u001b]8;;http://x\\u0007link\\u001b]8;;\\u0007\\n\"}\n\
{\"type\":\"command_output\",\"text\":\"\\u001b[0m  \"}\n";
        feed(&mut mapper, &mut rec, frames);
        let commands = rec.effects.iter().find_map(|e| if let Effect::Commands(c) = e { Some(c.clone()) } else { None }).unwrap();
        assert_eq!(commands.len(), 2);
        assert_eq!((commands[0].hint.as_deref(), commands[0].subcommands.len()), (Some("[on|off]"), 2));
        assert_eq!((commands[1].source.as_str(), commands[1].aliases.as_slice(), commands[1].description.as_deref()), ("skill", &["r".to_owned()][..], None));
        let items = rec.items();
        assert_eq!(items.len(), 1, "blank output adds nothing");
        assert_eq!((items[0].kind, items[0].text.as_deref()), (ItemKind::Command, Some("Context: 42% usedlink")));
    }

    fn user_message(content: Value) -> String {
        json!({ "type": "message_end", "messageId": "u1", "message": { "role": "user", "content": content, "timestamp": 1 } }).to_string()
    }

    #[test]
    fn user_images_are_saved_before_their_item() {
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD.encode(crate::image::tests::png(1568, 980));
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let frames = [
            user_message(json!([
                { "type": "text", "text": "Look at this" },
                { "type": "image", "mimeType": "image/png", "data": png },
                { "type": "image", "mimeType": "image/svg+xml", "data": "PHN2Zz4=" },
            ])),
            user_message(json!([{ "type": "image", "mimeType": "image/png", "data": png }])),
        ];
        feed(&mut mapper, &mut rec, &frames.join("\n"));
        let order: Vec<String> = rec
            .effects
            .iter()
            .map(|e| match e {
                Effect::SaveImage { name, bytes } => format!("save {name} {}", bytes.len()),
                Effect::Upsert(item) => format!("upsert {}", item.seq),
                other => format!("{other:?}"),
            })
            .collect();
        assert_eq!(order, ["Read(\"Look at this\")", "save 1-0.png 29", "upsert 1", "Read(\"\")", "save 2-0.png 29", "upsert 2"]);
        let items = rec.items();
        // The SVG is not stored and stays summarized in the text.
        assert_eq!(items[0].text.as_deref(), Some("Look at this\n[1 image]"));
        let image = &items[0].images[0];
        assert_eq!(
            (image.name.as_str(), image.mime.as_str(), image.size, image.width, image.height),
            ("1-0.png", "image/png", 29, Some(1568), Some(980))
        );
        assert_eq!(items[0].images.len(), 1);
        assert_eq!((items[1].kind, items[1].text.as_deref(), items[1].images.len()), (ItemKind::User, None, 1));
    }

    #[test]
    fn tool_result_images_are_saved_with_the_finished_call() {
        use base64::Engine as _;
        let png = base64::engine::general_purpose::STANDARD.encode(crate::image::tests::png(800, 600));
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let frames = [
            json!({ "type": "tool_execution_start", "toolCallId": "c1", "toolName": "eval", "args": { "i": "Screenshot" } }),
            json!({ "type": "tool_execution_end", "toolCallId": "c1", "toolName": "eval", "isError": false, "result": { "content": [
                { "type": "text", "text": "done" },
                { "type": "image", "mimeType": "image/png", "data": png },
                { "type": "image", "mimeType": "image/png", "data": "not base64!" },
            ] } }),
        ];
        feed(&mut mapper, &mut rec, &frames.map(|f| f.to_string()).join("\n"));
        let saves: Vec<&str> = rec.effects.iter().filter_map(|e| if let Effect::SaveImage { name, .. } = e { Some(name.as_str()) } else { None }).collect();
        assert_eq!(saves, ["1-0.png"]);
        let item = &rec.items()[0];
        assert_eq!(item.tool.as_ref().unwrap().output.as_deref(), Some("done\n[image]\n[image]"));
        let image = &item.images[0];
        assert_eq!((item.images.len(), image.name.as_str(), image.width, image.height), (1, "1-0.png", Some(800), Some(600)));
    }

    fn start(id: &str, name: &str, args: Value) -> String {
        json!({ "type": "tool_execution_start", "toolCallId": id, "toolName": name, "args": args }).to_string()
    }

    fn end(id: &str, name: &str, details: Value) -> String {
        let result = json!({ "content": [{ "type": "text", "text": "" }], "details": details });
        json!({ "type": "tool_execution_end", "toolCallId": id, "toolName": name, "result": result, "isError": false }).to_string()
    }

    /// omp 19.8's update of a `wait`: `(id, type, label, status)` per watched job.
    fn wait_update(id: &str, jobs: &[(&str, &str, &str, &str)]) -> String {
        let jobs: Vec<Value> = jobs
            .iter()
            .map(|(id, kind, label, status)| json!({ "id": id, "type": kind, "label": label, "status": status, "durationMs": 5, "startedAtMs": 1000 }))
            .collect();
        let result = json!({ "content": [{ "type": "text", "text": "" }], "details": { "op": "wait", "jobs": jobs } });
        json!({ "type": "tool_execution_update", "toolCallId": id, "toolName": "wait", "args": {}, "partialResult": result }).to_string()
    }

    /// The wait of the last stored version of the newest item, as `(kind, id, label)`.
    fn awaited(rec: &Recorder) -> Vec<(WaitKind, String, String)> {
        let item = rec.items().pop().unwrap();
        item.tool.unwrap().wait.unwrap().targets.into_iter().map(|t| (t.kind, t.id, t.label)).collect()
    }

    fn command(id: &str, label: &str) -> (WaitKind, String, String) {
        (WaitKind::Command, id.into(), label.into())
    }

    #[test]
    fn a_wait_names_the_jobs_that_run_and_drops_finished_ones() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        feed(&mut mapper, &mut rec, &start("w1", "wait", json!({})));
        assert_eq!(awaited(&rec), [], "unknown until omp says so");
        let old = ("sh-0", "bash", "make", "completed");
        feed(&mut mapper, &mut rec, &wait_update("w1", &[old, ("sh-1", "bash", "cargo test", "running"), ("sh-2", "bash", "npm run build", "running")]));
        assert_eq!(awaited(&rec), [command("sh-1", "cargo test"), command("sh-2", "npm run build")]);
        assert_eq!(rec.items()[0].tool.as_ref().unwrap().wait.as_ref().unwrap().targets[0].started_at, Some(1000));
        feed(&mut mapper, &mut rec, &wait_update("w1", &[("sh-1", "bash", "cargo test", "running"), ("sh-2", "bash", "npm run build", "completed")]));
        assert_eq!(awaited(&rec), [command("sh-1", "cargo test")]);
        // The same jobs again: nothing to store.
        let stored = rec.upserts().len();
        feed(&mut mapper, &mut rec, &wait_update("w1", &[("sh-1", "bash", "cargo test", "running")]));
        assert_eq!(rec.upserts().len(), stored);
        assert!(crate::wait::brief(&rec.items()[0]).is_some());
        feed(&mut mapper, &mut rec, &end("w1", "wait", json!({ "op": "wait", "jobs": [{ "id": "sh-1", "type": "bash", "label": "cargo test", "status": "completed" }] })));
        assert_eq!(awaited(&rec), [command("sh-1", "cargo test")], "the finished wait keeps what it was for");
        assert!(crate::wait::brief(&rec.items()[0]).is_none(), "nothing awaited any more");
    }

    #[test]
    fn a_subagent_shows_its_sign_of_life_on_the_wait() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let update = json!({ "type": "tool_execution_update", "toolCallId": "w1", "toolName": "wait", "partialResult": { "content": [], "details": { "op": "wait", "jobs": [
            { "id": "Docs-2", "type": "task", "label": "Docs", "status": "running", "startedAtMs": 1, "agentUrlId": "Docs" }
        ] } } })
        .to_string();
        let progress = json!({ "type": "subagent_progress", "payload": { "index": 0, "agent": "task", "agentSource": "bundled", "task": "t", "parentToolCallId": "t1",
            "progress": { "id": "Docs", "status": "running", "currentTool": "bash", "currentToolIntent": "Building" } } })
        .to_string();
        feed(&mut mapper, &mut rec, &[start("t1", "task", json!({})), end("t1", "task", json!({})), start("w1", "wait", json!({})), update.clone(), progress].join("\n"));
        assert_eq!(awaited(&rec), [(WaitKind::Subagent, "Docs".into(), "Docs".into())]);
        mapper.progress_since = Some(Instant::now() - PROGRESS_WINDOW);
        // A job update in between keeps what the progress said.
        feed(&mut mapper, &mut rec, &update);
        let live = rec.effects.iter().rev().find_map(|e| if let Effect::Progress(i) = e { i.tool.as_ref()?.wait.clone() } else { None }).unwrap();
        assert_eq!(live.targets[0].activity.as_deref(), Some("bash · Building"));
        assert!(live.targets[0].last_output_at.is_some());
    }

    #[test]
    fn services_and_owed_replies_are_awaited_until_they_end() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let service = |id: &str| [start(id, "bash", json!({ "command": format!("serve {id}"), "name": id })), end(id, "bash", json!({ "service": { "name": id, "state": "running" } }))].join("\n");
        let wait = |mapper: &mut Mapper, rec: &mut Recorder, id: &str| {
            feed(mapper, rec, &start(id, "wait", json!({})));
            let known = awaited(rec);
            feed(mapper, rec, &end(id, "wait", json!({ "op": "wait", "jobs": [], "expired": true })));
            known.into_iter().map(|(kind, id, _)| (kind, id)).collect::<Vec<_>>()
        };
        feed(&mut mapper, &mut rec, &[service("api"), service("web")].join("\n"));
        assert_eq!(wait(&mut mapper, &mut rec, "w1"), [(WaitKind::Service, "api".into()), (WaitKind::Service, "web".into())]);
        let completion = json!({ "type": "message_end", "message": { "role": "custom", "customType": "launch-completion", "content": "x", "details": { "daemons": [{ "key": "api", "state": "exited" }] } } });
        feed(&mut mapper, &mut rec, &completion.to_string());
        assert_eq!(wait(&mut mapper, &mut rec, "w2"), [(WaitKind::Service, "web".into())]);
        feed(&mut mapper, &mut rec, &[start("k", "write", json!({})), end("k", "write", json!({ "proc": { "daemon": { "key": "web", "state": "exited" } } }))].join("\n"));

        let sent = json!({ "message": { "op": "send", "to": "Helper", "receipts": [{ "to": "Helper", "outcome": "delivered" }, { "to": "Gone", "outcome": "failed" }] } });
        feed(&mut mapper, &mut rec, &[start("m", "write", json!({})), end("m", "write", sent)].join("\n"));
        assert_eq!(wait(&mut mapper, &mut rec, "w3"), [(WaitKind::Reply, "Helper".into())]);
        let reply = json!({ "type": "irc_message", "message": { "role": "custom", "customType": "irc:incoming", "content": "pong", "details": { "from": "Helper", "message": "pong" } } });
        feed(&mut mapper, &mut rec, &reply.to_string());
        assert_eq!(wait(&mut mapper, &mut rec, "w4"), [], "nothing known is said to be unknown");
    }

    #[test]
    fn a_cut_label_brings_the_whole_command_and_secrets_stay_out() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let command = "deploy --verbose --token sk-abc123def456 --all";
        feed(&mut mapper, &mut rec, &[start("b", "bash", json!({ "command": command })), end("b", "bash", json!({ "async": { "state": "running", "jobId": "sh-1" } }))].join("\n"));
        feed(&mut mapper, &mut rec, &[start("w", "wait", json!({ "reason": "deploy with sk-abc123def456" })), wait_update("w", &[("sh-1", "bash", "deploy --verbose --token sk-abc12...", "running")])].join("\n"));
        let mut item = rec.items().pop().unwrap();
        assert_eq!(item.tool.as_ref().unwrap().wait.as_ref().unwrap().targets[0].command.as_deref(), Some(command));
        crate::secret::Redactor::new([("API_KEY", "sk-abc123def456")]).redact_item(&mut item);
        let brief = crate::wait::brief(&item).unwrap();
        for json in [serde_json::to_string(&item).unwrap(), serde_json::to_string(&brief).unwrap()] {
            assert!(!json.contains("sk-abc"), "{json}");
            assert!(json.contains("••••API_KEY"), "{json}");
        }
        assert_eq!(brief.targets[0].command, None);
        assert_eq!(brief.reason.as_deref(), Some("deploy with ••••API_KEY"));
    }

    #[test]
    fn an_awaited_coocoo_agent_has_its_title() {
        let (mut mapper, mut rec) = (Mapper::new(), Recorder::default());
        let calls = [
            start("w1", "coocoo_wait", json!({ "agentId": "a1", "host": "here" })),
            start("w2", "coocoo_wait", json!({ "agentId": "b2", "host": "there" })),
        ];
        feed(&mut mapper, &mut rec, &calls.join("\n"));
        let named: Vec<_> = rec
            .items()
            .into_iter()
            .map(|mut item| {
                crate::wait::name_agents(&mut item, "here", |id| (id == "a1").then(|| "Fleet Coordinator".to_owned()));
                let target = item.tool.unwrap().wait.unwrap().targets.remove(0);
                (target.kind, target.host, target.label)
            })
            .collect();
        assert_eq!(named, [(WaitKind::Agent, None, "Fleet Coordinator".into()), (WaitKind::Agent, Some("there".into()), "b2".into())]);
    }
}
