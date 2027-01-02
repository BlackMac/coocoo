//! The Feed (`feed.*`): what is finished in the projects, told by the agents that did it.
//!
//! - An agent leaves an entry when its work is committed: a post (`feature`) for something the user
//!   can do now, a line (`small`) for a fix. No model runs for it.
//! - It waits, seen by nobody, until the project's [`FeedRule`] is met. The daemon finds that out
//!   itself ([`Agents::check_feed`], with `git.landed`), also when the agent is long gone. When its
//!   pull request is closed without a merge, it goes.
//! - Each host keeps the entries of its own projects in `<data_dir>/feed/`: `entries/<id>.json`,
//!   `images/<id>/`, and `settings.json` (rules, the user's latest visit). Clients put the hosts
//!   side by side.
//! - It belongs to the project in whose folder it was made; the user can move it ([`place`]).
//! - The user comments on what is shown, and the project's coordinator answers there ([`comments`]).

mod comments;
mod picture;
mod place;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use coocoo_proto::error::{ok, params};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::insights::{Actor, InsightEvent, current_origin, current_peer};
use coocoo_proto::util::{new_id, now_ms, read_json, write_json_atomic};
use coocoo_proto::{AgentRef, ApiError, ApiResult, CardColumn, FeedComment, FeedEntry, FeedImage, FeedKind, FeedPage, FeedProject, FeedRelease, FeedReply, FeedRule, FeedTable, FeedVisit, Landing, Project, events};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::task::JoinSet;

use crate::Agents;
use crate::improver::{limit, load_all};
use crate::needs::{clean_pr, one_line};
use self::place::Writer;
use crate::state::Agent;

const DAY_MS: i64 = 86_400_000;
/// Characters.
const MAX_TITLE: usize = 80;
const MAX_LINE: usize = 140;
const MAX_TEXT: usize = 600;
const MAX_CELL: usize = 80;
const MAX_COLUMNS: usize = 4;
const MAX_ROWS: usize = 8;
const MAX_IMAGES: usize = 3;
const MAX_CHECKED: usize = 300;
/// An entry that never got anywhere goes after this.
const WAIT_MS: i64 = 90 * DAY_MS;
/// So long after it appeared, an entry is looked at for being reverted.
const REVERT_MS: i64 = 30 * DAY_MS;
/// A project whose latest release is older than this does not live by releases.
const RELEASING_MS: i64 = 45 * DAY_MS;
/// How long what is known about a repository's releases holds.
const SUGGESTION_MS: i64 = 3_600_000;
const CHECK_EVERY: Duration = Duration::from_secs(15 * 60);
/// The first look after a start.
const CHECK_FIRST: Duration = Duration::from_secs(20);
/// How long an agent that adds something waits for the first look.
const LOOK_AT_ONCE: Duration = Duration::from_secs(15);
/// How long somebody who sets up the Feed waits for GitHub.
const ASK_GITHUB: Duration = Duration::from_secs(10);
/// When somebody opens the Feed.
const CHECK_AT_MOST: Duration = Duration::from_secs(60);
/// Every so many looks also at what appeared already.
const REVERTS_EVERY: u32 = 4;

/// Added to the system prompt of every agent, so short.
pub(crate) const SYSTEM_APPENDIX: &str = "When committed work of yours changes something for the user, tell their Feed once with `coocoo_feed` (or `feed` of `kanban_done`): a `feature` for what they could not do before or what is clearly different, a `small` line for a fix or polish, nothing for internal work. \
Coocoo shows it only when it is merged, released or live. Write it for somebody who knows the project but not its code, and claim only what you checked.";

/// Where an entry comes from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Source {
    #[serde(skip_serializing_if = "Option::is_none")]
    agent: Option<AgentRef>,
    /// The commit that completes it. `None`: not in git.
    #[serde(skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    /// Its branch, if that is not the main one.
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    card: Option<String>,
    /// What brought it into the main branch.
    #[serde(skip_serializing_if = "Option::is_none")]
    landed: Option<String>,
    /// The project it was made in, when the user moved it to another.
    #[serde(skip_serializing_if = "Option::is_none")]
    project: Option<String>,
    /// Taken back because it was reverted, not by an agent.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    reverted: bool,
}

/// `entries/<id>.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    #[serde(flatten)]
    entry: FeedEntry,
    /// Seen by nobody yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    waiting: bool,
    #[serde(default)]
    source: Source,
    /// Comments that are not in an agent's outbox yet.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    handing: Vec<String>,
}

impl Stored {
    /// The project whose repository has its commit, and whose agents may change it besides its author.
    fn made_in(&self) -> &str {
        self.source.project.as_deref().unwrap_or(&self.entry.project_id)
    }
}

/// What Coocoo takes for a project by itself.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Suggestion {
    rule: FeedRule,
    why: String,
    at: i64,
}

/// What an agent put live.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Live {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    commit: Option<String>,
    at: i64,
    /// How it was checked.
    checked: String,
}

/// `settings.json`.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Settings {
    #[serde(skip_serializing_if = "Option::is_none")]
    visit: Option<FeedVisit>,
    /// By project, where the user chose another one than Coocoo suggests.
    rules: BTreeMap<String, FeedRule>,
    suggestions: BTreeMap<String, Suggestion>,
    live: BTreeMap<String, Live>,
}

pub(crate) struct Feed {
    dir: PathBuf,
    entries: BTreeMap<String, Stored>,
    settings: Settings,
    checked: Option<Instant>,
}

impl Feed {
    pub(crate) fn load(data_dir: &Path, host_id: &str) -> Self {
        let dir = data_dir.join("feed");
        let settings = read_json(&dir.join("settings.json")).unwrap_or_else(|err| {
            tracing::warn!(dir = %dir.display(), %err, "unreadable settings of the Feed");
            None
        });
        let mut entries = load_all(&dir.join("entries"), |s: &Stored| &s.entry.id);
        for stored in entries.values_mut() {
            stored.entry.host_id = host_id.to_owned();
        }
        Self { dir, entries, settings: settings.unwrap_or_default(), checked: None }
    }

    fn put(&mut self, stored: Stored) -> ApiResult<()> {
        write_json_atomic(&self.dir.join("entries").join(format!("{}.json", stored.entry.id)), &stored)?;
        self.entries.insert(stored.entry.id.clone(), stored);
        Ok(())
    }

    fn remove(&mut self, id: &str) -> ApiResult<()> {
        let gone = |r: std::io::Result<()>| match r {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(ApiError::from(err)),
            _ => Ok(()),
        };
        gone(std::fs::remove_file(self.dir.join("entries").join(format!("{id}.json"))))?;
        gone(std::fs::remove_dir_all(self.dir.join("images").join(id)))?;
        self.entries.remove(id);
        Ok(())
    }

    fn save_settings(&mut self, change: impl FnOnce(&mut Settings)) -> ApiResult<()> {
        let mut settings = self.settings.clone();
        change(&mut settings);
        write_json_atomic(&self.dir.join("settings.json"), &settings)?;
        self.settings = settings;
        Ok(())
    }

    /// What is there, the latest first.
    fn shown(&self) -> Vec<&FeedEntry> {
        let mut all: Vec<&FeedEntry> = self.entries.values().filter(|s| !s.waiting).map(|s| &s.entry).collect();
        all.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.id.cmp(&a.id)));
        all
    }

    fn unseen(&self) -> usize {
        self.shown().iter().filter(|e| e.kind == FeedKind::Feature && e.seen_at.is_none() && e.taken_back_at.is_none()).count()
    }

    /// Answers to comments the user has not seen.
    fn unseen_replies(&self) -> usize {
        self.entries.values().flat_map(|s| replies(&s.entry)).filter(|r| r.seen_at.is_none()).count()
    }

    fn page(&self, limit: usize, now: i64) -> FeedPage {
        let all = self.shown();
        let is_new = |seen_at| FeedVisit::is_new(self.settings.visit, seen_at, now);
        let answered = |e: &FeedEntry| replies(e).any(|r| is_new(r.seen_at));
        let entries: Vec<FeedEntry> = all.iter().enumerate().filter(|(i, e)| *i < limit || answered(e)).map(|(_, e)| (*e).clone()).collect();
        let new = entries.iter().flat_map(|e| [(&e.id, e.seen_at)].into_iter().chain(replies(e).map(|r| (&r.id, r.seen_at)))).filter(|(_, seen_at)| is_new(*seen_at)).map(|(id, _)| id.clone()).collect();
        FeedPage { older: all.len() - entries.len(), entries, new, unseen: self.unseen(), replies: self.unseen_replies(), to: BTreeMap::new(), moves: true }
    }

    /// An entry `writer` may change: its own, or one made in the project it works in or is listed under.
    /// That the user moved one to a project gives nobody there that right.
    fn entry_of(&self, writer: &Writer, id: &str) -> ApiResult<Stored> {
        let stored = self.entries.get(id).ok_or_else(|| ApiError::not_found(format_args!("entry {id} of your project's Feed")))?;
        if writer.wrote(stored) || [&writer.project, &writer.listed].iter().any(|p| *p == stored.made_in()) {
            return Ok(stored.clone());
        }
        if stored.entry.project_id == writer.project {
            return Err(ApiError::new("forbidden", "the user moved that entry here from another project: only the agent that wrote it and those of that project change it"));
        }
        Err(ApiError::not_found(format_args!("entry {id} of your project's Feed")))
    }

    fn see(&mut self, ids: &[String], now: i64) -> ApiResult<bool> {
        self.save_settings(|s| s.visit = Some(FeedVisit::look(s.visit, now)))?;
        let unseen = |e: &FeedEntry| e.seen_at.is_none() || replies(e).any(|r| r.seen_at.is_none());
        let new: Vec<Stored> = ids.iter().filter_map(|id| self.entries.get(id)).filter(|s| !s.waiting && unseen(&s.entry)).cloned().collect();
        let any = !new.is_empty();
        for mut stored in new {
            stored.entry.seen_at.get_or_insert(now);
            for reply in stored.entry.comments.iter_mut().flat_map(|c| &mut c.replies) {
                reply.seen_at.get_or_insert(now);
            }
            self.put(stored)?;
        }
        Ok(any)
    }

    /// The rule of a project, `None` while GitHub was never asked about it.
    fn rule(&self, project_id: &str) -> Option<FeedRule> {
        self.settings.rules.get(project_id).copied().or_else(|| Some(self.settings.suggestions.get(project_id)?.rule))
    }

    /// The entry about the same as a new one: the same words, or, for a post, the same card, pull
    /// request or branch.
    fn like(&self, new: &Stored) -> Option<(&Stored, bool)> {
        let title = new.entry.title.to_lowercase();
        // One the user moved away is still the same matter.
        let ours = || self.entries.values().filter(|s| (s.entry.project_id == new.entry.project_id || s.made_in() == new.entry.project_id) && s.entry.taken_back_at.is_none());
        let same = |a: &Option<String>, b: &Option<String>| a.is_some() && a == b;
        let recent = |s: &&Stored| s.waiting || new.entry.at - s.entry.at < REVERT_MS;
        let words = ours().filter(recent).find(|s| s.entry.title.to_lowercase() == title);
        words.map(|s| (s, true)).or_else(|| {
            let (a, both) = (&new.source, |s: &&Stored| s.entry.kind == FeedKind::Feature && new.entry.kind == FeedKind::Feature);
            ours().filter(both).find(|s| same(&s.source.card, &a.card) || same(&s.source.pr, &a.pr) || same(&s.source.branch, &a.branch)).map(|s| (s, false))
        })
    }
}

fn replies(entry: &FeedEntry) -> impl Iterator<Item = &FeedReply> {
    entry.comments.iter().flat_map(|c| &c.replies)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ListParams {
    limit: Option<usize>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageParams {
    id: String,
    name: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SeenParams {
    ids: Vec<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RuleParams {
    project_id: String,
    rule: FeedRule,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ImageInput {
    path: String,
    alt: String,
}

/// A new entry; with `id` what is given changes that one.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct AddParams {
    id: Option<String>,
    kind: Option<FeedKind>,
    title: Option<String>,
    text: Option<String>,
    table: Option<FeedTable>,
    images: Option<Vec<ImageInput>>,
    commit: Option<String>,
    pr: Option<String>,
    card_id: Option<String>,
    /// About something else than the post there is for this card, pull request or branch.
    #[serde(default)]
    another: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct LiveParams {
    commit: Option<String>,
    checked: String,
}

#[derive(Deserialize)]
struct Here {
    commit: String,
    branch: Option<String>,
    main: bool,
    dirty: bool,
}

/// `text` as it is shown: lines, without control characters and those that reorder what follows.
fn lines(text: &str) -> String {
    text.trim().lines().map(one_line).collect::<Vec<_>>().join("\n")
}

fn field(name: &str, text: Option<&str>, max: usize) -> ApiResult<String> {
    let text = lines(text.unwrap_or_default());
    if text.is_empty() {
        return Err(ApiError::invalid(format!("not stored: `{name}` is missing")));
    }
    limit(name, &text, max)?;
    Ok(text)
}

fn table(t: FeedTable) -> ApiResult<Option<FeedTable>> {
    let clean = |cells: Vec<String>| cells.iter().map(|c| one_line(c)).collect::<Vec<_>>();
    let t = FeedTable { head: clean(t.head), rows: t.rows.into_iter().map(clean).collect() };
    if t.head.is_empty() && t.rows.is_empty() {
        return Ok(None);
    }
    if !(2..=MAX_COLUMNS).contains(&t.head.len()) || !(1..=MAX_ROWS).contains(&t.rows.len()) || t.rows.iter().any(|r| r.len() != t.head.len()) {
        return Err(ApiError::invalid(format!("not stored: `table` needs 2 to {MAX_COLUMNS} columns and 1 to {MAX_ROWS} rows, each with a cell per column of `head`")));
    }
    for cell in t.head.iter().chain(t.rows.iter().flatten()) {
        limit("a cell of `table`", cell, MAX_CELL)?;
    }
    Ok(Some(t))
}

fn refuse_address(found: Option<&str>) -> ApiResult<()> {
    match found {
        Some(ip) => Err(ApiError::invalid(format!("not stored: {ip} is an address in the user's home network. Say it without"))),
        None => Ok(()),
    }
}

/// An address of a private network in `text`: it says where something is at the user's home.
fn private_address(text: &str) -> Option<&str> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).map(|part| part.trim_matches('.')).find(|part| part.parse::<std::net::Ipv4Addr>().is_ok_and(|ip| ip.is_private()))
}

impl Agents {
    /// Boxed in a function of its own: inlined, its large state would be on the stack of every call,
    /// also of others.
    pub(crate) fn feed_method<'a>(self: &'a Arc<Self>, method: &'a str, p: Value) -> BoxFuture<'a, ApiResult<Value>> {
        Box::pin(self.feed_call(method, p))
    }

    async fn feed_call(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        if let "feed.add" | "feed.withdraw" | "feed.live" | "feed.mine" | "feed.reply" = method {
            let agent = self.feed_agent()?;
            if method == "feed.reply" {
                return self.feed_reply(&agent, params(p)?);
            }
            let writer = self.writer(&agent).await?;
            return match method {
                "feed.add" => self.feed_add(&agent, writer, params(p)?).await,
                "feed.withdraw" => self.feed_withdraw(&writer, &params::<IdParams>(p)?.id).await,
                "feed.live" => self.feed_live(&agent, &writer.project, params(p)?).await,
                _ => Ok(self.feed_of(&writer)),
            };
        }
        self.refuse_agent("reading and setting up the Feed")?;
        match method {
            "feed.list" => {
                let limit = params::<ListParams>(p)?.limit.unwrap_or(100).min(1000);
                let mut page = self.feed.lock().page(limit, now_ms());
                page.to = self.commenters(&page.entries);
                ok(page)
            }
            "feed.comment" => self.feed_comment(params(p)?),
            "feed.move" => self.feed_move(params(p)?).await,
            "feed.image" => {
                let p: ImageParams = params(p)?;
                let path = {
                    let feed = self.feed.lock();
                    let known = feed.entries.get(&p.id).is_some_and(|s| !s.waiting && s.entry.images.iter().any(|i| i.name == p.name));
                    if !known {
                        return Err(ApiError::not_found("that picture"));
                    }
                    feed.dir.join("images").join(&p.id).join(&p.name)
                };
                let mime = picture::mime(&p.name).ok_or_else(|| ApiError::not_found("that picture"))?;
                let bytes = tokio::fs::read(path).await?;
                Ok(json!({ "mime": mime, "data": base64::engine::general_purpose::STANDARD.encode(bytes) }))
            }
            "feed.seen" => {
                let ids = params::<SeenParams>(p)?.ids;
                let any = self.feed.lock().see(&ids, now_ms())?;
                if any {
                    self.feed_changed();
                }
                Ok(json!({}))
            }
            "feed.check" => {
                self.check_feed(false).await;
                Ok(json!({}))
            }
            "feed.projects" => ok(self.feed_projects().await?),
            "feed.setRule" => {
                let p: RuleParams = params(p)?;
                self.project(&p.project_id).await?;
                let suggested = self.suggestion(&p.project_id).await.ok().map(|s| s.rule);
                self.feed.lock().save_settings(|s| {
                    if suggested == Some(p.rule) {
                        s.rules.remove(&p.project_id);
                    } else {
                        s.rules.insert(p.project_id.clone(), p.rule);
                    }
                })?;
                let (me, id) = (self.clone(), p.project_id.clone());
                self.handle().spawn(async move { me.check_project(&id, true).await });
                ok(self.feed_project(&p.project_id).await)
            }
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    /// The agent of this host that asks.
    pub(crate) fn feed_agent(&self) -> ApiResult<Arc<Agent>> {
        match current_origin() {
            Some(o) if o.actor == Actor::Agent && current_peer().is_none() => self.get(o.agent_id.as_deref().unwrap_or_default()),
            _ => Err(ApiError::new("forbidden", "only this host's agents write here")),
        }
    }

    fn feed_changed(&self) {
        let (unseen, replies) = {
            let feed = self.feed.lock();
            (feed.unseen(), feed.unseen_replies())
        };
        self.emitter.emit(events::FEED_CHANGED, &json!({ "unseen": unseen, "replies": replies }));
    }

    // ─── what agents write ────────────────────────────────────────────────────────────────

    async fn feed_add(self: &Arc<Self>, agent: &Arc<Agent>, writer: Writer, p: AddParams) -> ApiResult<Value> {
        let me = agent.summary();
        let now = now_ms();
        let before = match &p.id {
            Some(id) => Some(self.feed.lock().entry_of(&writer, id)?),
            None => None,
        };
        // It stays where it is.
        let project_id = before.as_ref().map_or(writer.project, |b| b.entry.project_id.clone());
        let project = self.project(&project_id).await?;
        let kind = p.kind.or(before.as_ref().map(|b| b.entry.kind)).ok_or_else(|| ApiError::invalid("not stored: `kind` is missing (feature or small)"))?;
        let post = kind == FeedKind::Feature;
        if !post && (p.text.is_some() || p.table.is_some() || p.images.is_some()) {
            return Err(ApiError::invalid("not stored: a `small` change is one line, its `title`; text, table and images go with a `feature`"));
        }
        let old = before.as_ref().map(|b| b.entry.clone());
        let title = p.title.or(old.as_ref().map(|o| o.title.clone()));
        let text = p.text.or(old.as_ref().and_then(|o| o.text.clone()));
        let mut entry = FeedEntry {
            id: old.as_ref().map_or_else(new_id, |o| o.id.clone()),
            host_id: self.host_id().to_owned(),
            project_id: project_id.clone(),
            project_name: project.name.clone(),
            kind,
            title: one_line(&field("title", title.as_deref(), if post { MAX_TITLE } else { MAX_LINE })?),
            text: if post { Some(field("text", text.as_deref(), MAX_TEXT)?) } else { None },
            table: match p.table {
                Some(t) => table(t)?,
                None => old.as_ref().and_then(|o| o.table.clone()).filter(|_| post),
            },
            images: old.as_ref().map(|o| o.images.clone()).filter(|_| post).unwrap_or_default(),
            at: old.as_ref().map_or(now, |o| o.at),
            by: old.as_ref().map_or(FeedRule::Done, |o| o.by),
            reference: old.as_ref().and_then(|o| o.reference.clone()),
            url: old.as_ref().and_then(|o| o.url.clone()),
            change: old.as_ref().and_then(|o| o.change.clone()),
            seen_at: old.as_ref().and_then(|o| o.seen_at),
            taken_back_at: old.as_ref().and_then(|o| o.taken_back_at),
            comments: Vec::new(),
        };
        let redactors = self.feed_redactors(agent, &project_id);
        let mask = |text: &mut String| {
            for redactor in &redactors {
                redactor.redact_string(text);
            }
        };
        let clean = |text: &mut String| -> ApiResult<()> {
            mask(text);
            refuse_address(private_address(text))
        };
        // Of a drawing only its words: the numbers of a path can look like an address.
        let drawing = |mut text: String| -> ApiResult<String> {
            mask(&mut text);
            refuse_address(text.split('<').filter_map(|part| part.split_once('>')).find_map(|(_, words)| private_address(words)))?;
            Ok(text)
        };
        let pictures = match p.images {
            Some(images) => {
                if images.len() > MAX_IMAGES {
                    return Err(ApiError::invalid(format!("not stored: at most {MAX_IMAGES} images")));
                }
                let mut pictures = Vec::new();
                for image in images {
                    let mut alt = one_line(&field("alt", Some(&image.alt), MAX_LINE)?);
                    clean(&mut alt)?;
                    let bytes = tokio::fs::read(Path::new(&me.cwd).join(&image.path)).await.map_err(|err| ApiError::invalid(format!("not stored: cannot read {}: {err}", image.path)))?;
                    let picture = picture::read(&image.path, bytes, drawing)?;
                    let name = format!("{}.{}", new_id(), picture.ext);
                    pictures.push((FeedImage { name, alt, width: picture.width, height: picture.height }, picture.bytes));
                }
                entry.images = pictures.iter().map(|(image, _)| image.clone()).collect();
                Some(pictures)
            }
            None => None,
        };
        let mut refused = Ok(());
        entry.each_text(|text| {
            if let Err(err) = clean(text) {
                refused = Err(err);
            }
        });
        refused?;

        // Where it comes from. What is shown already stays as it is there.
        let waiting = before.as_ref().is_none_or(|b| b.waiting);
        let mut source = before.map(|b| b.source).unwrap_or_default();
        if waiting {
            let asked = json!({ "projectId": project_id, "cwd": me.cwd, "commit": p.commit });
            let here = if project.git.is_none() {
                None
            } else {
                Some(serde_json::from_value::<Here>(self.orch()?.call(None, "git.change".to_owned(), asked).await?)?)
            };
            if let Some(here) = here {
                if here.dirty && p.commit.is_none() {
                    return Err(ApiError::conflict("not stored: there are changes that are not committed. Commit yours first; when the open ones are not yours, name the commit of your work (`commit`)"));
                }
                source.branch = here.branch.filter(|_| !here.main);
                source.commit = Some(here.commit);
                source.landed = None;
            }
            source.agent = Some(AgentRef { id: me.id.clone(), title: me.title.clone(), host_id: None });
            if let Some(url) = p.pr.as_deref().filter(|u| !u.trim().is_empty()) {
                source.pr = Some(clean_pr(url)?);
            }
            if source.card.is_none() {
                // On the board of the project it is listed under.
                source.card = p.card_id.filter(|c| !c.trim().is_empty()).or_else(|| self.card_of(&writer.listed, &me.id));
            }
        }
        let mut stored = Stored { entry, waiting, source, handing: Vec::new() };
        {
            let mut feed = self.feed.lock();
            // Not from `before`: the user may have commented or moved it meanwhile.
            if let Some(now) = feed.entries.get(&stored.entry.id) {
                (stored.entry.comments, stored.entry.seen_at, stored.handing) = (now.entry.comments.clone(), now.entry.seen_at, now.handing.clone());
                (stored.entry.project_id, stored.source.project) = (now.entry.project_id.clone(), now.source.project.clone());
                if stored.entry.project_id != project_id {
                    stored.entry.project_name = now.entry.project_name.clone();
                }
            }
            if p.id.is_none()
                && let Some((there, words)) = feed.like(&stored).filter(|(_, words)| *words || !p.another)
            {
                let what = if words { "says the same" } else { "is about the same card, pull request or branch" };
                let state = if there.waiting { "waits" } else { "is in the Feed" };
                return Err(ApiError::conflict(format!(
                    "not stored: “{}” (id {}) {what} and {state}. Change it with its `id`{}",
                    there.entry.title,
                    there.entry.id,
                    if words { "" } else { ", or give `another: true` when this is about something else" }
                )));
            }
            let dir = feed.dir.join("images").join(&stored.entry.id);
            if let Some(pictures) = &pictures {
                std::fs::create_dir_all(&dir)?;
                for (image, bytes) in pictures {
                    std::fs::write(dir.join(&image.name), bytes)?;
                }
            }
            if stored.waiting && stored.entry.at != now {
                // It waits anew, for the commit of now.
                stored.entry.at = now;
            }
            feed.put(stored.clone())?;
            for file in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                if !stored.entry.images.iter().any(|i| file.file_name() == *i.name) {
                    let _ = std::fs::remove_file(file.path());
                }
            }
        }
        let id = stored.entry.id.clone();
        if !stored.waiting {
            self.feed_changed();
            return Ok(json!({ "id": id, "shown": true }));
        }
        if let Some(commit) = &stored.source.commit {
            self.pin(&project_id, &id, Some(commit)).await;
        }
        self.record(|| InsightEvent::new("feed.add").agent(me.id.as_str()).project(Some(project_id.clone())).meta("kind", if post { "feature" } else { "small" }));
        // It may be there already. When git or GitHub take long, that shows later.
        let (me, project) = (self.clone(), project_id.clone());
        let look = self.handle().spawn(async move { me.check_project(&project, false).await });
        let _ = tokio::time::timeout(LOOK_AT_ONCE, look).await;
        Ok(self.feed_state(&id, &project_id))
    }

    /// Where an entry stands, for its agent.
    fn feed_state(&self, id: &str, project_id: &str) -> Value {
        let feed = self.feed.lock();
        let Some(stored) = feed.entries.get(id) else { return json!({ "id": id, "dropped": true }) };
        json!({ "id": id, "title": stored.entry.title, "shown": !stored.waiting, "rule": feed.rule(project_id) })
    }

    /// The card `agent_id` works on.
    fn card_of(&self, project_id: &str, agent_id: &str) -> Option<String> {
        let doing = |c: &&coocoo_proto::Card| c.column == CardColumn::Doing && c.agent_id.as_deref() == Some(agent_id);
        self.edit_board(project_id, |b| Ok((b.cards.iter().find(doing).map(|c| c.id.clone()), false))).ok()?
    }

    /// What hides the secrets `agent` may know and those of the project it writes about.
    pub(crate) fn feed_redactors(&self, agent: &Agent, project_id: &str) -> Vec<Arc<crate::secret::Redactor>> {
        let (process, listed) = {
            let state = agent.state.lock();
            (state.proc.as_ref().map(|p| p.redactor.clone()), state.summary.project_id.clone().filter(|id| id != project_id))
        };
        let listed = listed.map(|id| self.project_redactor(Some(&id)));
        [self.project_redactor(Some(project_id))].into_iter().chain(listed).chain(process).collect()
    }

    async fn feed_withdraw(self: &Arc<Self>, writer: &Writer, id: &str) -> ApiResult<Value> {
        let (waiting, project_id) = {
            let mut feed = self.feed.lock();
            let mut stored = feed.entry_of(writer, id)?;
            let (waiting, project_id) = (stored.waiting, stored.made_in().to_owned());
            if waiting {
                feed.remove(id)?;
            } else {
                stored.entry.taken_back_at = Some(now_ms());
                stored.source.reverted = false;
                feed.put(stored)?;
            }
            (waiting, project_id)
        };
        if waiting {
            self.pin(&project_id, id, None).await;
        } else {
            self.feed_changed();
        }
        Ok(json!({ "id": id }))
    }

    /// An agent brought the project where it is used, and checked that.
    async fn feed_live(self: &Arc<Self>, agent: &Arc<Agent>, project_id: &str, p: LiveParams) -> ApiResult<Value> {
        let checked = field("checked", Some(&p.checked), MAX_CHECKED)?;
        let commit = if self.project(project_id).await?.git.is_some() {
            let asked = json!({ "projectId": project_id, "cwd": agent.summary().cwd, "commit": p.commit });
            Some(serde_json::from_value::<Here>(self.orch()?.call(None, "git.change".to_owned(), asked).await?)?.commit)
        } else {
            None
        };
        let waiting = |feed: &Feed| -> BTreeSet<String> { feed.entries.values().filter(|s| s.waiting && s.entry.project_id == project_id).map(|s| s.entry.id.clone()).collect() };
        let before = {
            let mut feed = self.feed.lock();
            feed.save_settings(|s| drop(s.live.insert(project_id.to_owned(), Live { commit, at: now_ms(), checked })))?;
            waiting(&feed)
        };
        self.check_project(project_id, true).await;
        let feed = self.feed.lock();
        let after = waiting(&feed);
        let titles = |ids: Vec<&String>| ids.into_iter().filter_map(|id| Some(feed.entries.get(id)?.entry.title.clone())).collect::<Vec<_>>();
        Ok(json!({ "rule": feed.rule(project_id), "shown": titles(before.difference(&after).collect()), "waiting": titles(after.iter().collect()) }))
    }

    /// The entries of a project, and those `writer` wrote: those that wait, and the latest that are shown.
    fn feed_of(&self, writer: &Writer) -> Value {
        let project_id = writer.project.as_str();
        let feed = self.feed.lock();
        let view = |s: &Stored| {
            let mut view = json!({ "id": s.entry.id, "kind": s.entry.kind, "title": s.entry.title, "at": s.entry.at, "by": s.source.agent.as_ref().map(|a| &a.title), "takenBack": s.entry.taken_back_at.is_some() });
            let open: Vec<Value> = s.entry.comments.iter().filter(|c| c.replies.is_empty()).map(|c| json!({ "comment": c.id, "at": c.at, "to": c.to.title, "text": c.text })).collect();
            if !open.is_empty() {
                view["commentsWithoutAnswer"] = json!(open);
            }
            if s.entry.project_id != project_id {
                view["project"] = json!(s.entry.project_name);
            }
            view
        };
        let mut ours: Vec<&Stored> = feed.entries.values().filter(|s| s.entry.project_id == project_id || writer.wrote(s)).collect();
        ours.sort_by_key(|s| std::cmp::Reverse(s.entry.at));
        let (waiting, shown): (Vec<&Stored>, Vec<&Stored>) = ours.into_iter().partition(|s| s.waiting);
        json!({ "rule": feed.rule(project_id), "waiting": waiting.into_iter().map(view).collect::<Vec<_>>(), "shown": shown.into_iter().take(20).map(view).collect::<Vec<_>>() })
    }

    async fn pin(&self, project_id: &str, id: &str, commit: Option<&str>) {
        let Ok(orch) = self.orch() else { return };
        if let Err(err) = orch.call(None, "git.pin".to_owned(), json!({ "projectId": project_id, "id": id, "commit": commit })).await {
            tracing::debug!(project = %project_id, entry = %id, %err, "cannot keep the commit of a feed entry");
        }
    }

    // ─── rules ────────────────────────────────────────────────────────────────────────────

    /// What fits `project_id` by what its repository is like.
    async fn suggestion(&self, project_id: &str) -> ApiResult<Suggestion> {
        let now = now_ms();
        let known = self.feed.lock().settings.suggestions.get(project_id).cloned();
        if let Some(known) = known.as_ref().filter(|s| (0..SUGGESTION_MS).contains(&(now - s.at))) {
            return Ok(known.clone());
        }
        let found = match self.orch()?.call(None, "git.releases".to_owned(), json!({ "projectId": project_id })).await {
            Ok(found) => found,
            Err(err) if known.is_none() && err.message.contains("not installed") => json!({ "git": true, "remote": true, "github": true, "noGh": true }),
            Err(err) => return known.ok_or(err),
        };
        let is = |key: &str| found[key] == true;
        let version = found["latest"]["version"].as_str();
        let (rule, why) = if !is("git") {
            (FeedRule::Done, "It is not in git, so its agents say what is finished.".to_owned())
        } else if is("noGh") {
            (FeedRule::Merged, "Its main branch counts. GitHub cannot be asked for releases: gh is not installed on this host.".to_owned())
        } else if let Some(version) = version.filter(|_| now - found["latest"]["at"].as_i64().unwrap_or(0) < RELEASING_MS) {
            (FeedRule::Released, format!("It publishes releases on GitHub, the latest is {version}."))
        } else if let Some(version) = version {
            (FeedRule::Merged, format!("Its main branch counts: the latest release, {version}, is old."))
        } else if is("remote") {
            (FeedRule::Merged, "Its main branch counts: it has no releases on GitHub.".to_owned())
        } else {
            (FeedRule::Merged, "It has no remote, so its own main branch counts.".to_owned())
        };
        let suggestion = Suggestion { rule, why, at: now };
        self.feed.lock().save_settings(|s| drop(s.suggestions.insert(project_id.to_owned(), suggestion.clone())))?;
        Ok(suggestion)
    }

    async fn feed_project(&self, project_id: &str) -> FeedProject {
        let slow = |_| Err(ApiError::unavailable("GitHub takes too long to answer"));
        let (suggested, why) = match tokio::time::timeout(ASK_GITHUB, self.suggestion(project_id)).await.unwrap_or_else(slow) {
            Ok(s) => (s.rule, s.why),
            Err(err) => (FeedRule::Merged, format!("Until Coocoo can ask GitHub about its releases or you choose, its posts wait: {}.", err.message)),
        };
        let rule = self.feed.lock().settings.rules.get(project_id).copied().unwrap_or(suggested);
        FeedProject { project_id: project_id.to_owned(), rule, suggested, why }
    }

    async fn feed_projects(self: &Arc<Self>) -> ApiResult<Vec<FeedProject>> {
        let projects: Vec<Project> = serde_json::from_value(self.orch()?.call(None, "projects.list".to_owned(), json!({})).await?)?;
        let mut asked = JoinSet::new();
        for project in projects.into_iter().filter(|p| !self.is_improver_project(&p.id)) {
            let me = self.clone();
            asked.spawn(async move { me.feed_project(&project.id).await });
        }
        let mut all = asked.join_all().await;
        all.sort_by(|a, b| a.project_id.cmp(&b.project_id));
        Ok(all)
    }

    // ─── when it is there ─────────────────────────────────────────────────────────────────

    /// After a start and from then on: look what got there.
    pub(crate) fn start_feed(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        self.handle().spawn(async move {
            tokio::time::sleep(CHECK_FIRST).await;
            for look in 0u32.. {
                let Some(me) = me.upgrade() else { return };
                me.check_all(look % REVERTS_EVERY == 0).await;
                drop(me);
                tokio::time::sleep(CHECK_EVERY).await;
            }
        });
    }

    /// Look at what waits. Without `now` at most once a minute.
    pub async fn check_feed(self: &Arc<Self>, now: bool) {
        {
            let mut feed = self.feed.lock();
            if !now && feed.checked.is_some_and(|at| at.elapsed() < CHECK_AT_MOST) {
                return;
            }
            feed.checked = Some(Instant::now());
        }
        self.check_all(false).await;
    }

    async fn check_all(self: &Arc<Self>, reverts: bool) {
        let projects: BTreeSet<String> = {
            let (feed, now) = (self.feed.lock(), now_ms());
            feed.entries.values().filter(|s| s.waiting || (reverts && may_be_reverted(s, now))).map(|s| s.made_in().to_owned()).collect()
        };
        for project in projects {
            self.check_project(&project, reverts).await;
        }
    }

    /// Show the entries made in a project that are there by its rule; with `reverts` also mark those that
    /// were taken out again.
    async fn check_project(self: &Arc<Self>, project_id: &str, reverts: bool) {
        let _one = self.feed_check.lock().await;
        if let Err(err) = self.look_at(project_id, reverts).await {
            tracing::debug!(project = %project_id, %err, "cannot tell which work of a project is there");
        }
    }

    async fn look_at(&self, project_id: &str, reverts: bool) -> ApiResult<()> {
        let now = now_ms();
        let looked: Vec<Stored> = {
            let feed = self.feed.lock();
            feed.entries.values().filter(|s| s.made_in() == project_id && (s.waiting || (reverts && may_be_reverted(s, now)))).cloned().collect()
        };
        if looked.is_empty() {
            return Ok(());
        }
        if let Err(err) = self.project(project_id).await {
            if err.code == "not_found" {
                self.settle(looked.iter().filter(|s| s.waiting).map(|s| (s, Fate::Gone)).collect()).await?;
            }
            return Err(err);
        }
        let chosen = self.feed.lock().settings.rules.get(project_id).copied();
        let rule = match chosen {
            Some(rule) => rule,
            None => self.suggestion(project_id).await?.rule,
        };
        let live = self.feed.lock().settings.live.get(project_id).cloned();
        let changes: Vec<Value> = looked
            .iter()
            .filter_map(|s| {
                let commit = s.source.commit.as_ref()?;
                Some(json!({ "id": s.entry.id, "commit": commit, "branch": s.source.branch, "pr": s.source.pr, "since": s.entry.at, "landed": s.source.landed }))
            })
            .collect();
        let main = if rule == FeedRule::Done { BTreeMap::new() } else { self.landings(project_id, &changes, None, rule == FeedRule::Released).await? };
        let there = match (rule, live.as_ref().and_then(|l| l.commit.clone())) {
            (FeedRule::Live, Some(commit)) => Some(self.landings(project_id, &changes, Some(commit), false).await?),
            _ => None,
        };
        let mut fates = Vec::new();
        for stored in &looked {
            let id = &stored.entry.id;
            let (in_main, in_live) = (main.get(id), there.as_ref().and_then(|t| t.get(id)));
            if stored.waiting {
                let shown = match rule {
                    FeedRule::Done => Some((now, None)),
                    // Not in git: with the next report that it is live.
                    FeedRule::Live if stored.source.commit.is_none() => live.as_ref().filter(|l| l.at >= stored.entry.at).map(|l| (l.at, None)),
                    FeedRule::Live => live.as_ref().zip(in_live.filter(|l| l.commit.is_some() && !l.reverted)).map(|(live, _)| (live.at.max(stored.entry.at), None)),
                    FeedRule::Merged if stored.source.commit.is_none() => Some((now, None)),
                    FeedRule::Merged => in_main.filter(|l| l.commit.is_some() && !l.reverted).map(|l| (l.merged_at.unwrap_or(now).min(now), None)),
                    // When Coocoo sees it: GitHub does not say when a pre-release became a release.
                    FeedRule::Released if stored.source.commit.is_none() => Some((now, None)),
                    FeedRule::Released => in_main.and_then(|l| l.release.clone()).map(|r| (now, Some(r))),
                };
                fates.push((stored, match shown {
                    Some((at, release)) => {
                        let commit = [in_main, in_live].into_iter().flatten().find_map(|l| l.commit.clone());
                        Fate::Shown { rule, at, release, commit, pr: in_main.and_then(|l| l.pr.clone()) }
                    }
                    None if in_main.is_some_and(|l| l.dropped) || now - stored.entry.at > WAIT_MS => Fate::Gone,
                    None => Fate::Waits { pr: in_main.and_then(|l| l.pr.clone()) },
                }));
            } else {
                let landing = if stored.entry.by == FeedRule::Live { in_live } else { in_main };
                // Of a release it counts when one without it is out.
                let out = landing.filter(|l| l.commit.is_some()).map(|l| if rule == FeedRule::Released && stored.entry.by == rule { l.reverted && l.release.is_none() } else { l.reverted });
                if let Some(out) = out.filter(|out| *out != stored.source.reverted) {
                    fates.push((stored, Fate::Reverted(out)));
                }
            }
        }
        self.settle(fates).await
    }

    /// Where `changes` stand in the main branch, or in the commit `target`, by entry.
    async fn landings(&self, project_id: &str, changes: &[Value], target: Option<String>, releases: bool) -> ApiResult<BTreeMap<String, Landing>> {
        if changes.is_empty() {
            return Ok(BTreeMap::new());
        }
        let asked = json!({ "projectId": project_id, "changes": changes, "target": target, "releases": releases });
        let found: Vec<Landing> = serde_json::from_value(self.orch()?.call(None, "git.landed".to_owned(), asked).await?)?;
        Ok(found.into_iter().map(|l| (l.id.clone(), l)).collect())
    }

    /// Write down what became of entries, unless they changed meanwhile.
    async fn settle(&self, fates: Vec<(&Stored, Fate)>) -> ApiResult<()> {
        let (mut let_go, mut changed) = (Vec::new(), false);
        for (seen, fate) in fates {
            let id = &seen.entry.id;
            let mut feed = self.feed.lock();
            if feed.entries.get(id) != Some(seen) {
                continue;
            }
            let mut stored = seen.clone();
            match fate {
                Fate::Waits { pr } => {
                    if pr.is_some() && pr != stored.source.pr {
                        stored.source.pr = pr;
                        feed.put(stored)?;
                    }
                }
                Fate::Gone => {
                    feed.remove(id)?;
                    let_go.push(seen);
                }
                Fate::Reverted(out) => {
                    stored.source.reverted = out;
                    stored.entry.taken_back_at = out.then(now_ms);
                    feed.put(stored)?;
                    changed = true;
                }
                Fate::Shown { rule, at, release, commit, pr } => {
                    stored.waiting = false;
                    stored.source.landed = commit.clone();
                    let pr = pr.or(stored.source.pr);
                    stored.source.pr = pr.clone();
                    let number = pr.as_deref().and_then(|url| url.rsplit('/').next()).map(|n| format!("#{n}"));
                    stored.entry.at = at;
                    stored.entry.by = rule;
                    stored.entry.change = pr.clone().or(commit);
                    (stored.entry.reference, stored.entry.url) = match release {
                        Some(r) => (Some(r.version), Some(r.url)),
                        None => (number, pr),
                    };
                    feed.put(stored)?;
                    drop(feed);
                    self.record(|| InsightEvent::new("feed.shown").project(Some(seen.entry.project_id.clone())).meta("kind", if seen.entry.kind == FeedKind::Feature { "feature" } else { "small" }));
                    let_go.push(seen);
                    changed = true;
                }
            }
        }
        for gone in let_go.into_iter().filter(|s| s.source.commit.is_some()) {
            self.pin(gone.made_in(), &gone.entry.id, None).await;
        }
        if changed {
            self.feed_changed();
        }
        Ok(())
    }
}

/// What became of an entry.
enum Fate {
    Waits { pr: Option<String> },
    Shown { rule: FeedRule, at: i64, release: Option<FeedRelease>, commit: Option<String>, pr: Option<String> },
    /// Its pull request was closed without a merge, its project removed, or it waited too long.
    Gone,
    /// Whether it is out again.
    Reverted(bool),
}

fn may_be_reverted(s: &Stored, now: i64) -> bool {
    !s.waiting && s.source.landed.is_some() && now - s.entry.at < REVERT_MS && (s.entry.taken_back_at.is_none() || s.source.reverted)
}

/// What the tool tells the agent about where its entry stands.
pub(crate) fn tool_text(state: &Value) -> String {
    let id = state["id"].as_str().unwrap_or("?");
    if state["dropped"] == true {
        return format!("Entry {id} is gone: its pull request was closed without a merge.");
    }
    if state["shown"] == true {
        return format!("It is in the user's Feed (id {id}).");
    }
    let until = match state["rule"].as_str() {
        Some("released") => "a published release has it",
        Some("live") => "it is live: whoever brings it there calls `coocoo_feed` with action `live`",
        Some(_) => "it is in the main branch",
        None => "GitHub can be asked about the project's releases",
    };
    format!("Stored (id {id}). Nobody sees it until {until}; Coocoo finds that out by itself. You need not wait, and do not mention it as published.")
}
