//! A model that refuses to answer: the safety filter of its provider stopped the request, before any
//! output or in the middle of it. The rules are in `docs/PROTOCOL.md`, “Refusals”.
//!
//! - omp reports it as a failed message ([`crate::mapper::Refused`]). When the turn ends with it the
//!   agent has `AgentSummary.refused`: it stands still, and its turn is not over for whoever waits
//!   for it ([`Agents::report_refused`]).
//! - Until a model has answered again, only the user's messages reach the agent. All others wait in
//!   its outbox ([`crate::outbox::Outgoing::waits`]), as each would be refused again.
//! - Another model goes on with the very same conversation ([`Agents::go_on_with`]). Coocoo changes
//!   nothing in it and never hides that it does this: the other model has rules of its own. When it
//!   refuses too, the agent stays where it is.
//! - By itself Coocoo does so only where the user allowed it ([`RefusalChoice::auto`]), once, and only
//!   when the refused answer had no output yet. omp's own `retry.fallbackChains` cannot stand in for
//!   this: `retry.fallbackOn` tells usage limits from all other errors, not refusals from an overload.
//! - The model stays, as the refused message stays in the context. With a fresh context the agent is
//!   back on the one it had ([`crate::state::State::leave_session`]).

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use coocoo_proto::error::{ok, params};
use coocoo_proto::util::{now_ms, read_json, write_json_atomic};
use coocoo_proto::{AgentRefusal, ApiError, ApiResult, ItemKind, ModelInfo, NextModel, RefusalChoice, RefusalSettings, StandIn};
use omp_rpc::{ImageContent, LitImage};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::Value;

use crate::Agents;
use crate::mapper::Refused;
use crate::state::{Agent, Delivery, PendingPrompt, State};

/// Why a scheduled run or a round did not begin.
pub(crate) const RUN_SKIPPED: &str = "the agent's model refused its latest turn; it waits for your decision";
/// Ends what an agent is told of the refusal of another one.
pub(crate) const FOR_AGENTS: &str = "It stands still, and messages for it wait. The user decides in its chat whether it goes on with another model: tell them. Its final answer is reported once it is done. Do not reword the task to get past the filter, and do not hand the same work to another agent for that.";
/// When omp has nothing to retry.
const GO_ON: &str = "The model you ran on before refused to go on with your turn, and you are another one that takes over. Go on where it left off, by your own rules. What was done before counts: do not repeat finished tool calls.";

pub(crate) struct Refusals {
    file: PathBuf,
    settings: Mutex<RefusalSettings>,
}

impl Refusals {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("refusals.json");
        let settings = read_json(&file).unwrap_or_else(|err| {
            tracing::warn!(file = %file.display(), %err, "unreadable");
            None
        });
        Self { settings: Mutex::new(settings.unwrap_or_default()), file }
    }

    /// What the user chose for `project`, else for the host.
    fn choice(&self, project: Option<&str>) -> RefusalChoice {
        let settings = self.settings.lock();
        project.and_then(|id| settings.projects.get(id)).unwrap_or(&settings.host).clone()
    }
}

/// `Claude Opus 5.6` for `anthropic/claude-opus-5-6`; the id of any other model.
fn model_name(model: &str) -> String {
    let id = model.split_once('/').map_or(model, |(_, id)| id);
    let Some(rest) = id.strip_prefix("claude-") else { return id.to_owned() };
    let mut name = "Claude".to_owned();
    let mut number = false;
    // A date at the end is no part of the name.
    for part in rest.split('-').filter(|p| p.len() < 8 || !p.bytes().all(|b| b.is_ascii_digit())) {
        let digits = part.bytes().all(|b| b.is_ascii_digit());
        name.push(if digits && number { '.' } else { ' ' });
        let mut chars = part.chars();
        name.extend(chars.next().map(|c| c.to_ascii_uppercase()));
        name.push_str(chars.as_str());
        number = digits;
    }
    name
}

/// What stopped it, for people.
fn cause(category: Option<&str>) -> String {
    let area = match category {
        None => return "a safety filter of its provider stopped it".to_owned(),
        Some("reasoning_extraction") => return "its provider's filter found that it was asked to write out its internal reasoning".to_owned(),
        Some("cyber") => "cybersecurity",
        Some("bio") => "biology",
        Some("cryptanalysis") => "breaking cryptography",
        Some("frontier_llm") => "the development of AI models",
        Some("general_harms") => "harm in general",
        Some(other) => return format!("its provider's safety filter “{}” stopped it", other.replace('_', " ")),
    };
    format!("its provider's safety filter for {area} stopped it")
}

/// The refusal in a sentence or two, for the chat, the agent's `error` and reports.
fn said(refusal: &AgentRefusal) -> String {
    let too = if refusal.again { " as well" } else { "" };
    format!("{} refused to answer{too}: {}. This can also happen to harmless work.", model_name(&refusal.model), cause(refusal.category.as_deref()))
}

/// The models of the same provider that Anthropic names for a request `model` refused, the one to
/// take first in front. From “Permitted fallback models” and “Refusal categories” in
/// <https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback>; newer models are
/// not known here and get no suggestion.
fn named_by_provider(id: &str, category: Option<&str>) -> Vec<&'static str> {
    let mut models = match id {
        "claude-fable-5-2" => vec!["claude-fable-5-1", "claude-opus-5", "claude-opus-4-8"],
        "claude-fable-5-1" | "claude-fable-5" => vec!["claude-opus-5", "claude-opus-4-8"],
        "claude-opus-5-6" => vec!["claude-opus-5-5", "claude-opus-5", "claude-opus-4-8"],
        "claude-opus-5-5" => vec!["claude-opus-5", "claude-opus-4-8"],
        "claude-opus-5" => vec!["claude-opus-4-8"],
        "claude-sonnet-5-6" => vec!["claude-sonnet-5-5", "claude-sonnet-5"],
        "claude-sonnet-5-5" => vec!["claude-sonnet-5"],
        _ => Vec::new(),
    };
    match category {
        // The prompt has to change, or no model is meant to take over.
        Some("reasoning_extraction" | "general_harms") => models.clear(),
        // The next older one refuses less of this.
        Some("bio" | "cryptanalysis") => {}
        // The next older one has the same filter; the oldest is the likeliest to answer.
        _ => models.reverse(),
    }
    models
}

fn full(model: &ModelInfo) -> String {
    format!("{}/{}", model.provider, model.id)
}

fn provider(model: &str) -> &str {
    model.split_once('/').map_or(model, |(provider, _)| provider)
}

/// The model to go on with after `refusal`: the user's choice, else one of the same provider.
/// `before`: the model that had refused before that one.
fn pick<'a>(models: &'a [ModelInfo], refusal: &AgentRefusal, before: Option<&str>, chosen: Option<&str>) -> Option<&'a ModelInfo> {
    let find = |wanted: &str| models.iter().find(|m| m.provider == provider(wanted) && wanted.split_once('/').is_some_and(|(_, id)| id == m.id));
    if let Some(chosen) = chosen.filter(|m| *m != refusal.model && Some(*m) != before) {
        return find(chosen);
    }
    if refusal.again {
        return None;
    }
    let (provider, id) = refusal.model.split_once('/')?;
    named_by_provider(id, refusal.category.as_deref()).into_iter().find_map(|id| find(&format!("{provider}/{id}")))
}

/// Whether a chat of `tokens` fits into `model`, with room for the answer; why not. omp would send
/// it all the same, and the request would fail.
fn fits(model: &ModelInfo, tokens: Option<u64>) -> Result<(), String> {
    let (Some(tokens), Some(window)) = (tokens, model.context_window) else { return Ok(()) };
    if tokens <= window / 10 * 9 {
        return Ok(());
    }
    let k = |n: u64| format!("{}k", n / 1000);
    let name = model.name.clone().unwrap_or_else(|| model_name(&full(model)));
    Err(format!("the chat is too long for {name}: {} tokens, and it reads {} at most. Choose a model that reads more, or write a message with “Fresh start”, which begins with a short note instead of the whole chat", k(tokens), k(window)))
}

impl State {
    /// The agent goes on after a refusal: what waited may go out. `false`: there was none.
    pub(crate) fn refusal_over(&mut self) -> bool {
        self.outbox.no_wait();
        let over = self.summary.refused.take().is_some();
        if over {
            self.sync();
        }
        over
    }

    /// The refusal the agent stands still at.
    fn refused_now(&self) -> Option<AgentRefusal> {
        self.summary.refused.clone().filter(|_| !self.busy() && !self.continues && self.summary.paused.is_none())
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct SettingsParams {
    project_id: Option<String>,
    /// Without it nothing changes.
    choice: Option<RefusalChoice>,
    /// The project goes by the host's choice again.
    #[serde(default)]
    inherit: bool,
}

impl Agents {
    pub(crate) async fn refusal_method(&self, method: &str, p: Value) -> ApiResult<Value> {
        if method != "refusals.settings" {
            return Err(ApiError::unknown_method(method));
        }
        let p: SettingsParams = if p.is_null() { SettingsParams { project_id: None, choice: None, inherit: false } } else { params(p)? };
        if p.choice.is_some() || p.inherit {
            // Where the user's chats go is not an agent's to say.
            self.refuse_agent("choosing what happens after a refusal")?;
            if let Some(model) = p.choice.as_ref().and_then(|c| c.model.as_deref())
                && !self.models().await?.iter().any(|m| full(m) == model)
            {
                return Err(ApiError::invalid(format!("this host has no model `{model}`")));
            }
            let mut settings = self.refusals.settings.lock();
            let mut new = settings.clone();
            match (p.project_id, p.choice) {
                (Some(id), Some(choice)) => drop(new.projects.insert(id, choice)),
                (Some(id), None) => drop(new.projects.remove(&id)),
                (None, Some(choice)) => new.host = choice,
                (None, None) => return Err(ApiError::invalid("`inherit` needs a `projectId`")),
            }
            write_json_atomic(&self.refusals.file, &new)?;
            *settings = new;
        }
        ok(self.refusals.settings.lock().clone())
    }

    /// `agent`'s turn, or a part of it, ended with a refusal; what its error says. On its event
    /// thread, before the state counts that as ended.
    pub(crate) fn refused(&self, agent: &Arc<Agent>, seen: Refused) -> String {
        let (refusal, auto) = {
            let mut st = agent.state.lock();
            let refusal = AgentRefusal {
                model: st.summary.model.clone().unwrap_or_default(),
                category: seen.category,
                explanation: seen.explanation,
                at: now_ms(),
                again: st.summary.stand_in.is_some(),
                next: None,
                obstacle: None,
            };
            let auto = seen.clean
                && !refusal.again
                && refusal.category.as_deref() != Some("reasoning_extraction")
                && st.outstanding <= 1
                && self.refusals.choice(st.summary.project_id.as_deref()).auto;
            st.summary.refused = Some(refusal.clone());
            (st.continues, st.answered, st.stretch) = (auto, None, None);
            if !auto {
                st.summary.error = Some(said(&refusal));
            }
            st.sync();
            (refusal, auto)
        };
        tracing::info!(agent = %agent.id, model = refusal.model, category = refusal.category, auto, "refused by the model");
        self.record_agent(agent, "refusal", |event| {
            event.meta("model", refusal.model.as_str()).meta("category", refusal.category.as_deref().unwrap_or("none")).meta("again", refusal.again).meta("auto", auto)
        });
        let said = said(&refusal);
        self.push_item_blocking(agent, ItemKind::Notice, said.clone());
        said
    }

    /// The turn of `agent` is over with a refusal: it goes on by itself, or needs the user.
    pub(crate) fn refusal_stands(&self, agent: &Arc<Agent>) {
        let Some(me) = self.me.upgrade() else { return };
        let auto = {
            let mut st = agent.state.lock();
            let Some(said) = st.summary.refused.as_ref().map(said) else { return };
            if !st.continues {
                st.summary.error.get_or_insert(said);
            }
            st.continues
        };
        let agent = agent.clone();
        self.handle().spawn(async move {
            if !auto {
                return me.needs_decision(&agent).await;
            }
            if me.draining.load(Ordering::Acquire) {
                agent.state.lock().goes_on_after_restart();
                return me.changed(&agent);
            }
            // How long the chat is by now.
            me.refresh(&agent, false).await;
            let Err(why) = me.go_on_by_itself(&agent).await else { return };
            tracing::warn!(agent = %agent.id, why, "did not go on by itself after a refusal");
            {
                let mut st = agent.state.lock();
                st.continues = false;
                if st.busy() {
                    // The user was faster.
                    return st.sync();
                }
                if let Some(refusal) = &mut st.summary.refused {
                    refusal.obstacle = Some(why.clone());
                }
                st.sync();
            }
            me.push_item(&agent, ItemKind::Notice, format!("The agent did not go on by itself with another model: {why}.")).await;
            me.needs_decision(&agent).await;
        });
    }

    /// Offer a model to go on with, and tell whoever waits for `agent`.
    async fn needs_decision(self: &Arc<Self>, agent: &Arc<Agent>) {
        self.changed(agent);
        let why = agent.state.lock().summary.refused.as_ref().map(said);
        if let Some(why) = why {
            let (me, target) = (self.clone(), agent.clone());
            let _ = tokio::task::spawn_blocking(move || me.report_refused(&target, &why)).await;
        }
        let next = match self.next_model(agent).await {
            Ok(next) => next.map(|m| NextModel {
                model: full(&m),
                name: m.name.clone().unwrap_or_else(|| model_name(&full(&m))),
                blind: !m.input.is_empty() && !m.input.iter().any(|i| i == "image"),
            }),
            Err(err) => {
                tracing::warn!(agent = %agent.id, %err, "no models to offer after a refusal");
                None
            }
        };
        if let Some(refusal) = &mut agent.state.lock().summary.refused {
            refusal.next = next;
        }
        self.changed(agent);
    }

    async fn next_model(&self, agent: &Agent) -> ApiResult<Option<ModelInfo>> {
        let models = self.models().await?;
        let st = agent.state.lock();
        let Some(refusal) = &st.summary.refused else { return Ok(None) };
        let choice = self.refusals.choice(st.summary.project_id.as_deref());
        let before = st.summary.stand_in.as_ref().map(|s| s.instead_of.as_str());
        Ok(pick(&models, refusal, before, choice.model.as_deref()).cloned())
    }

    /// `Err`: why not.
    async fn go_on_by_itself(self: &Arc<Self>, agent: &Arc<Agent>) -> Result<(), String> {
        let next = self.next_model(agent).await.map_err(|err| err.message)?;
        let next = next.ok_or("this host has no model for that")?;
        let (refusal, tokens) = {
            let st = agent.state.lock();
            if st.busy() {
                return Err("another message came first".to_owned());
            }
            (st.summary.refused.clone().ok_or("the refusal is settled")?, st.summary.context_tokens)
        };
        fits(&next, tokens)?;
        let model = self.change_model(agent, &full(&next), "refusal").await.map_err(|err| err.message)?;
        self.take_over(agent, &refusal, &model, true).await;
        Ok(())
    }

    /// The user gives `agent`, which stands still at a refusal, `model`: it goes on with it. `false`:
    /// it does not stand still, or this is the model that refused.
    pub(crate) async fn go_on_with(self: &Arc<Self>, agent: &Arc<Agent>, model: &str) -> ApiResult<bool> {
        let (refusal, tokens) = {
            let st = agent.state.lock();
            let Some(refusal) = st.refused_now().filter(|r| r.model != model) else { return Ok(false) };
            (refusal, st.summary.context_tokens)
        };
        self.refuse_agent("letting a refused agent go on with another model")?;
        self.refuse_while_draining()?;
        if let Some(info) = self.models().await?.iter().find(|m| full(m) == model) {
            fits(info, tokens).map_err(ApiError::conflict)?;
        }
        let model = self.change_model(agent, model, "refusal").await?;
        self.take_over(agent, &refusal, &model, false).await;
        Ok(true)
    }

    /// `agent` has `model` now: say so in its chat, and have it go on with the refused turn.
    async fn take_over(self: &Arc<Self>, agent: &Arc<Agent>, refusal: &AgentRefusal, model: &str, auto: bool) {
        let first = {
            let mut st = agent.state.lock();
            let first = st.summary.stand_in.take().map_or_else(|| refusal.model.clone(), |s| s.instead_of);
            if first != model {
                st.summary.stand_in = Some(StandIn { instead_of: first.clone(), since: now_ms(), auto });
            }
            st.continues = true;
            st.sync();
            first
        };
        let mut text = format!("{} goes on{}", model_name(model), if auto { " by itself, as you set it up" } else { "" });
        if provider(model) != provider(&refusal.model) {
            text.push_str(&format!(". The whole chat goes to its provider, {}", provider(model)));
        }
        if first != model {
            text.push_str(&format!(". The agent is back on {} with its next fresh context, or when you choose it", model_name(&first)));
        }
        text.push('.');
        self.push_item(agent, ItemKind::Notice, text).await;
        self.changed(agent);
        let (me, agent) = (self.clone(), agent.clone());
        self.handle().spawn(async move {
            let _sending = agent.sending.lock().await;
            if me.draining.load(Ordering::Acquire) {
                agent.state.lock().goes_on_after_restart();
                return me.changed(&agent);
            }
            if let Some(again) = me.lost_turn(&agent) {
                let mut st = agent.state.lock();
                st.begin_prompt();
                st.outbox.push(PendingPrompt { goes_on: true, ..again }, true);
            } else {
                // A failed start is reported there.
                let Ok(client) = me.ensure_live(&agent).await else { return };
                me.retry_turn(&agent, client, PendingPrompt::new(GO_ON.to_owned(), None, Delivery::FollowUp)).await;
            }
            if agent.state.lock().outbox.unsent() {
                me.start_and_send(&agent).await;
            }
            {
                let mut st = agent.state.lock();
                if !st.busy() {
                    st.continues = false;
                    st.sync();
                }
            }
            me.changed(&agent);
        });
    }

    /// omp writes a session down with its first answer or tool call. When the very first turn was refused and the
    /// process is gone, so is the message: that one again, and the handoff note before it.
    fn lost_turn(&self, agent: &Agent) -> Option<PendingPrompt> {
        {
            let mut st = agent.state.lock();
            if st.proc.is_some() || st.summary.session_file.as_ref().is_none_or(|file| Path::new(file).is_file()) {
                return None;
            }
            st.summary.session_file = None;
        }
        let (item, note) = {
            let mut timeline = agent.timeline.lock();
            (timeline.last(ItemKind::User)?.clone(), timeline.last(ItemKind::ContextCut).and_then(|cut| cut.text.clone()))
        };
        if let Some(note) = note.filter(|note| !note.is_empty()) {
            agent.state.lock().handoff.get_or_insert(note);
        }
        let image = |image: &coocoo_proto::TimelineImage| {
            use base64::Engine as _;
            let bytes = std::fs::read(agent.dir.join(crate::image::DIR).join(&image.name)).ok()?;
            let data = base64::engine::general_purpose::STANDARD.encode(bytes);
            Some(ImageContent { r#type: Some(LitImage), data: Some(data), mime_type: Some(image.mime.clone()), ..ImageContent::default() })
        };
        let images: Vec<ImageContent> = item.images.iter().filter_map(image).collect();
        Some(PendingPrompt::new(item.text.unwrap_or_default(), (!images.is_empty()).then_some(images), Delivery::FollowUp))
    }

    /// After `agent` left its session: its chat says that it is back on the model that had refused.
    pub(crate) async fn note_back(&self, agent: &Arc<Agent>, stand_in: Option<StandIn>) {
        if let Some(stand_in) = stand_in {
            self.record_model_change(agent, None, &stand_in.instead_of, "refusal");
            self.push_item(agent, ItemKind::Notice, format!("Back on {}: the context is fresh.", model_name(&stand_in.instead_of))).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn model(name: &str, window: u64) -> ModelInfo {
        let (provider, id) = name.split_once('/').unwrap();
        ModelInfo { provider: provider.into(), id: id.into(), name: None, context_window: Some(window), reasoning: true, input: Vec::new() }
    }

    fn refusal(model: &str, category: Option<&str>, again: bool) -> AgentRefusal {
        AgentRefusal { model: model.into(), category: category.map(str::to_owned), explanation: None, at: 0, again, next: None, obstacle: None }
    }

    #[test]
    fn the_same_provider_comes_first_and_the_users_choice_before_it() {
        let models: Vec<ModelInfo> = ["anthropic/claude-opus-5-6", "anthropic/claude-opus-5-5", "anthropic/claude-opus-5", "anthropic/claude-opus-4-8", "own/pro"].map(|m| model(m, 1)).into();
        let next = |category: &str, again: bool, before: Option<&str>, chosen: Option<&str>| {
            pick(&models, &refusal("anthropic/claude-opus-5-6", Some(category), again), before, chosen).map(full)
        };
        assert_eq!(next("cyber", false, None, None).as_deref(), Some("anthropic/claude-opus-4-8"));
        assert_eq!(next("bio", false, None, None).as_deref(), Some("anthropic/claude-opus-5-5"));
        assert_eq!(next("reasoning_extraction", false, None, None), None);
        assert_eq!(next("cyber", false, None, Some("own/pro")).as_deref(), Some("own/pro"));
        assert_eq!(next("cyber", false, None, Some("own/gone")), None, "never another one than the user chose");
        assert_eq!(next("cyber", false, None, Some("anthropic/claude-opus-5-6")).as_deref(), Some("anthropic/claude-opus-4-8"), "that one just refused");
        // The model that took over refused too.
        assert_eq!(next("cyber", true, Some("anthropic/claude-fable-5"), None), None);
        assert_eq!(next("cyber", true, Some("anthropic/claude-fable-5"), Some("own/pro")).as_deref(), Some("own/pro"));
        assert_eq!(next("cyber", true, Some("own/pro"), Some("own/pro")), None);
        assert!(pick(&models, &refusal("own/pro", None, false), None, None).is_none());
    }

    #[test]
    fn a_chat_has_to_fit() {
        assert!(fits(&model("own/pro", 512_000), Some(400_000)).is_ok());
        assert!(fits(&model("own/pro", 512_000), None).is_ok());
        let why = fits(&model("own/pro", 512_000), Some(620_500)).unwrap_err();
        assert!(why.contains("620k tokens, and it reads 512k at most"), "{why}");
        assert!(fits(&model("own/pro", 512_000), Some(500_000)).is_err(), "no room for an answer");
    }

    #[test]
    fn names_and_causes_are_for_people() {
        assert_eq!(model_name("anthropic/claude-opus-5-6"), "Claude Opus 5.6");
        assert_eq!(model_name("anthropic/claude-haiku-4-5-20251001"), "Claude Haiku 4.5");
        assert_eq!(model_name("anthropic/claude-sonnet-5"), "Claude Sonnet 5");
        assert_eq!(model_name("own/coding-pro"), "coding-pro");
        let said = said(&refusal("anthropic/claude-opus-5-6", Some("cyber"), false));
        assert_eq!(said, "Claude Opus 5.6 refused to answer: its provider's safety filter for cybersecurity stopped it. This can also happen to harmless work.");
        assert!(cause(Some("new_area")).contains("“new area”"));
    }
}
