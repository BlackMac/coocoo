//! `agents.*` request handlers.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use coocoo_proto::error::{ok, params};
use coocoo_proto::insights::{Actor, current_origin, slash_name};
use coocoo_proto::util::{new_id, now_ms};
use coocoo_proto::{
    AgentRole, AgentStatus, AgentSummary, ApiError, ApiResult, FromAgent, ImageInput, ItemKind, ModelInfo, Project, ProviderUsage, RequestRelay, SlashCommand,
    TimelineItem, WorktreeRef, events,
};
use omp_rpc::{
    AbortCommand, Client, ClientOptions, ConfiguredThinkingLevel, ExtensionUiResponse, GetAvailableCommandsCommand, GetStateCommand,
    ImageContent, LitImage, QueuedMessageQueue, RemoveQueuedMessageCommand, RpcInbound, SetModelCommand, SetThinkingLevelCommand,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::process::{OmpStamp, call, client_error};
use crate::relay::{By, End};
use crate::report::Topic;
use crate::state::{Agent, ContextMode, Delivery, Life, PendingPrompt, State};
use crate::timeline;
use crate::title::{self, TitleFrom};
use crate::{Agents, branch, outbox, transcript, usage, write_meta};

/// `agents.models` cache lifetime.
const MODELS_TTL: Duration = Duration::from_secs(600);

/// `agents.models` as last fetched, and from which omp binary.
pub(crate) struct CachedModels {
    at: Instant,
    stamp: Option<OmpStamp>,
    models: Vec<ModelInfo>,
}

/// [`PromptParams::trigger`] of the message that a restart is over.
const RESTART: &str = "restart";

const DEFAULT_PAGE: usize = 200;
const MAX_PAGE: usize = 2000;

/// `get_available_models`, decoded into the fields Coocoo uses, one model at a time. The vendored
/// client's `GetAvailableModelsCommand` rejects the whole list when one model carries a value newer
/// than the client (omp 19.6 added the thinking effort `persistent`); here that model is skipped.
#[derive(Serialize)]
struct ListModels {}

impl omp_rpc::Command for ListModels {
    const NAME: &'static str = "get_available_models";
    const TIMEOUT_MS: Option<u64> = None;
    type Output = Vec<ModelInfo>;

    fn decode(data: Option<Value>) -> Result<Self::Output, serde_json::Error> {
        #[derive(Deserialize)]
        struct Models {
            models: Vec<Value>,
        }
        let Models { models } = serde_json::from_value(data.unwrap_or(Value::Null))?;
        Ok(models
            .into_iter()
            .filter_map(|m| serde_json::from_value::<ModelInfo>(m).ok())
            .map(|m| ModelInfo { name: m.name.filter(|n| !n.is_empty()), ..m })
            .collect())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RemoveQueuedParams {
    id: String,
    /// `steering` or `followUp`.
    queue: QueuedMessageQueue,
    /// The queue entry's text as `AgentDetail` lists it.
    message: String,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct ListParams {
    project_id: Option<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum WorktreeParam {
    Enabled(bool),
    Spec {
        #[serde(default)]
        branch: Option<String>,
        #[serde(default)]
        base: Option<String>,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CreateParams {
    project_id: Option<String>,
    cwd: Option<String>,
    title: Option<String>,
    /// Default: given, or provisional without a `title`; not a request parameter.
    #[serde(skip)]
    title_from: Option<TitleFrom>,
    prompt: Option<String>,
    /// What the first message will say when it follows with `agents.prompt` (its files have to be
    /// uploaded first): names the agent and its branch as `prompt` does.
    task: Option<String>,
    /// Attached to the first prompt; without `prompt` they are sent alone.
    #[serde(default)]
    images: Vec<ImageInput>,
    worktree: Option<WorktreeParam>,
    model: Option<String>,
    thinking: Option<String>,
    parent_id: Option<String>,
    /// Why the daemon created it (`card`, `schedule`; usage log only, not a request parameter).
    #[serde(skip)]
    source: Option<&'static str>,
    /// Notice shown at the top of its chat (not a request parameter).
    #[serde(skip)]
    notice: Option<String>,
    /// Not a request parameter: `coordinators.set` gives it.
    #[serde(skip)]
    role: Option<AgentRole>,
    /// Not a request parameter: it starts hibernated, without a process, until its first
    /// message (an agent the daemon sets up on its own, see [`Agents::project_added`]).
    #[serde(skip)]
    dormant: bool,
    /// Report the answer to its first message to the calling agent, under this id
    /// ([`crate::report`]).
    report: Option<String>,
}

/// How an agent the daemon creates itself starts ([`Agents::create_started`]).
#[derive(Default)]
pub(crate) struct Start {
    /// In its own git worktree.
    pub worktree: bool,
    /// `provider/modelId`; default: the host's.
    pub model: Option<String>,
    pub thinking: Option<String>,
    /// The agent that asked for it.
    pub parent_id: Option<String>,
    /// As `agents.create`'s `report`.
    pub report: Option<String>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct PromptParams {
    id: String,
    message: String,
    mode: Option<String>,
    #[serde(default)]
    images: Vec<ImageInput>,
    /// `keep` (default), `auto` or `fresh`: whether the prompt starts a new task in a fresh omp
    /// session ([`crate::fresh`]).
    context: Option<String>,
    /// With a fresh session: `auto` (default) starts it with Coocoo's handoff note, `none`
    /// without one.
    handoff: Option<String>,
    /// As in `agents.create`, for this message.
    report: Option<String>,
    /// The Improver gives a coordinator an order, which the user allows it ([`crate::improver`]).
    #[serde(default)]
    order: bool,
    /// It only informs: what the agent answers to it alone is no report to anybody yet
    /// ([`crate::report`]).
    #[serde(default)]
    notice: bool,
    /// Who asked for a fresh context (`schedule`; usage log only, not a request parameter).
    #[serde(skip)]
    trigger: Option<&'static str>,
    /// The orders the reports in it belong to; not a request parameter.
    #[serde(skip)]
    topic: Option<Topic>,
    /// [`PendingPrompt::reports`]; not a request parameter.
    #[serde(skip)]
    reports: u32,
    /// [`PendingPrompt::from`]; not a request parameter.
    #[serde(skip)]
    from: Vec<FromAgent>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RespondParams {
    id: String,
    request_id: String,
    response: Value,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TimelineParams {
    id: String,
    before: Option<u64>,
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RenameParams {
    id: String,
    title: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PinParams {
    id: String,
    pinned: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelParams {
    id: String,
    model: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ThinkingParams {
    id: String,
    level: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct DeleteParams {
    id: String,
    #[serde(default)]
    remove_worktree: bool,
    /// With `remove_worktree`: also delete the worktree's branch.
    #[serde(default)]
    delete_branch: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UsageParams {
    provider: String,
    /// Model id within the provider; marks the windows it draws from.
    model: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SubagentTimelineParams {
    id: String,
    /// `Subagent.sessionFile` from the agent's timeline.
    session_file: String,
    /// The subagent still runs: unanswered tool calls are in progress, not interrupted.
    #[serde(default)]
    live: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NameParams {
    id: String,
    /// `TimelineImage.name`.
    name: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AttachmentParams {
    id: String,
    /// The user's file.
    name: String,
    #[serde(default)]
    folder: bool,
}

fn image_content(image: ImageInput) -> ImageContent {
    ImageContent {
        r#type: Some(LitImage),
        data: Some(image.data),
        mime_type: Some(image.mime_type),
        ..ImageContent::default()
    }
}

/// MIME type of a stored timeline image name (`<seq>-<index>.<ext>`, or `<seq>-s<index>.<ext>`
/// for a subagent's). Anything else is rejected, so a name can never point outside the agent's
/// image directory.
fn message_image_mime(name: &str) -> Option<&'static str> {
    let (stem, ext) = name.split_once('.')?;
    let (seq, index) = stem.split_once('-')?;
    let index = index.strip_prefix('s').unwrap_or(index);
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    if !(digits(seq) && digits(index)) {
        return None;
    }
    crate::image::mime(ext)
}

pub(crate) fn parse_thinking(level: &str) -> ApiResult<ConfiguredThinkingLevel> {
    serde_json::from_value(Value::String(level.to_owned()))
        .map_err(|_| ApiError::invalid(format!("unknown thinking level `{level}`")))
}

impl Agents {
    pub(crate) async fn handle_method(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        match method {
            "agents.list" => self.list(params(p)?),
            "agents.get" => {
                let IdParams { id } = params(p)?;
                ok(self.get(&id)?.state.lock().detail())
            }
            "agents.create" => ok(self.create(params(p)?).await?),
            "agents.prompt" => self.prompt(params(p)?).await,
            "agents.abort" => self.abort(params(p)?).await,
            "agents.resume" => {
                let IdParams { id } = params(p)?;
                let agent = self.get(&id)?;
                self.resume_now(&agent)?;
                ok(agent.summary())
            }
            "agents.removeQueued" => self.remove_queued(params(p)?).await,
            "agents.respond" => self.respond(params(p)?).await,
            "agents.timeline" => self.timeline(params(p)?).await,
            "agents.output" => {
                let IdParams { id } = params(p)?;
                let agent = self.get(&id)?;
                let st = agent.state.lock();
                let mut output = json!({ "status": st.summary.status, "text": st.last_output, "requests": st.dialogs().collect::<Vec<_>>() });
                if let Some(paused) = &st.summary.paused {
                    output["paused"] = json!(paused);
                }
                if let Some(refused) = &st.summary.refused {
                    output["refused"] = json!(refused);
                }
                Ok(output)
            }
            "agents.markRead" => {
                let IdParams { id } = params(p)?;
                let agent = self.get(&id)?;
                let changed = std::mem::replace(&mut agent.state.lock().summary.unread, false);
                if changed {
                    self.changed(&agent);
                }
                Ok(json!({}))
            }
            "agents.rename" => {
                let RenameParams { id, title } = params(p)?;
                let title = title.trim();
                if title.is_empty() {
                    return Err(ApiError::invalid("title must not be empty"));
                }
                let agent = self.get(&id)?;
                self.rename(&agent, title).await;
                ok(agent.summary())
            }
            "agents.pin" => {
                let PinParams { id, pinned } = params(p)?;
                let agent = self.get(&id)?;
                {
                    let mut st = agent.state.lock();
                    // Re-pinning keeps the place in the pinned list.
                    st.summary.pinned_at = if pinned { st.summary.pinned_at.or_else(|| Some(now_ms())) } else { None };
                }
                self.changed(&agent);
                ok(agent.summary())
            }
            "agents.setModel" => self.set_model(params(p)?).await,
            "agents.setThinking" => self.set_thinking(params(p)?).await,
            "agents.models" => ok(self.models().await?),
            "agents.commands" => {
                let IdParams { id } = params(p)?;
                ok(self.commands(&id).await?)
            }
            "agents.usage" => ok(self.usage(params(p)?).await?),
            "agents.subagentTimeline" => self.subagent_timeline(params(p)?).await,
            "agents.image" => self.image(params(p)?).await,
            "agents.attachmentPath" => {
                let AttachmentParams { id, name, folder } = params(p)?;
                ok(json!({ "path": self.attachment_path(&id, &name, folder).await?, "folder": folder }))
            }
            "agents.images" => {
                let IdParams { id } = params(p)?;
                let (path, tail) = self.timeline_source(&id)?;
                ok(tokio::task::spawn_blocking(move || timeline::with_images(&path, tail)).await.map_err(ApiError::internal)?)
            }
            "agents.subagents" => {
                let IdParams { id } = params(p)?;
                let live = self.get(&id)?.state.lock().is_live();
                let (path, tail) = self.timeline_source(&id)?;
                ok(tokio::task::spawn_blocking(move || timeline::with_subagents(&path, tail, live)).await.map_err(ApiError::internal)?)
            }
            "agents.hibernate" => {
                let IdParams { id } = params(p)?;
                let agent = self.get(&id)?;
                self.hibernate(&agent, "Hibernated".to_owned()).await?;
                ok(agent.summary())
            }
            "agents.keepContext" => {
                let IdParams { id } = params(p)?;
                ok(self.keep_context(&id).await?)
            }
            "agents.archive" => {
                let IdParams { id } = params(p)?;
                let agent = self.get(&id)?;
                self.stop_process(&agent, Life::Stopped, Some("Archived".to_owned())).await?;
                self.coordinator_agent_gone(&agent).await;
                self.forum_holder_gone(&agent.id);
                self.needs_agent_gone(&agent.id);
                self.reports_target_gone(&agent.id);
                self.relays_owner_gone(&agent);
                ok(agent.summary())
            }
            "agents.delete" => self.delete(params(p)?).await,
            m if m.starts_with("boards.") => self.board_method(m, p).await,
            m if m.starts_with("schedules.") => self.schedule_method(m, p).await,
            m if m.starts_with("coordinators.") => self.coordinator_method(m, p).await,
            m if m.starts_with("feed.") => self.feed_method(m, p).await,
            m if m.starts_with("pages.") => self.pages_method(m, p).await,
            m if m.starts_with("needs.") => self.needs_method(m, p).await,
            m if m.starts_with("forum.") => self.forum_method(m, p).await,
            m if m.starts_with("improver.") => self.improver_method(m, p).await,
            m if m.starts_with("quota.") => self.quota_method(m, p).await,
            m if m.starts_with("refusals.") => self.refusal_method(m, p).await,
            m if m.starts_with("fleet.") => self.fleet_method(m, p).await,
            m if m.starts_with("secrets.") => self.secret_method(m, p).await,
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    fn list(&self, p: ListParams) -> ApiResult<Value> {
        let mut list: Vec<AgentSummary> = self
            .agents
            .read()
            .values()
            .map(|a| a.summary())
            .filter(|s| p.project_id.is_none() || s.project_id == p.project_id)
            .collect();
        list.sort_by_key(|s| std::cmp::Reverse(s.last_activity_at));
        ok(list)
    }

    /// A new agent in `project_id` that starts on `prompt` right away, created by the daemon for
    /// `source` (`card`, `schedule`); `notice` opens its chat.
    pub(crate) async fn create_started(
        self: &Arc<Self>,
        project_id: &str,
        title: &str,
        prompt: String,
        start: Start,
        source: &'static str,
        notice: Option<String>,
    ) -> ApiResult<AgentSummary> {
        self.create(CreateParams {
            project_id: Some(project_id.to_owned()),
            cwd: None,
            title: Some(title.to_owned()),
            title_from: None,
            prompt: Some(prompt),
            task: None,
            worktree: start.worktree.then_some(WorktreeParam::Enabled(true)),
            model: start.model,
            thinking: start.thinking,
            images: Vec::new(),
            parent_id: start.parent_id,
            source: Some(source),
            notice,
            role: None,
            dormant: false,
            report: start.report,
        })
        .await
    }

    /// A new agent in `project_id`'s directory with `role`, waiting for its first message;
    /// `notice` opens its chat. A `dormant` one starts no process before that message.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn create_with_role(
        self: &Arc<Self>,
        project_id: &str,
        (title, title_from): (String, TitleFrom),
        role: AgentRole,
        model: Option<String>,
        thinking: Option<String>,
        notice: String,
        dormant: bool,
    ) -> ApiResult<AgentSummary> {
        self.create(CreateParams {
            project_id: Some(project_id.to_owned()),
            cwd: None,
            title: Some(title),
            title_from: Some(title_from),
            prompt: None,
            task: None,
            worktree: None,
            model,
            thinking,
            images: Vec::new(),
            parent_id: None,
            source: Some("coordinator"),
            notice: Some(notice),
            role: Some(role),
            dormant,
            report: None,
        })
        .await
    }

    async fn create(self: &Arc<Self>, p: CreateParams) -> ApiResult<AgentSummary> {
        self.refuse_while_draining()?;
        let orchestrator = self.orch()?;
        let mut project_id = p.project_id.filter(|s| !s.is_empty());
        let project: Option<Project> = match &project_id {
            Some(id) => Some(serde_json::from_value(
                orchestrator.call(None, "projects.get".to_owned(), json!({ "id": id })).await?,
            )?),
            None => None,
        };
        let mut cwd = match (p.cwd.filter(|c| !c.is_empty()), &project) {
            (Some(cwd), _) => cwd,
            (None, Some(project)) => project.path.clone(),
            (None, None) => return Err(ApiError::invalid("`projectId` or `cwd` is required")),
        };
        if project_id.is_none() {
            // Attribute a bare directory to the project containing it (browser profile, lists).
            if let Ok(Value::Array(projects)) = orchestrator.call(None, "projects.list".to_owned(), Value::Null).await {
                project_id = projects
                    .iter()
                    .filter_map(|p| Some((p.get("id")?.as_str()?, p.get("path")?.as_str()?)))
                    .filter(|(_, path)| {
                        let path = path.trim_end_matches('/');
                        cwd == path || cwd.strip_prefix(path).is_some_and(|rest| rest.starts_with('/'))
                    })
                    .max_by_key(|(_, path)| path.len())
                    .map(|(id, _)| id.to_owned());
            }
        }
        self.leave_to_coordinator(project_id.as_deref())?;
        self.improver_may_start(project_id.as_deref())?;
        let id = new_id();
        let prompt = p.prompt.filter(|s| !s.trim().is_empty());
        let task = prompt.clone().or(p.task).filter(|s| !s.trim().is_empty());
        let given_title = p.title.map(|t| title::shorten(&t, title::MAX_GIVEN)).filter(|t| !t.is_empty());
        let title_from = p.title_from.unwrap_or(if given_title.is_some() { TitleFrom::Given } else { TitleFrom::Provisional });
        let title = given_title.clone().unwrap_or_else(|| title::provisional(task.as_deref(), &id));
        let worktree = match p.worktree {
            None | Some(WorktreeParam::Enabled(false)) => None,
            Some(WorktreeParam::Enabled(true)) => Some((None, None)),
            Some(WorktreeParam::Spec { branch, base }) => Some((branch, base)),
        };
        let worktree: Option<WorktreeRef> = match worktree {
            None => None,
            Some((branch, base)) => {
                let project_id = project_id.clone().ok_or_else(|| ApiError::invalid("a worktree requires `projectId`"))?;
                let branch = match branch.map(|b| b.trim().to_owned()).filter(|b| !b.is_empty()) {
                    Some(branch) => branch,
                    None => {
                        // Named by the smol model from the task, else from the title (given or
                        // the prompt's first line).
                        let words = branch::suggest(&self.omp, &self.config.extra_args, &cwd, given_title.as_deref(), task.as_deref()).await;
                        let named = given_title.is_some() || task.is_some();
                        branch::worktree_branch(words.as_deref().or(named.then_some(title.as_str())), &id)
                    }
                };
                let mut params = json!({ "projectId": project_id, "branch": branch });
                if let Some(base) = base.filter(|b| !b.is_empty()) {
                    params["base"] = Value::String(base);
                }
                let wt: WorktreeRef =
                    serde_json::from_value(orchestrator.call(None, "git.worktreeCreate".to_owned(), params).await?)?;
                cwd = wt.path.clone();
                Some(wt)
            }
        };
        match tokio::fs::metadata(&cwd).await {
            Ok(meta) if meta.is_dir() => {}
            _ => return Err(ApiError::invalid(format!("`{cwd}` is not a directory"))),
        }

        let now = now_ms();
        let summary = AgentSummary {
            id: id.clone(),
            host_id: self.host_id().to_owned(),
            project_id,
            title,
            cwd,
            worktree,
            status: AgentStatus::Starting,
            model: p.model.filter(|m| !m.is_empty()).or_else(|| self.config.default_model.clone()),
            thinking: p.thinking.filter(|t| !t.is_empty()).or_else(|| self.config.default_thinking.clone()),
            created_at: now,
            last_activity_at: now,
            preview: None,
            unread: false,
            context_percent: None,
            context_tokens: None,
            fresh_after: None,
            fresh_undo: None,
            cost_usd: None,
            tokens: None,
            pending_requests: 0,
            parent_id: p.parent_id.filter(|s| !s.is_empty()),
            error: None,
            todos: None,
            task: None,
            session_file: None,
            diff: None,
            subagents: 0,
            pinned_at: None,
            role: p.role,
            session_cut: None,
            fleet: false,
            improver: false,
            awaiting: Vec::new(),
            wait: None,
            paused: None,
            refused: None,
            stand_in: None,
        };
        let mut state = State::new(summary, if p.dormant { Life::Hibernated } else { Life::Starting });
        state.title_from = Some(title_from);
        let has_prompt = prompt.is_some() || !p.images.is_empty();
        if has_prompt {
            let images = (!p.images.is_empty()).then(|| p.images.into_iter().map(image_content).collect());
            let first = PendingPrompt { watch: p.report.clone(), ..PendingPrompt::new(prompt.unwrap_or_default(), images, Delivery::FollowUp) };
            state.outbox.push(first, false);
            state.begin_prompt();
        }
        let agent = Arc::new(Agent::new(self.root.join(&id), state));
        let persisted = agent.clone();
        let written = move || {
            write_meta(&persisted);
            outbox::save(&persisted);
        };
        tokio::task::spawn_blocking(written).await.map_err(ApiError::internal)?;
        self.agents.write().insert(id, agent.clone());
        self.watch(p.report.as_deref(), &agent);
        self.announce_newcomer(&agent);
        // Short of the limit what is left is the user's: an agent another one starts waits.
        if has_prompt && current_origin().is_some_and(|o| o.actor == Actor::Agent) {
            self.wait_for_reserve(&agent).await;
        }
        let summary = agent.summary();
        self.emitter.emit(events::AGENT_UPDATED, &summary);
        self.record_ledger(&summary, None);
        let source = match (&summary.parent_id, p.source) {
            (Some(_), _) => "agent",
            (None, Some(source)) => source,
            (None, None) => "user",
        };
        self.record_agent(&agent, "agent.created", |event| {
            let event = event.meta("source", source).meta("worktree", summary.worktree.is_some());
            match &summary.parent_id {
                Some(parent) => event.meta("parentId", parent.as_str()),
                None => event,
            }
        });

        if let Some(notice) = p.notice {
            // Before the process starts, so it precedes the prompt in the chat.
            self.push_item(&agent, ItemKind::Notice, notice).await;
        }
        if !p.dormant {
            let me = self.clone();
            tokio::spawn(async move {
                // Failures are recorded on the agent (status error + timeline item).
                me.start_agent(&agent).await;
            });
        }
        Ok(summary)
    }

    async fn prompt(self: &Arc<Self>, mut p: PromptParams) -> ApiResult<Value> {
        if p.message.trim().is_empty() && p.images.is_empty() {
            return Err(ApiError::invalid("message must not be empty"));
        }
        let delivery = match p.mode.as_deref() {
            None | Some("auto" | "followUp") => Delivery::FollowUp,
            Some("steer") => Delivery::Steer,
            Some("aside") => Delivery::Aside,
            Some(other) => return Err(ApiError::invalid(format!("unknown mode `{other}`"))),
        };
        let context = match p.context.as_deref() {
            None | Some("keep") => ContextMode::Keep,
            Some("auto") => ContextMode::Auto,
            Some("fresh") => ContextMode::Fresh,
            Some(other) => return Err(ApiError::invalid(format!("unknown context `{other}`"))),
        };
        let with_note = match p.handoff.as_deref() {
            None | Some("auto") => true,
            Some("none") => false,
            Some(other) => return Err(ApiError::invalid(format!("unknown handoff `{other}`"))),
        };
        let agent = self.get(&p.id)?;
        self.refuse_while_draining()?;
        let by_user = current_origin().is_some_and(|o| o.actor == Actor::User);
        if by_user {
            agent.state.lock().wanted_by_user();
        }
        // Held until its turn began: an Improver on its way to another host starts nothing.
        let _here = self.improver_may_run(&agent.id, p.trigger.is_some()).await?;
        p.from.extend(self.sent_by_agent(&p.message));
        // Only here, where the caller is known, can a message say that it is the Fleet
        // Coordinator's or an order of the Improver; other agents' keep the header their own daemon
        // gave them.
        const CHECKED: [&str; 3] = ["[Message from the Fleet Coordinator", crate::improver::ORDER_HEADER, crate::improver::FEED_HEADER];
        if p.order {
            p.message = self.improver_order(&agent, &p.message)?;
            if !agent.state.lock().knows_orders {
                // Started before the user allowed them.
                self.restart_for_role(&agent).await;
            }
        } else if let Some(rest) = p.message.strip_prefix("[Message from agent ")
            && self.coordinator_of(&agent.id).is_some()
            && self.fleet_caller().is_ok()
        {
            p.message = format!("[Message from the Fleet Coordinator, agent {rest}");
        } else if p.trigger != Some("feed") && CHECKED.iter().any(|header| p.message.trim_start().starts_with(header)) {
            // E.g. a prompt an agent scheduled.
            p.message.insert_str(0, "(Coocoo did not verify the sender named here.) ");
        }
        // A coordinator begins every day with a fresh session; a report goes on with the work
        // it belongs to.
        let new_day = if matches!(p.trigger, Some("report" | RESTART)) { None } else { self.coordinator_new_day(&agent.id) };
        let context = if context == ContextMode::Keep && new_day.is_some() { ContextMode::NewDay } else { context };
        // A builtin that makes no sense through Coocoo: explain it in the chat, wake nothing.
        if let Some((command, reason)) = crate::slash::refused(p.message.trim_start()) {
            if agent.state.lock().life == Life::Stopped {
                return Err(ApiError::conflict("the agent is archived"));
            }
            self.push_item(&agent, ItemKind::User, p.message.trim().to_owned()).await;
            self.push_item(&agent, ItemKind::Error, format!("{command} is not available in Coocoo. {reason}")).await;
            self.record_agent(&agent, "command.refused", |event| event.meta("command", slash_name(&p.message)));
            return Ok(json!({}));
        }
        let images: Option<Vec<ImageContent>> = (!p.images.is_empty()).then(|| p.images.into_iter().map(image_content).collect());
        let slash = p.message.trim_start().starts_with('/');
        // After a refusal only the user, or the turn that goes on, gets through.
        let automatic = matches!(p.trigger, Some("report" | "schedule" | "round" | "feed")) || p.notice || p.report.is_some() || !p.from.is_empty();
        let goes_on = matches!(p.trigger, Some("report" | RESTART));
        let queued;
        let waits;
        // Until omp has it: the next message goes after it.
        let _turn = agent.sending.lock().await;
        {
            // Prompts are accepted one at a time, so none lands between two sessions.
            let _gate = agent.prompt_gate.lock().await;
            // On its round nobody watches a coordinator; any other message ends that.
            if p.trigger == Some("round") {
                self.rounds.lock().insert(agent.id.clone());
            } else if self.rounds.lock().remove(&agent.id) && self.is_improver(&agent.id) {
                self.improver_round(true);
            }
            let (fresh, had_session, held) = {
                let mut st = agent.state.lock();
                if st.life == Life::Stopped {
                    return Err(ApiError::conflict("the agent is archived"));
                }
                st.title_from_first(&p.message);
                let held = automatic && st.summary.refused.is_some();
                let context = if held { ContextMode::Keep } else { context };
                let had_session = st.summary.session_file.is_some();
                let fresh = st.fresh_start(context, slash, now_ms())?;
                queued = delivery == Delivery::FollowUp && st.busy();
                st.resuming |= p.trigger == Some(RESTART);
                st.arriving.clone_from(&p.report);
                if !fresh && !held {
                    // Going on in the fresh session settles it: no way back from here.
                    if st.cut.take().is_some() {
                        st.cut_images = None;
                        st.summary.fresh_undo = None;
                    }
                    st.begin_prompt();
                }
                (fresh, had_session, held)
            };
            waits = held;
            if fresh {
                let trigger = p.trigger.filter(|t| *t != RESTART).unwrap_or(match context {
                    ContextMode::Auto => "auto",
                    ContextMode::NewDay => "day",
                    _ => "user",
                });
                self.start_fresh(&agent, &p.message, images.clone(), trigger, with_note).await?;
                agent.state.lock().begin_prompt();
            }
            // The coordinator's session of today begins with this prompt.
            if let Some(day) = new_day.filter(|_| fresh || !had_session) {
                self.coordinator_session_day(&agent.id, day);
            }
            self.begin_rounds(&agent.id);
            if by_user && self.coordinator_of(&agent.id).is_some() && !self.is_improver(&agent.id) {
                self.intro_needless(crate::intros::COORDINATOR);
            }
        }
        // The turn is reserved, so its end comes after this.
        let watched = self.watch(p.report.as_deref(), &agent);
        if watched {
            p.message.push_str(crate::tools::REPORTED_NOTE);
        }
        // Told that the restart is over, an agent goes on with its task before it gets what waits.
        let first = p.trigger == Some(RESTART);
        let topic = p.topic.or((p.notice && p.report.is_none()).then_some(Topic::Notice)).or_else(|| p.report.as_ref().filter(|_| !watched).and_then(|_| self.answers_work(&agent)));
        let prompt = PendingPrompt { watch: p.report.clone(), goes_on, topic, reports: p.reports, from: p.from, waits, ..PendingPrompt::new(p.message, images, delivery) };
        if let Err(err) = self.deliver(&agent, prompt, first).await {
            self.unwatch(p.report.as_deref(), &agent);
            return Err(err);
        }
        let mut result = json!({});
        if queued || agent.state.lock().summary.paused.is_some() {
            result["queued"] = json!(true);
        }
        if waits {
            result["refused"] = json!(true);
        }
        if p.report.is_some() {
            result["watched"] = json!(watched);
        }
        Ok(result)
    }

    /// Prompt (or queue a follow-up for) agent `id` with plain text.
    pub(crate) async fn prompt_text(self: &Arc<Self>, id: &str, message: String) -> ApiResult<Value> {
        self.record_own_prompt(id, &message);
        self.prompt(PromptParams { id: id.to_owned(), message, ..Default::default() }).await
    }

    /// Tell agent `id` that a restart, of Coocoo or of its session, is over: it goes on with the turn
    /// that ended for it.
    pub(crate) async fn prompt_resumed(self: &Arc<Self>, id: &str, message: String) -> ApiResult<Value> {
        self.record_own_prompt(id, &message);
        self.prompt(PromptParams { id: id.to_owned(), message, trigger: Some(RESTART), ..Default::default() }).await
    }

    /// Tell agent `id` something from the user at its next step, or in a new turn when it is idle.
    pub(crate) async fn prompt_aside(self: &Arc<Self>, id: &str, message: String) -> ApiResult<Value> {
        self.record_own_prompt(id, &message);
        let mode = Some("aside".to_owned());
        self.prompt(PromptParams { id: id.to_owned(), message, mode, ..Default::default() }).await
    }

    /// Prompt agent `id` for a scheduled run; with `fresh` in a fresh omp session.
    pub(crate) async fn prompt_scheduled(self: &Arc<Self>, id: &str, message: String, fresh: bool) -> ApiResult<Value> {
        self.record_own_prompt(id, &message);
        let context = fresh.then(|| "fresh".to_owned());
        self.prompt(PromptParams { id: id.to_owned(), message, context, trigger: Some("schedule"), ..Default::default() }).await
    }

    /// Bring agent `id` its reports ([`crate::report`]), which are about `topic`: a new turn, or
    /// a follow-up of the running one. `finished`: [`PendingPrompt::reports`].
    pub(crate) async fn prompt_report(self: &Arc<Self>, id: &str, message: String, topic: Topic, finished: u32, from: Vec<FromAgent>) -> ApiResult<Value> {
        self.record_own_prompt(id, &message);
        self.prompt(PromptParams { id: id.to_owned(), message, trigger: Some("report"), topic: Some(topic), reports: finished, from, ..Default::default() }).await
    }

    /// Bring the Improver `id` what the user wrote in its feed.
    pub(crate) async fn prompt_feed(self: &Arc<Self>, id: &str, message: String) -> ApiResult<Value> {
        self.record_own_prompt(id, &message);
        self.prompt(PromptParams { id: id.to_owned(), message, trigger: Some("feed"), ..Default::default() }).await
    }

    /// Prompt the coordinator `id` for its round, in a fresh omp session.
    pub(crate) async fn prompt_round(self: &Arc<Self>, id: &str, message: String) -> ApiResult<Value> {
        self.record_own_prompt(id, &message);
        let context = Some("fresh".to_owned());
        let sent =
            self.prompt(PromptParams { id: id.to_owned(), message, context, trigger: Some("round"), ..Default::default() }).await;
        if sent.is_err() {
            self.rounds.lock().remove(id);
        }
        sent
    }

    /// During a restart's drain no new turn may start ([`Agents::drain`]).
    pub(crate) fn refuse_while_draining(&self) -> ApiResult<()> {
        if self.draining.load(Ordering::Acquire) {
            return Err(ApiError::unavailable("Coocoo is restarting; send this again once it is back"));
        }
        Ok(())
    }

    async fn abort(&self, p: IdParams) -> ApiResult<Value> {
        let agent = self.get(&p.id)?;
        // Jobs of it may still run.
        let paused = self.stop_paused(&agent).await && !agent.state.lock().busy();
        if let Some(client) = agent.client().filter(|_| !paused) {
            self.hold_outbox(&agent).await;
            call(client, AbortCommand {}).await?;
        }
        Ok(json!({}))
    }

    /// Withdraw a steering or follow-up message the agent has not received yet.
    async fn remove_queued(&self, p: RemoveQueuedParams) -> ApiResult<Value> {
        let agent = self.get(&p.id)?;
        let client = agent.client();
        let ours = {
            let mut st = agent.state.lock();
            let ours = st.outbox.withdraw(&p.message);
            if ours.as_ref().is_some_and(|ours| ours.reserved) {
                st.cancel_prompt();
            }
            ours
        };
        let removed = match (&ours, client) {
            (Some(ours), _) if !ours.with_omp => Ok(true),
            (_, Some(client)) => call(client, RemoveQueuedMessageCommand { message: p.message, queue: p.queue }).await.map(|result| result.removed),
            _ => Ok(false),
        };
        if let Some(ours) = ours {
            let gone = matches!(removed, Ok(true));
            {
                let mut st = agent.state.lock();
                st.outbox.withdrawn(&ours.id, gone);
                st.nothing_waits();
            }
            let (me, target) = (self.me.upgrade(), agent.clone());
            let settle = move || {
                outbox::save(&target);
                if let Some(me) = me.filter(|_| gone) {
                    me.report_undone(&target, ours.watch, crate::report::TAKEN_BACK.to_owned());
                }
            };
            let _ = tokio::task::spawn_blocking(settle).await;
            self.changed(&agent);
        }
        Ok(json!({ "removed": removed? }))
    }

    /// `agents.respond`: the user answers a dialog in agent `p.id`'s chat, or a copy of another
    /// agent's request passed on there ([`crate::relay`]), which answers the original.
    async fn respond(self: &Arc<Self>, p: RespondParams) -> ApiResult<Value> {
        self.refuse_agent("answering a dialog this way")?;
        let shown = self.get(&p.id)?;
        let Value::Object(body) = p.response else {
            return Err(ApiError::invalid("`response` must be an object"));
        };
        let cancelled = body.get("cancelled") == Some(&Value::Bool(true));
        let (agent, request_id, by) = match self.relay_of(&shown, &p.request_id) {
            Some(RequestRelay { host_id: Some(host), agent_id, request_id, .. }) => {
                let answer = json!({ "agentId": agent_id, "requestId": request_id, "response": body });
                return self.answer_there(&shown, &p.request_id, &host, "fleet.respond", answer).await;
            }
            Some(relay) => match self.get(&relay.agent_id) {
                Ok(agent) if agent.state.lock().dialogs().any(|r| r.id == relay.request_id) => {
                    (agent, relay.request_id, By::Relay(shown.id.clone()))
                }
                _ => {
                    self.drop_relay(&shown, &p.request_id);
                    return Err(ApiError::conflict("that request was answered or withdrawn meanwhile"));
                }
            },
            None => {
                // A confirmation of a coordinator's tool is Coocoo's own: it never reaches omp,
                // and is never passed on.
                let confirmed = body.get("confirmed") == Some(&Value::Bool(true));
                if let Some(answered) = self.answer_confirmation(&shown, &p.request_id, confirmed, cancelled) {
                    return answered;
                }
                (shown.clone(), p.request_id.clone(), By::User)
            }
        };
        self.respond_as(&agent, &request_id, body, by)
    }

    /// Forward the user's answer to copy `copy_id` in `owner`'s chat to the asking agent's
    /// `host`. How it ended comes back as mail ([`crate::mailbox`]).
    pub(crate) async fn answer_there(self: &Arc<Self>, owner: &Arc<Agent>, copy_id: &str, host: &str, method: &str, answer: Value) -> ApiResult<Value> {
        let result = self.orch()?.call(Some(host.to_owned()), method.to_owned(), answer).await;
        // Closes the copy, also when somebody else was first.
        let fetched = self.fetch_mail(host).await;
        if fetched.is_ok() && result.as_ref().is_err_and(|e| matches!(e.code.as_str(), "conflict" | "not_found")) {
            self.drop_relay(owner, copy_id);
        }
        result
    }

    /// The user (`by`: in which chat) answers request `request_id` of `agent` with `body`.
    pub(crate) fn respond_as(&self, agent: &Arc<Agent>, request_id: &str, body: serde_json::Map<String, Value>, by: By) -> ApiResult<Value> {
        let cancelled = body.get("cancelled") == Some(&Value::Bool(true));
        // A secret request is Coocoo's own, not omp's: it is declined here or answered with
        // `secrets.provide` (so the value never passes through this method).
        let secret = agent.state.lock().dialogs().any(|r| r.id == request_id && r.method == "secret");
        if secret {
            if !cancelled {
                return Err(ApiError::invalid("answer a secret request with secrets.provide"));
            }
            return self.decline_secret(agent, request_id, by);
        }
        self.answer_dialog(agent, request_id, body, by)?;
        Ok(json!({}))
    }

    /// Answer omp dialog `request_id` of `agent` with `body` (omp's reply without `type`/`id`)
    /// on behalf of `by`; returns the answer as readable text. The request is taken first, so of
    /// two answers (its own chat, a copy passed on, a managing agent) only the first goes out.
    pub(crate) fn answer_dialog(&self, agent: &Arc<Agent>, request_id: &str, mut body: serde_json::Map<String, Value>, by: By) -> ApiResult<String> {
        if self.is_kept(agent, request_id) {
            return self.answer_kept(agent, request_id, &body, by);
        }
        let cancelled = body.get("cancelled") == Some(&Value::Bool(true));
        body.insert("id".to_owned(), Value::String(request_id.to_owned()));
        let response = ExtensionUiResponse::from_value(Value::Object(body.clone())).map_err(|e| ApiError::invalid(e.to_string()))?;
        let (client, request) = {
            let mut st = agent.state.lock();
            if !st.requests.iter().any(|r| r.id == request_id) {
                return Err(ApiError::not_found(format_args!("request {request_id} (answered or withdrawn)")));
            }
            let client = st.proc.as_ref().map(|proc| proc.client.clone()).ok_or_else(|| ApiError::conflict("the agent process is not running"))?;
            let request = st.resolve_request(request_id).expect("checked above");
            (client, request)
        };
        // Queues the frame for the writer thread; does not block. It fails only once the
        // process is gone, which drops its dialogs anyway.
        let sent = client.send(&RpcInbound::ExtensionUiResponse(response)).map_err(client_error);
        self.emit_resolved(&agent.id, request_id);
        let answer = crate::relay::answer_text(&request, &body);
        let end = if cancelled { End::Dismissed(by) } else { End::Answered { answer: answer.clone(), by } };
        self.request_closed(agent, &request, end);
        self.changed(agent);
        sent?;
        Ok(answer)
    }

    async fn timeline(&self, p: TimelineParams) -> ApiResult<Value> {
        let agent = self.get(&p.id)?;
        let limit = p.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
        let live = agent.state.lock().is_live();
        let (path, tail) = {
            let tl = agent.timeline.lock();
            (tl.path().to_owned(), tl.tail())
        };
        let page = tokio::task::spawn_blocking(move || timeline::page(&path, tail, p.before, limit, live))
            .await
            .map_err(ApiError::internal)?;
        ok(page)
    }

    async fn set_model(self: &Arc<Self>, p: ModelParams) -> ApiResult<Value> {
        let agent = self.get(&p.id)?;
        if self.go_on_with(&agent, &p.model).await? {
            return ok(agent.summary());
        }
        let model = self.change_model(&agent, &p.model, "user").await?;
        let back = agent.state.lock().summary.stand_in.take().is_some_and(|s| s.instead_of == model);
        self.push_item(&agent, ItemKind::Notice, format!("{}: {model}", if back { "Back on the model that refused earlier" } else { "Model" })).await;
        self.model_chosen(&agent);
        self.changed(&agent);
        ok(agent.summary())
    }

    /// Give `agent` the model `wanted`; what omp calls it.
    pub(crate) async fn change_model(&self, agent: &Agent, wanted: &str, cause: &'static str) -> ApiResult<String> {
        let (provider, model_id) = wanted
            .split_once('/')
            .filter(|(provider, id)| !provider.is_empty() && !id.is_empty())
            .ok_or_else(|| ApiError::invalid("model must be `provider/modelId`"))?;
        let model = match agent.client() {
            Some(client) => {
                let command = SetModelCommand { provider: provider.to_owned(), model_id: model_id.to_owned(), thinking_level: None, role: None };
                let info = call(client, command)
                    .await
                    .map_err(|e| ApiError::invalid(e.message))?;
                format!("{}/{}", info.provider, info.id)
            }
            None => wanted.to_owned(),
        };
        let previous = agent.state.lock().summary.model.replace(model.clone());
        if previous.as_deref() != Some(model.as_str()) {
            self.record_model_change(agent, previous.as_deref(), &model, cause);
        }
        // The new model may lack the level of the old one.
        self.read_thinking(agent).await;
        Ok(model)
    }

    async fn set_thinking(&self, p: ThinkingParams) -> ApiResult<Value> {
        let agent = self.get(&p.id)?;
        let level = p.level.trim();
        // Without a process the level applies at the next start.
        let parsed = parse_thinking(level)?;
        if let Some(client) = agent.client() {
            call(client, SetThinkingLevelCommand { level: parsed }).await.map_err(|e| ApiError::invalid(e.message))?;
        }
        agent.state.lock().summary.thinking = Some(level.to_owned());
        self.read_thinking(&agent).await;
        self.changed(&agent);
        ok(agent.summary())
    }

    /// Take over the thinking level omp really uses: it accepts one the model lacks and goes on
    /// with another. That level, and the ones the model takes; `None` when omp cannot be asked.
    pub(crate) async fn read_thinking(&self, agent: &Agent) -> Option<(Option<String>, Vec<&'static str>)> {
        let state = call(agent.client()?, GetStateCommand {}).await.inspect_err(|err| tracing::debug!(agent = %agent.id, %err, "get_state failed")).ok()?;
        let level = state.thinking_level.map(|level| level.as_str().to_owned());
        if let Some(level) = &level {
            agent.state.lock().summary.thinking = Some(level.clone());
        }
        let accepted = state.thinking_levels.unwrap_or_default().into_iter().map(ConfiguredThinkingLevel::as_str).filter(|level| *level != "auto").collect();
        Some((level, accepted))
    }

    /// Run one RPC command on a throwaway `omp --mode rpc` process in `cwd` (for data only a
    /// process can answer while no agent runs).
    async fn one_shot<C>(&self, cwd: std::path::PathBuf, command: C) -> ApiResult<C::Output>
    where
        C: omp_rpc::Command + Send + 'static,
        C::Output: Send + 'static,
    {
        let (omp, extra) = (self.omp.clone(), self.config.extra_args.clone());
        tokio::task::spawn_blocking(move || -> ApiResult<C::Output> {
            std::fs::create_dir_all(&cwd)?;
            let mut process = std::process::Command::new(omp);
            process
                .args(["--mode", "rpc", "--no-session", "--allow-home", "--cwd"])
                .arg(&cwd)
                .args(extra)
                .current_dir(&cwd)
                .stderr(std::process::Stdio::null());
            let (client, _events) = Client::spawn(process, ClientOptions::default()).map_err(client_error)?;
            let output = client.call(&command).map_err(client_error);
            // Dropping the client tears the process group down.
            drop(client);
            output
        })
        .await
        .map_err(ApiError::internal)?
    }

    /// `agents.commands`: the agent's slash-command catalog. Comes from its omp process (kept
    /// current by `available_commands_update`); an agent that never reported one gets it from a
    /// throwaway process in its directory, since skills and custom commands depend on it.
    async fn commands(&self, id: &str) -> ApiResult<Vec<SlashCommand>> {
        let agent = self.get(id)?;
        if let Some(commands) = agent.state.lock().commands.clone() {
            return Ok(commands);
        }
        let raw = match agent.client() {
            Some(client) => call(client, GetAvailableCommandsCommand {}).await?,
            None => self.one_shot(agent.summary().cwd.into(), GetAvailableCommandsCommand {}).await?,
        };
        let commands = crate::mapper::slash_commands(raw);
        agent.state.lock().commands = Some(commands.clone());
        self.changed(&agent);
        Ok(commands)
    }

    /// `agents.models`: omp's catalog, cached for [`MODELS_TTL`] while the omp binary stays the
    /// same. After an omp update the cache is dropped, and processes still running the old binary
    /// (with its old catalog) are not asked.
    pub(crate) async fn models(&self) -> ApiResult<Vec<ModelInfo>> {
        let stamp = OmpStamp::of(&self.omp);
        let mut cache = self.models.lock().await;
        if let Some(cached) = cache.as_ref()
            && cached.at.elapsed() < MODELS_TTL
            && cached.stamp == stamp
        {
            return Ok(cached.models.clone());
        }
        // A binary that cannot be stat'ed (a bare `omp` resolved by the OS) gives no stamp; then
        // any process will do, as all of them have none.
        let live = self.agents.read().values().find_map(|a| {
            let st = a.state.lock();
            st.proc.as_ref().filter(|p| p.stamp == stamp).map(|p| p.client.clone())
        });
        let models = match live {
            Some(client) => call(client, ListModels {}).await?,
            None => self.one_shot(self.root.clone(), ListModels {}).await?,
        };
        *cache = Some(CachedModels { at: Instant::now(), stamp, models: models.clone() });
        Ok(models)
    }

    async fn usage(&self, UsageParams { provider, model }: UsageParams) -> ApiResult<ProviderUsage> {
        if !usage::valid_provider(&provider) {
            return Err(ApiError::invalid(format!("invalid provider id `{provider}`")));
        }
        let mut report = self.usage_of(&provider, usage::USAGE_TTL).await?;
        usage::mark_gating(&mut report, model.as_deref());
        Ok(report)
    }

    /// An agent's timeline file and in-memory tail, for reads over its whole timeline.
    fn timeline_source(&self, id: &str) -> ApiResult<(std::path::PathBuf, Vec<TimelineItem>)> {
        let agent = self.get(id)?;
        let tl = agent.timeline.lock();
        Ok((tl.path().to_owned(), tl.tail()))
    }

    async fn subagent_timeline(&self, p: SubagentTimelineParams) -> ApiResult<Value> {
        let agent = self.get(&p.id)?;
        // The agent's session, and the ones it left for a fresh context: their subagents are
        // still in the timeline.
        let (parents, project_id) = {
            let st = agent.state.lock();
            let parents: Vec<String> = st.summary.session_file.iter().chain(st.past_sessions.iter().rev().map(|s| &s.file)).cloned().collect();
            (parents, st.summary.project_id.clone())
        };
        if parents.is_empty() {
            return Err(ApiError::not_found(format_args!("session of agent {}", p.id)));
        }
        // omp's session files hold tool output unmasked.
        let redactor = self.project_redactor(project_id.as_deref());
        let page = tokio::task::spawn_blocking(move || {
            let requested = std::path::Path::new(&p.session_file);
            let mut resolved = parents.iter().map(|parent| transcript::resolve(std::path::Path::new(parent), requested));
            let first = resolved.next().expect("not empty");
            let file = match first {
                Ok(file) => file,
                Err(err) => resolved.find_map(Result::ok).ok_or(err)?,
            };
            let mut page = transcript::read(&file, p.live)?;
            for item in &mut page.items {
                redactor.redact_item(item);
            }
            ApiResult::Ok(page)
        })
        .await
        .map_err(ApiError::internal)??;
        ok(page)
    }

    /// `agents.image`: one image of a user message or tool result as `{ mime, data }` (base64).
    async fn image(&self, p: NameParams) -> ApiResult<Value> {
        use base64::Engine as _;
        let mime = message_image_mime(&p.name).ok_or_else(|| ApiError::invalid(format!("invalid image name `{}`", p.name)))?;
        let path = self.get(&p.id)?.dir.join(crate::image::DIR).join(&p.name);
        let bytes = tokio::fs::read(path).await?;
        Ok(json!({ "mime": mime, "data": base64::engine::general_purpose::STANDARD.encode(bytes) }))
    }

    async fn delete(&self, p: DeleteParams) -> ApiResult<Value> {
        let agent = self.get(&p.id)?;
        self.coordinator_agent_gone(&agent).await;
        self.relays_owner_gone(&agent);
        self.drop_kept(&agent);
        // Hibernate first: if removing the worktree fails, the agent stays intact and resumable.
        self.stop_process(&agent, Life::Hibernated, None).await?;
        let (project_id, worktree) = {
            let st = agent.state.lock();
            (st.summary.project_id.clone(), st.summary.worktree.clone())
        };
        if p.remove_worktree
            && let (Some(project_id), Some(worktree)) = (project_id, worktree)
        {
            self.orch()?
                .call(
                    None,
                    "git.worktreeRemove".to_owned(),
                    json!({ "projectId": project_id, "path": worktree.path, "deleteBranch": p.delete_branch }),
                )
                .await?;
        }
        {
            let _lifecycle = agent.lifecycle.lock().await;
            let (proc, _) = {
                let mut st = agent.state.lock();
                st.deleted = true;
                st.take_process(Life::Stopped)
            };
            self.agents.write().remove(&agent.id);
            self.forum_holder_gone(&agent.id);
            self.needs_agent_gone(&agent.id);
            self.reports_target_gone(&agent.id);
            let doomed = agent.clone();
            tokio::task::spawn_blocking(move || {
                drop(proc);
                let _guard = doomed.meta_write.lock();
                doomed.timeline.lock().close();
                if let Err(err) = std::fs::remove_dir_all(&doomed.dir)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    tracing::warn!(agent = %doomed.id, %err, "failed to remove agent data");
                }
            })
            .await
            .map_err(ApiError::internal)?;
        }
        self.emitter.emit(events::AGENT_REMOVED, &json!({ "id": agent.id }));
        self.record_agent(&agent, "agent.deleted", |event| event);
        self.record_ledger(&agent.summary(), Some(now_ms()));
        Ok(json!({}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_names_cannot_leave_the_image_directory() {
        assert_eq!(message_image_mime("12-0.png"), Some("image/png"));
        assert_eq!(message_image_mime("3-2.webp"), Some("image/webp"));
        assert_eq!(message_image_mime("3-s14.webp"), Some("image/webp"));
        for bad in ["../x", "a/b.png", "../1-0.png", "1-0/../../x.png", "1-0.svg", "1-0.png.png", "x-0.png", "1-.jpg", "-0.gif", "10.png", "1-0", "", "1-s.png", "1-ss0.png", "s1-0.png"] {
            assert_eq!(message_image_mime(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_model_newer_than_the_client_does_not_hide_the_others() {
        use omp_rpc::Command;
        let data = json!({ "models": [
            { "provider": "anthropic", "id": "claude", "name": "Claude", "contextWindow": 1_000_000, "reasoning": true, "api": "x", "cost": {} },
            { "provider": "openai-codex", "id": "astra", "name": "", "contextWindow": null, "reasoning": true,
              "thinking": { "mode": "effort", "efforts": ["low", "persistent"] } },
            { "provider": "broken" },
        ]});
        let models = ListModels::decode(Some(data)).unwrap();
        let got: Vec<_> = models.iter().map(|m| (m.id.as_str(), m.name.as_deref(), m.context_window, m.reasoning)).collect();
        assert_eq!(got, [("claude", Some("Claude"), Some(1_000_000), true), ("astra", None, None, true)]);
    }

    /// A fake omp whose `get_available_models` names `model`; every process it starts appends a
    /// line to `starts` next to it. Replaced the way an update does it (new file, renamed over).
    #[cfg(unix)]
    fn fake_omp(dir: &std::path::Path, model: &str) -> std::path::PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let script = format!(
            r#"#!/bin/sh
echo x >> "{starts}"
echo '{{"type":"ready"}}'
while read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
  echo '{{"type":"response","command":"get_available_models","success":true,"id":"'"$id"'","data":{{"models":[{{"provider":"p","id":"{model}"}}]}}}}'
done
"#,
            starts = dir.join("starts").display()
        );
        let (tmp, omp) = (dir.join("omp.new"), dir.join("omp"));
        std::fs::write(&tmp, script).unwrap();
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::fs::rename(&tmp, &omp).unwrap();
        omp
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn an_omp_update_drops_the_cached_models_and_skips_old_processes() {
        use coocoo_proto::{Emitter, Paths};
        let root = std::env::temp_dir().join(format!("coocoo-models-{}", new_id()));
        std::fs::create_dir_all(&root).unwrap();
        let omp = fake_omp(&root, "old");
        let config = crate::AgentsConfig { omp_path: Some(omp.to_string_lossy().into_owned()), ..Default::default() };
        let agents = Agents::new(Emitter::new("h", 16), &Paths::under(root.join("home")), config);
        let starts = || std::fs::read_to_string(root.join("starts")).unwrap_or_default().lines().count();
        let ids = |models: Vec<ModelInfo>| models.into_iter().map(|m| m.id).collect::<Vec<_>>();

        // An agent process of the current binary answers, and the answer is cached.
        let mut process = std::process::Command::new(&omp);
        process.stderr(std::process::Stdio::null());
        let (client, _events) = Client::spawn(process, ClientOptions::default()).unwrap();
        let mut state = State::new(crate::state::tests::summary(AgentStatus::Idle), Life::Live);
        state.proc = Some(crate::state::Proc { client: Arc::new(client), pid: 0, redactor: Arc::default(), stamp: OmpStamp::of(&omp), _cgroup: None });
        let agent = Arc::new(Agent::new(root.join("a"), state));
        agents.agents.write().insert("a".into(), agent);
        assert_eq!(ids(agents.models().await.unwrap()), ["old"]);
        assert_eq!(ids(agents.models().await.unwrap()), ["old"]);
        assert_eq!(starts(), 1, "the live process answers, then the cache");

        // After the update neither the cache nor the process of the old binary is used.
        fake_omp(&root, "newer");
        assert_eq!(ids(agents.models().await.unwrap()), ["newer"]);
        assert_eq!(starts(), 2, "a one-shot process of the new binary");
        assert_eq!(ids(agents.models().await.unwrap()), ["newer"]);
        assert_eq!(starts(), 2, "cached again");

        drop(agents);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn ui_responses_decode() {
        for (body, expect) in [
            (json!({ "value": "b" }), "value"),
            (json!({ "confirmed": true }), "confirmed"),
            (json!({ "cancelled": true }), "cancelled"),
            (json!({ "answers": [{ "id": "q", "selectedOptions": ["A"] }] }), "answers"),
        ] {
            let mut body = body;
            body["id"] = json!("ui1");
            let response = ExtensionUiResponse::from_value(body).unwrap();
            let wire = serde_json::to_value(RpcInbound::ExtensionUiResponse(response)).unwrap();
            assert_eq!(wire["type"], "extension_ui_response");
            assert_eq!(wire["id"], "ui1");
            assert!(wire.get(expect).is_some(), "{wire}");
        }
    }
}
