//! Running pages (`pages.*`): what runs on this host and can be looked at in a browser, beside the
//! Feed.
//!
//! - Agents say what they put there to be looked at ([`Shown`], tool `coocoo_page`). Coocoo adds
//!   what it finds itself ([`scan`]): servers that run in a project or a worktree, also in
//!   containers, and the projects' `devUrls`. Of anything else on the host nothing is shown.
//! - Everything is asked with one plain GET ([`probe`]), only while somebody looks. What does not
//!   answer with a page is not listed; of what an agent said it is remembered for a week.
//! - Coocoo opens nothing: it links to addresses that work already. One that lets somebody in by
//!   itself (a token in it) is neither kept nor shown.
//! - Small pictures of previews are taken with an empty browser profile (`browser.picture`) and
//!   stay in `<data_dir>/pages/`. Not of apps: those may show anything.

mod address;
mod probe;
mod scan;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use base64::Engine as _;
use coocoo_proto::error::{ok, params};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::util::{new_id, now_ms, read_json, write_json_private};
use coocoo_proto::{AgentRef, AgentStatus, ApiError, ApiResult, PageKind, PageReach, Project, RunningPage, events};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use tokio::task::JoinSet;

use crate::Agents;
use crate::needs::one_line;
use address::Address;
use probe::Answer;

const HOUR_MS: i64 = 3_600_000;
const DAY_MS: i64 = 24 * HOUR_MS;
/// Characters.
const MAX_NAME: usize = 80;
/// What the agents of one project can have shown.
const MAX_SHOWN: usize = 30;
/// While somebody looks (clients ask once a minute).
const CHECK_AT_MOST: Duration = Duration::from_secs(45);
/// What was seen longer ago is not shown before a new look.
const STALE: Duration = Duration::from_secs(5 * 60);
/// How long the list waits for that look.
const WAIT_FOR_LOOK: Duration = Duration::from_secs(8);
/// What answered with something else than a page is asked again after this.
const ASK_AGAIN: Duration = Duration::from_secs(5 * 60);
/// A page that hangs once is still there; the second time it is not.
const MISSES: u8 = 2;
/// Pages asked at the same time.
const AT_ONCE: usize = 8;
/// What an agent said is forgotten when it did not run for so long.
const GONE_MS: i64 = 7 * DAY_MS;
/// From then on Coocoo asks whether it is still needed.
const FORGOTTEN_MS: i64 = DAY_MS;
/// How long “Keep” holds.
const KEPT_MS: i64 = 7 * DAY_MS;
/// What an agent runs without a word is listed after this: most of it is over by then, started only
/// for a check, and a visit would be in its way.
const SETTLED_MS: i64 = 10 * 60_000;
const PICTURE_MS: i64 = HOUR_MS;
/// A picture that failed is tried again after this.
const PICTURE_AGAIN: Duration = Duration::from_secs(10 * 60);

/// Added to the system prompt of every agent, so short.
pub(crate) const SYSTEM_APPENDIX: &str = "When you leave a page running that the user may want to look at (a preview, a test installation, pages for a decision), report its address with `coocoo_page`, so that they find it beside the Feed; withdraw it when you stop it.";

/// What an agent put there to be looked at.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Shown {
    id: String,
    project_id: String,
    name: String,
    url: String,
    /// It runs on this computer, not at one of the project's `devUrls` elsewhere.
    #[serde(default)]
    here: bool,
    since: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    agent: Option<AgentRef>,
    /// Since when it does not answer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    down_since: Option<i64>,
}

/// `pages.json`.
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    shown: Vec<Shown>,
    /// Pages the user still needs, and when they said so.
    kept: BTreeMap<String, i64>,
}

#[derive(Debug, Clone)]
struct Live {
    page: RunningPage,
    misses: u8,
}

pub(crate) struct Pages {
    file: PathBuf,
    /// Pictures: `<id>.jpg`.
    dir: PathBuf,
    stored: Stored,
    live: BTreeMap<String, Live>,
    checked: Option<Instant>,
    /// Ports that answered with something else, by who listens there.
    others: HashMap<(String, u16), Instant>,
    /// When a picture was tried.
    tried: HashMap<String, Instant>,
}

/// Where a page answers, and its title.
type Place = (Address, Option<String>);

/// Something that may be a page.
struct Candidate {
    id: String,
    project_id: String,
    name: Option<String>,
    address: Address,
    here: bool,
    kind: PageKind,
    agent: Option<AgentRef>,
    /// `None`: since it was first seen.
    since: Option<i64>,
    /// Who listens, for what was found by its port.
    owner: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShowParams {
    id: Option<String>,
    name: Option<String>,
    url: Option<String>,
}

impl Pages {
    pub(crate) fn load(data_dir: &Path) -> Self {
        let file = data_dir.join("pages.json");
        let stored = read_json(&file).unwrap_or_else(|err| {
            tracing::warn!(file = %file.display(), %err, "unreadable list of running pages");
            None
        });
        Self { file, dir: data_dir.join("pages"), stored: stored.unwrap_or_default(), live: BTreeMap::new(), checked: None, others: HashMap::new(), tried: HashMap::new() }
    }

    fn save(&mut self, change: impl FnOnce(&mut Stored)) -> ApiResult<()> {
        let mut stored = self.stored.clone();
        change(&mut stored);
        write_json_private(&self.file, &stored)?;
        self.stored = stored;
        Ok(())
    }

    fn picture(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.jpg"))
    }

    fn picture_at(&self, id: &str) -> Option<i64> {
        let at = std::fs::metadata(self.picture(id)).ok()?.modified().ok()?;
        i64::try_from(at.duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()
    }

    /// Pictures of pages that are gone go, too.
    fn drop_pictures(&self) {
        for entry in std::fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            let path = entry.path();
            let id = path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            if !self.live.contains_key(id) && !self.stored.shown.iter().any(|s| s.id == id) {
                let _ = std::fs::remove_file(&path);
            }
        }
    }

    /// What was there and what answers now, side by side; `true` when the list changed.
    fn settle(&mut self, found: Vec<(Candidate, Option<Place>, Answer)>, projects: &HashMap<String, Project>, host_id: &str, now: i64) -> bool {
        let before: Vec<RunningPage> = self.live.values().map(|l| l.page.clone()).collect();
        let mut old = std::mem::take(&mut self.live);
        let mut up: HashMap<String, bool> = HashMap::new();
        for (c, page, answer) in found {
            let last = old.remove(&c.id);
            up.insert(c.id.clone(), page.is_some());
            let Some((address, title)) = page else {
                if let Some(mut last) = last.filter(|l| answer != Answer::Nobody && l.misses + 1 < MISSES) {
                    last.misses += 1;
                    self.live.insert(c.id, last);
                }
                continue;
            };
            let project = &projects[&c.project_id];
            let page = RunningPage {
                host_id: host_id.to_owned(),
                project_id: c.project_id,
                project_name: project.name.clone(),
                name: c.name.or(title).unwrap_or_else(|| project.name.clone()),
                url: address.url(),
                kind: c.kind,
                reach: address.reach(),
                since: c.since.filter(|s| *s > 0).or(last.map(|l| l.page.since)).unwrap_or(now),
                agent: c.agent,
                forgotten: false,
                picture: self.picture_at(&c.id),
                id: c.id,
            };
            self.live.insert(page.id.clone(), Live { page, misses: 0 });
        }
        let gone = |s: &Shown| !projects.contains_key(&s.project_id) || s.down_since.is_some_and(|d| now - d > GONE_MS);
        let turned = |s: &Shown| up.get(&s.id).is_some_and(|up| *up == s.down_since.is_some());
        if self.stored.shown.iter().any(|s| gone(s) || turned(s)) || self.stored.kept.values().any(|at| now - at > KEPT_MS) {
            let saved = self.save(|stored| {
                stored.shown.retain(|s| !gone(s));
                for s in &mut stored.shown {
                    if let Some(up) = up.get(&s.id) {
                        s.down_since = if *up { None } else { s.down_since.or(Some(now)) };
                    }
                }
                stored.kept.retain(|_, at| now - *at <= KEPT_MS);
            });
            if let Err(err) = saved {
                tracing::warn!(%err, "cannot save the running pages");
            }
        }
        self.drop_pictures();
        before.iter().ne(self.live.values().map(|l| &l.page))
    }
}

/// The same for the same place, also after a restart.
fn id_of(what: &str) -> String {
    Sha256::digest(what.as_bytes())[..6].iter().map(|b| format!("{b:02x}")).collect()
}

/// The page at `c`, at the address that opens from most places, and what answered.
async fn find(c: &Candidate, network: Option<std::net::IpAddr>) -> (Option<Place>, Answer) {
    let locked = c.name.is_some();
    // What an agent reported may want a login.
    let title = |answer: &Answer| match answer {
        Answer::Page(title) => Some(title.clone()),
        Answer::Locked if locked => Some(None),
        _ => None,
    };
    // This computer has got another address since.
    let moved = c.here && !c.address.is_here();
    let given = match network {
        Some(ip) if moved => c.address.at(ip),
        _ => c.address.clone(),
    };
    let first = probe::ask(&given, c.here).await;
    let mine = title(&first).map(|t| (given.clone(), t));
    if given.reach() != PageReach::Host {
        return (mine, first);
    }
    let Some(ip) = network.filter(|_| mine.is_some() || first == Answer::Nobody) else { return (mine, first) };
    let wide = given.at(ip);
    let answer = probe::ask(&wide, true).await;
    match title(&answer) {
        // Something else may listen on the same port there.
        Some(t) if mine.is_none() || answer == first => (Some((wide, t)), answer),
        _ => (mine, first),
    }
}

impl Agents {
    /// Boxed, as [`Agents::feed_method`].
    pub(crate) fn pages_method<'a>(self: &'a Arc<Self>, method: &'a str, p: Value) -> BoxFuture<'a, ApiResult<Value>> {
        Box::pin(self.pages_call(method, p))
    }

    async fn pages_call(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        if let "pages.show" | "pages.withdraw" | "pages.mine" = method {
            let agent = self.feed_agent()?;
            let me = agent.summary();
            let project = me.project_id.clone().ok_or_else(|| ApiError::invalid("not stored: you belong to no project"))?;
            return match method {
                "pages.show" => self.page_show(&agent, project, params(p)?).await,
                "pages.withdraw" => self.page_withdraw(&project, &params::<IdParams>(p)?.id),
                _ => {
                    let pages = self.pages.lock();
                    let mine: Vec<Value> = pages.stored.shown.iter().filter(|s| s.project_id == project).map(|s| json!({ "id": s.id, "name": s.name, "url": s.url, "answers": s.down_since.is_none() })).collect();
                    Ok(json!(mine))
                }
            };
        }
        self.refuse_agent("looking at the running pages")?;
        match method {
            "pages.list" => {
                let age = self.pages.lock().checked.map(|at| at.elapsed());
                if age.is_none_or(|a| a >= CHECK_AT_MOST) {
                    let me = self.clone();
                    let look = self.handle().spawn(async move { me.check_pages().await });
                    if age.is_none_or(|a| a >= STALE) {
                        let _ = tokio::time::timeout(WAIT_FOR_LOOK, look).await;
                    }
                }
                ok(self.pages_now())
            }
            "pages.image" => {
                let id = params::<IdParams>(p)?.id;
                let path = {
                    let pages = self.pages.lock();
                    pages.live.contains_key(&id).then(|| pages.picture(&id)).ok_or_else(|| ApiError::not_found("that picture"))?
                };
                let bytes = tokio::fs::read(path).await.map_err(|_| ApiError::not_found("that picture"))?;
                Ok(json!({ "mime": "image/jpeg", "data": base64::engine::general_purpose::STANDARD.encode(bytes) }))
            }
            "pages.keep" => {
                let id = params::<IdParams>(p)?.id;
                {
                    let mut pages = self.pages.lock();
                    if !pages.live.contains_key(&id) {
                        return Err(ApiError::not_found("that page"));
                    }
                    pages.save(|s| {
                        s.kept.insert(id, now_ms());
                    })?;
                }
                self.pages_changed();
                Ok(json!({}))
            }
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    fn pages_changed(&self) {
        self.emitter.emit(events::PAGES_CHANGED, &json!({}));
    }

    /// The list as of the last look, with what its agents do now; the latest first.
    fn pages_now(&self) -> Vec<RunningPage> {
        let (mut list, kept): (Vec<RunningPage>, _) = {
            let pages = self.pages.lock();
            (pages.live.values().map(|l| l.page.clone()).collect(), pages.stored.kept.clone())
        };
        let now = now_ms();
        for page in &mut list {
            let agent = page.agent.as_ref().and_then(|a| self.summary(&a.id));
            if let (Some(known), Some(agent)) = (&mut page.agent, &agent) {
                known.title.clone_from(&agent.title);
            }
            let busy = agent.is_some_and(|a| matches!(a.status, AgentStatus::Starting | AgentStatus::Running | AgentStatus::Waiting));
            let old = now - page.since > FORGOTTEN_MS && kept.get(&page.id).is_none_or(|at| now - at > KEPT_MS);
            page.forgotten = page.kind == PageKind::Preview && old && !busy;
        }
        list.sort_by(|a, b| b.since.cmp(&a.since).then_with(|| a.id.cmp(&b.id)));
        list
    }

    // ─── what agents say ──────────────────────────────────────────────────────────────────

    async fn page_show(self: &Arc<Self>, agent: &Arc<crate::state::Agent>, project_id: String, p: ShowParams) -> ApiResult<Value> {
        let project = self.project(&project_id).await?;
        let old = match &p.id {
            Some(id) => Some(self.shown_of(&project_id, id)?),
            None => None,
        };
        let name = one_line(&p.name.or(old.as_ref().map(|o| o.name.clone())).unwrap_or_default());
        let len = name.chars().count();
        if len == 0 || len > MAX_NAME {
            return Err(ApiError::invalid(format!("not stored: `name` needs 1 to {MAX_NAME} characters: what the user sees there, in plain words")));
        }
        let url = p.url.or(old.as_ref().map(|o| o.url.clone())).ok_or_else(|| ApiError::invalid("not stored: `url` is missing"))?;
        let address = Address::parse(&url)?;
        let secret = self.feed_redactors(agent, &project_id).iter().any(|r| r.redact(&url).is_some() || r.redact(&name).is_some());
        if secret || address.lets_in() {
            return Err(ApiError::invalid("not stored: the address or the name holds a token or another secret, and the user's devices would show it. Give the address without"));
        }
        let here = address.is_here();
        if !here && !project.dev_urls.iter().filter_map(|u| Address::parse(u).ok()).any(|u| u.same_server(&address)) {
            return Err(ApiError::invalid("not stored: that is no address of this computer, nor on a server in the project's `devUrls`"));
        }
        let me = agent.summary();
        let c = Candidate {
            id: String::new(),
            project_id: project_id.clone(),
            name: Some(name.clone()),
            address,
            here,
            kind: PageKind::Preview,
            agent: Some(AgentRef { id: me.id.clone(), title: me.title, host_id: None }),
            since: None,
            owner: None,
        };
        let (found, answer) = find(&c, address::network_ip()).await;
        let Some(found) = found else {
            let why = match answer {
                Answer::Nobody => "nobody listens there. Start the server first",
                Answer::Silent => "it gives no answer within 3 seconds",
                _ => "it does not answer with a page (HTML, status 200)",
            };
            return Err(ApiError::invalid(format!("not stored: {why}")));
        };
        let url = c.address.url();
        let (id, reach, address) = {
            let mut pages = self.pages.lock();
            // One address is one page, whoever started it this time.
            let same = pages.stored.shown.iter().find(|s| p.id.as_ref().map_or(s.url == url, |id| s.id == *id)).cloned();
            if same.is_none() && pages.stored.shown.iter().filter(|s| s.project_id == project_id).count() >= MAX_SHOWN {
                return Err(ApiError::conflict(format!("not stored: this project has {MAX_SHOWN} pages already. Withdraw what is not needed any more (`list` shows them)")));
            }
            let since = same.as_ref().filter(|s| s.url == url && s.down_since.is_none()).map_or_else(now_ms, |s| s.since);
            let shown = Shown { id: same.map_or_else(new_id, |s| s.id), project_id: project_id.clone(), name, url: url.clone(), here, since, agent: c.agent.clone(), down_since: None };
            let id = shown.id.clone();
            pages.save(|s| {
                s.shown.retain(|o| o.id != shown.id && o.url != shown.url);
                s.shown.push(shown);
            })?;
            let shot = pages.picture(&id);
            let _ = std::fs::remove_file(shot);
            pages.tried.remove(&id);
            (id, found.0.reach(), found.0.url())
        };
        self.record_agent(agent, "pages.show", |event| event.meta("reach", format!("{reach:?}").to_lowercase()));
        let look = self.clone();
        self.handle().spawn(async move { look.check_pages().await });
        Ok(json!({ "id": id, "url": address, "reach": reach }))
    }

    fn shown_of(&self, project_id: &str, id: &str) -> ApiResult<Shown> {
        let pages = self.pages.lock();
        pages.stored.shown.iter().find(|s| s.id == id && s.project_id == project_id).cloned().ok_or_else(|| ApiError::not_found(format_args!("page {id} of your project (`list` shows them)")))
    }

    fn page_withdraw(&self, project_id: &str, id: &str) -> ApiResult<Value> {
        self.shown_of(project_id, id)?;
        {
            let mut pages = self.pages.lock();
            pages.save(|s| s.shown.retain(|s| s.id != id))?;
            pages.live.remove(id);
            pages.drop_pictures();
        }
        self.pages_changed();
        Ok(json!({ "id": id }))
    }

    // ─── looking ──────────────────────────────────────────────────────────────────────────

    async fn check_pages(self: &Arc<Self>) {
        let asked = Instant::now();
        let _one = self.pages_check.lock().await;
        // Somebody else looked while this one waited.
        if self.pages.lock().checked.is_some_and(|at| at > asked) {
            return;
        }
        let projects = match self.orch() {
            Ok(orch) => orch.call(None, "projects.list".to_owned(), json!({})).await.and_then(|v| Ok(serde_json::from_value::<Vec<Project>>(v)?)),
            Err(err) => Err(err),
        };
        let projects: HashMap<String, Project> = match projects {
            Ok(list) => list.into_iter().map(|p| (p.id.clone(), p)).collect(),
            Err(err) => return tracing::warn!(%err, "cannot look for running pages"),
        };
        let started = Instant::now();
        let candidates = self.candidates(&projects, scan::listeners().await);
        let network = address::network_ip();
        let gate = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let mut asked = JoinSet::new();
        for c in candidates {
            let gate = gate.clone();
            asked.spawn(async move {
                let _one = gate.acquire_owned().await;
                let (page, answer) = find(&c, network).await;
                (c, page, answer)
            });
        }
        let mut found = Vec::new();
        while let Some(done) = asked.join_next().await {
            found.extend(done);
        }
        let changed = {
            let mut pages = self.pages.lock();
            pages.others.retain(|_, at| at.elapsed() < ASK_AGAIN);
            for (c, page, answer) in &found {
                if let (Some(owner), None, Answer::Other | Answer::Locked) = (&c.owner, page, answer) {
                    pages.others.insert((owner.clone(), c.address.port), Instant::now());
                }
            }
            // More ports of one server with the same page are one: the lowest.
            found.sort_by_key(|(c, _, _)| c.address.port);
            let mut seen = HashSet::new();
            found.retain(|(c, page, _)| match (&c.owner, page) {
                (Some(owner), Some((_, title))) => seen.insert((owner.clone(), title.clone())),
                _ => true,
            });
            // Taken back or added while it was asked: the list as it is now counts.
            let known: HashSet<String> = pages.stored.shown.iter().map(|s| s.id.clone()).collect();
            found.retain(|(c, _, _)| c.owner.is_some() || c.name.is_none() || known.contains(&c.id));
            let changed = pages.settle(found, &projects, self.host_id(), now_ms());
            pages.checked = Some(Instant::now());
            changed
        };
        tracing::debug!(took = ?started.elapsed(), "looked for running pages");
        if changed {
            self.pages_changed();
        }
        self.take_pictures();
    }

    /// What may be a page: what agents said, what listens for a project, and its `devUrls`. Of one
    /// port only the first of these.
    fn candidates(&self, projects: &HashMap<String, Project>, listeners: Vec<scan::Listener>) -> Vec<Candidate> {
        let (shown, others) = {
            let pages = self.pages.lock();
            (pages.stored.shown.clone(), pages.others.iter().filter(|(_, at)| at.elapsed() < ASK_AGAIN).map(|(key, _)| key.clone()).collect::<HashSet<_>>())
        };
        let mut all = Vec::new();
        let mut taken = HashSet::new();
        for s in shown.into_iter().filter(|s| projects.contains_key(&s.project_id)) {
            let Ok(address) = Address::parse(&s.url) else { continue };
            if s.here {
                taken.insert(address.port);
            }
            all.push(Candidate { id: s.id, project_id: s.project_id, name: Some(s.name), address, here: s.here, kind: PageKind::Preview, agent: s.agent, since: Some(s.since), owner: None });
        }

        // A project that is somebody's whole home would claim everything they run.
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let whole_home = |path: &Path| home.as_ref().is_some_and(|h| h.starts_with(path));
        let mut roots: Vec<(PathBuf, (&Project, bool))> = Vec::new();
        for p in projects.values() {
            if !whole_home(Path::new(&p.path)) {
                roots.push((PathBuf::from(&p.path), (p, false)));
            }
            roots.extend(p.git.iter().flat_map(|g| &g.worktrees).filter(|w| w.path != p.path && !w.is_main).map(|w| (PathBuf::from(&w.path), (p, true))));
        }
        let (now, summaries) = (now_ms(), self.summaries());
        let pids: HashMap<u32, String> = self.pids().into_iter().map(|(id, pid)| (pid, id)).collect();
        for l in listeners {
            if taken.contains(&l.port) || others.contains(&(l.owner.clone(), l.port)) || pids.contains_key(&l.pids.first().copied().unwrap_or(0)) {
                continue;
            }
            // A worktree says more than the project it may lie in.
            let places: Vec<_> = l.folders.iter().filter_map(|f| scan::closest(&roots, f)).collect();
            let Some((root, (project, worktree))) = places.iter().find(|(_, (_, worktree))| *worktree).or(places.first()) else { continue };
            let starter = l.pids.iter().find_map(|pid| pids.get(pid));
            let preview = *worktree || starter.is_some();
            if preview && now - l.since < SETTLED_MS {
                continue;
            }
            let agent = match starter {
                Some(id) => summaries.iter().find(|a| a.id == *id),
                None => summaries.iter().filter(|a| *worktree && a.worktree.as_ref().is_some_and(|w| Path::new(&w.path) == root.as_path())).max_by_key(|a| a.last_activity_at),
            };
            taken.insert(l.port);
            let host = if l.ip.is_unspecified() { "127.0.0.1".to_owned() } else { l.ip.to_string() };
            all.push(Candidate {
                id: id_of(&format!("port {} {}", project.id, l.port)),
                project_id: project.id.clone(),
                name: None,
                address: Address { https: false, host, port: l.port, rest: "/".to_owned() },
                here: true,
                kind: if preview { PageKind::Preview } else { PageKind::App },
                agent: agent.map(|a| AgentRef { id: a.id.clone(), title: a.title.clone(), host_id: None }),
                since: Some(l.since),
                owner: Some(l.owner),
            });
        }

        for p in projects.values() {
            for address in p.dev_urls.iter().filter_map(|u| Address::parse(u).ok()).filter(|a| !a.lets_in()) {
                let here = address.is_here();
                if here && taken.contains(&address.port) {
                    continue;
                }
                let id = id_of(&format!("url {} {}", p.id, address.url()));
                all.push(Candidate { id, project_id: p.id.clone(), name: None, address, here, kind: PageKind::App, agent: None, since: None, owner: None });
            }
        }
        all
    }

    /// Pictures of previews that have none, or an old one; one after the other.
    fn take_pictures(self: &Arc<Self>) {
        let due: Vec<(String, String)> = {
            let mut pages = self.pages.lock();
            let now = now_ms();
            let old = |l: &&Live| l.page.kind == PageKind::Preview && l.page.picture.is_none_or(|at| now - at > PICTURE_MS);
            let rests = |l: &&Live| pages.tried.get(&l.page.id).is_none_or(|at| at.elapsed() > PICTURE_AGAIN);
            let due: Vec<_> = pages.live.values().filter(old).filter(rests).map(|l| (l.page.id.clone(), l.page.url.clone())).collect();
            pages.tried.extend(due.iter().map(|(id, _)| (id.clone(), Instant::now())));
            due
        };
        if due.is_empty() {
            return;
        }
        let me = self.clone();
        self.handle().spawn(async move {
            for (id, url) in due {
                if let Err(err) = me.take_picture(&id, &url).await {
                    tracing::debug!(page = %id, %err, "no picture of a running page");
                }
            }
        });
    }

    async fn take_picture(&self, id: &str, url: &str) -> ApiResult<()> {
        let shot = self.orch()?.call(None, "browser.picture".to_owned(), json!({ "url": url })).await?;
        let bytes = base64::engine::general_purpose::STANDARD.decode(shot["data"].as_str().unwrap_or_default()).map_err(|e| ApiError::internal(e.to_string()))?;
        {
            let mut pages = self.pages.lock();
            // Gone meanwhile, or somewhere else.
            if pages.live.get(id).is_none_or(|l| l.page.url != url) {
                return Ok(());
            }
            private_dir(&pages.dir)?;
            std::fs::write(pages.picture(id), bytes)?;
            let at = pages.picture_at(id);
            if let Some(live) = pages.live.get_mut(id) {
                live.page.picture = at;
            }
        }
        self.pages_changed();
        Ok(())
    }
}

/// Only for this user: pictures show whatever the page shows.
fn private_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// What an agent reads after it reported a page.
pub(crate) fn tool_text(done: &Value) -> String {
    let (id, url) = (done["id"].as_str().unwrap_or_default(), done["url"].as_str().unwrap_or_default());
    let from = match done["reach"].as_str() {
        Some("host") => "It opens only on this computer, not on the user's phone; Coocoo tells them.",
        Some("home") => "It opens in the network of this computer.",
        _ => "It opens from everywhere.",
    };
    format!("The user finds it beside the Feed, under “Running”, as long as it answers: page {id}, {url}. {from} Withdraw it when you stop it.")
}
