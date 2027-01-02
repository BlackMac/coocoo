//! Shared daemon state and request routing.

use std::sync::Arc;
use std::sync::{OnceLock, Weak};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

use coocoo_agents::Agents;
use coocoo_insights::Insights;
use coocoo_browser::Browser;
use coocoo_proto::bus::encode_event;
use coocoo_proto::error::{ok, params};
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::insights::{Actor, ORIGIN, Origin, PEER_HOST, TOOL_AGENT, current_origin};
use coocoo_proto::{
    ApiError, ApiResult, ConnSink, Emitter, FolderChange, HostInfo, HostKind, Orchestrator, PROTOCOL_VERSION, Paths, Project, Response, RulesMove,
    events,
};
use coocoo_workspace::{Registered, Repository, Stats, Terminals, Workspace, absolute};
use parking_lot::{Mutex, RwLock};
use serde::Deserialize;
use serde::Serialize;
use serde_json::value::RawValue;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};

use crate::config::{Config, PeerConfig, PeerKind};
use crate::peer::PeerLink;

/// Daemon version (`CARGO_PKG_VERSION`).
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

pub(crate) struct App {
    pub host_id: String,
    pub token: String,
    pub paths: Paths,
    pub config: Mutex<Config>,
    pub emitter: Emitter,
    pub workspace: Arc<Workspace>,
    pub stats: Arc<Stats>,
    pub terminals: Arc<Terminals>,
    pub agents: Arc<Agents>,
    pub insights: Arc<Insights>,
    /// Web Push sender (subscriptions, VAPID).
    pub push: Arc<crate::push::Push>,
    pub browser: Arc<Browser>,
    pub pictures: crate::pictures::Pictures,
    /// Listen address and the `system.network` switch.
    pub listen: crate::network::ListenState,
    pub peers: RwLock<Vec<Arc<PeerLink>>>,
    /// Daemons linked to this one (their ids), by connection.
    pub linked_from: Mutex<std::collections::HashMap<u64, String>>,
    /// Becomes `true` once on shutdown; connection loops and the server watch it.
    pub shutdown: watch::Sender<bool>,
    /// Pre-encoded `system.resync` event for lagging connections.
    pub resync: Arc<str>,
    omp_version: OnceLock<Option<String>>,
    next_conn: AtomicU64,
    /// Sink for calls without a connection (orchestrator); everything sent to it is dropped.
    detached: ConnSink,
    /// Last logged `browser.input` per client and profile (logged at most every 10 min).
    pub input_logged: Mutex<std::collections::HashMap<String, i64>>,
    pub improver_costs: Mutex<crate::improver::Costs>,
    pub improver_example: Mutex<crate::improver::Example>,
    pub started: std::time::Instant,
}

/// Per-connection flags shared between the connection loop and request handlers.
#[derive(Default)]
pub(crate) struct ConnState {
    /// Forward only events that originated on this daemon (`system.subscribe {scope:"local"}`).
    pub scope_local: AtomicBool,
    /// The connection is a peer daemon's link: its requests are never forwarded further.
    pub peer: AtomicBool,
    /// The host id that daemon gave with `system.subscribe` (older ones give none).
    pub peer_host: Mutex<Option<String>>,
    /// `(client id, device)` the client named in `system.hello`, for the usage log.
    pub client: Mutex<Option<(String, String)>>,
    /// Addresses of the underlying TCP connection.
    pub addr: Option<crate::network::ConnAddr>,
}

impl ConnState {
    /// Who is behind a request from this connection: a person on a client, or for peer links
    /// whoever the forwarding daemon says (`Request.origin`).
    pub fn origin(&self, forwarded: Option<Origin>) -> Option<Origin> {
        if self.peer.load(Ordering::Relaxed) {
            return forwarded;
        }
        let client = self.client.lock().clone();
        Some(Origin {
            actor: coocoo_proto::insights::Actor::User,
            device: client.as_ref().map(|(_, device)| device.clone()),
            client_id: client.map(|(id, _)| id),
            agent_id: None,
            fleet: false,
            improver: None,
        })
    }
}

/// Who issued a request.
pub(crate) struct Caller {
    pub sink: ConnSink,
    pub conn: Option<Arc<ConnState>>,
    /// Who caused it (usage log); `None` for the daemon's own housekeeping.
    pub origin: Option<Origin>,
}

impl Caller {
    fn is_peer(&self) -> bool {
        self.conn.as_ref().is_some_and(|c| c.peer.load(Ordering::Relaxed))
    }
}

/// A handler result: either a value, or a peer's raw JSON passed through without re-parsing.
pub(crate) enum Reply {
    Value(Value),
    Raw(Box<RawValue>),
}

impl Reply {
    pub fn into_value(self) -> ApiResult<Value> {
        match self {
            Reply::Value(v) => Ok(v),
            Reply::Raw(raw) => serde_json::from_str(raw.get()).map_err(ApiError::internal),
        }
    }
}

/// Encode the response frame for request `id`.
pub(crate) fn encode_reply(id: u64, reply: ApiResult<Reply>) -> Arc<str> {
    let text = match reply {
        Ok(Reply::Raw(raw)) => Ok(format!("{{\"id\":{id},\"result\":{}}}", raw.get())),
        Ok(Reply::Value(v)) => serde_json::to_string(&Response::from_result(id, Ok(v))),
        Err(e) => serde_json::to_string(&Response::from_result(id, Err(e))),
    }
    .unwrap_or_else(|_| format!("{{\"id\":{id},\"error\":{{\"code\":\"internal\",\"message\":\"unencodable result\"}}}}"));
    Arc::from(text)
}

pub(crate) struct Subsystems {
    pub workspace: Arc<Workspace>,
    pub stats: Arc<Stats>,
    pub terminals: Arc<Terminals>,
    pub agents: Arc<Agents>,
    pub browser: Arc<Browser>,
    pub insights: Arc<Insights>,
}

impl App {
    pub fn new(paths: Paths, config: Config, emitter: Emitter, subsystems: Subsystems, listen: crate::network::ListenState) -> Arc<App> {
        let (detached_tx, _) = mpsc::channel(1);
        let resync = encode_event(events::SYSTEM_RESYNC, &config.host_id, &json!({})).expect("static event");
        let push = crate::push::Push::new(&paths);
        Arc::new(App {
            host_id: config.host_id.clone(),
            token: config.token.clone(),
            paths,
            config: Mutex::new(config),
            emitter,
            workspace: subsystems.workspace,
            stats: subsystems.stats,
            terminals: subsystems.terminals,
            agents: subsystems.agents,
            insights: subsystems.insights,
            browser: subsystems.browser,
            push,
            pictures: Default::default(),
            listen,
            peers: RwLock::new(Vec::new()),
            linked_from: Mutex::default(),
            shutdown: watch::Sender::new(false),
            resync,
            omp_version: OnceLock::new(),
            next_conn: AtomicU64::new(1),
            detached: ConnSink::new(0, detached_tx),
            input_logged: Mutex::new(std::collections::HashMap::new()),
            improver_costs: Mutex::default(),
            improver_example: Mutex::default(),
            started: std::time::Instant::now(),
        })
    }

    pub fn next_conn_id(&self) -> u64 {
        self.next_conn.fetch_add(1, Ordering::Relaxed)
    }

    pub fn detached_caller(&self) -> Caller {
        Caller { sink: self.detached.clone(), conn: None, origin: None }
    }

    pub fn is_shutting_down(&self) -> bool {
        *self.shutdown.borrow()
    }

    /// The links of the configured peers, not started: known as offline.
    pub fn load_peers(self: &Arc<Self>) {
        let configs = self.config.lock().peers.clone();
        self.peers.write().extend(configs.into_iter().map(|cfg| PeerLink::new(self, cfg, true)));
    }

    pub fn start_peers(&self) {
        self.peers.read().iter().for_each(|link| link.start());
    }

    pub fn stop_peers(&self) {
        let links = std::mem::take(&mut *self.peers.write());
        for link in links {
            link.stop();
        }
    }

    pub fn peer(&self, id: &str) -> Option<Arc<PeerLink>> {
        self.peers.read().iter().find(|p| p.id() == id).cloned()
    }

    /// Persist the config with the current peer list.
    pub fn save_config(&self) {
        let peers: Vec<PeerConfig> = self.peers.read().iter().map(|p| p.config()).collect();
        let mut config = self.config.lock();
        config.peers = peers;
        if let Err(err) = config.save(&self.paths) {
            tracing::error!("saving config: {err:#}");
        }
    }

    /// Publish a fleet-view event that must not travel over peer links (it describes this
    /// daemon's peers, which are not the remote's business).
    pub fn emit_fleet<T: Serialize>(&self, event: &str, data: &T) {
        if let Some(json) = encode_event(event, &self.host_id, data) {
            self.emitter.relay(event.to_owned(), self.host_id.clone(), json);
        }
    }

    /// Cleanup when a client connection goes away.
    pub fn conn_closed(&self, conn_id: u64) {
        self.listen.link_closed(conn_id);
        self.linked_from.lock().remove(&conn_id);
        self.browser.conn_closed(conn_id);
        self.stats.conn_closed(conn_id);
        self.terminals.conn_closed(conn_id);
        for peer in self.peers.read().iter() {
            peer.conn_closed(conn_id);
        }
    }

    /// Route one request: locally, or over the peer link named by `host`.
    ///
    /// A request with an origin that is not nested in another one (a client's, a peer's on
    /// behalf of a client or agent, an agent tool's) runs with that [`ORIGIN`] in scope, so domain
    /// events it causes carry the same actor, and is recorded in the usage log by the host that
    /// executes it. Nested calls (a handler calling another method) are not recorded again.
    pub async fn call(self: &Arc<Self>, caller: &Caller, host: Option<String>, method: &str, params: Value) -> ApiResult<Reply> {
        let handled = async {
            match caller.origin.clone().filter(|_| current_origin().is_none()) {
                Some(origin) => ORIGIN.scope(origin.clone(), self.route(caller, host, method, params, Some(origin))).await,
                None => self.route(caller, host, method, params, None).await,
            }
        };
        match caller.conn.as_ref().filter(|c| c.peer.load(Ordering::Relaxed)) {
            // Whoever a peer says is asking, it is somebody on that peer.
            Some(conn) => {
                let peer = conn.peer_host.lock().clone().unwrap_or_default();
                PEER_HOST.scope(peer, handled).await
            }
            None => handled.await,
        }
    }

    async fn route(self: &Arc<Self>, caller: &Caller, host: Option<String>, method: &str, params: Value, origin: Option<Origin>) -> ApiResult<Reply> {
        match host {
            Some(host) if host != self.host_id => {
                if caller.is_peer() {
                    return Err(ApiError::new("forbidden", "requests from peer links are never forwarded"));
                }
                let link = self.peer(&host).ok_or_else(|| ApiError::not_found(format_args!("host {host}")))?;
                let origin = origin.map(|o| {
                    let fleet = o.actor == Actor::Agent && o.agent_id.as_deref().is_some_and(|id| self.agents.is_fleet_coordinator(id));
                    let improver = o.agent_id.as_deref().filter(|_| o.actor == Actor::Agent).and_then(|id| self.agents.improver_allowed(id));
                    Origin { fleet, improver, ..o }
                });
                link.forward(&caller.sink, method, params, origin).await
            }
            _ => {
                let action = origin.and_then(|o| crate::insights::Action::begin(self, method, &params, o));
                let result = self.local(caller, method, params).await;
                if let Some(action) = action {
                    action.finish(self, &result);
                }
                result.map(Reply::Value)
            }
        }
    }

    async fn local(self: &Arc<Self>, caller: &Caller, method: &str, params: Value) -> ApiResult<Value> {
        let namespace = method.split_once('.').map_or(method, |(ns, _)| ns);
        match namespace {
            "system" => self.system(caller, method, params).await,
            "hosts" => self.hosts(method, params).await,
            "stats" => self.stats.dispatch(method, params, &caller.sink).await,
            "terminal" => self.terminals.dispatch(method, params, &caller.sink).await,
            "projects" if method == "projects.add" => self.add_project(params).await,
            "projects" if method == "projects.update" => ok(self.update_project(params).await?),
            "projects" if method == "projects.setPath" => self.set_project_path(params).await,
            "projects" if method == "projects.remove" && params["id"].as_str().is_some_and(|id| self.agents.is_improver_project(id)) => {
                Err(ApiError::conflict("this is the Improver's project: switch the Improver off first (Settings)"))
            }
            "improver" if method == "improver.costs" => ok(self.improver_costs(params)?),
            "improver" if method == "improver.example" => ok(self.improver_example()),
            "fleet" if method == "fleet.projectAdd" => self.fleet_project_add(params).await,
            "fleet" if method == "fleet.projectSet" => self.fleet_project_set(params).await,
            "git" if method == "git.prMerge" => {
                let merged = self.workspace.dispatch(method, params).await;
                let agents = self.agents.clone();
                tokio::spawn(async move { tokio::join!(agents.check_needs(true), agents.check_feed(true)) });
                merged
            }
            "projects" | "git" | "fs" => self.workspace.dispatch(method, params).await,
            "actions" => self.workspace.dispatch_actions(&self.terminals, method, params).await,
            "agents" | "boards" | "schedules" | "forum" | "needs" | "feed" | "pages" | "secrets" | "coordinators" | "fleet" | "improver" | "quota" | "refusals" => self.agents.dispatch(method, params).await,
            "browser" => self.browser.dispatch(method, params, &caller.sink).await,
            "push" => self.push.dispatch(self, method, params).await,
            "intro" => self.intro_method(method, params).await,
            "insights" => self.insights_method(caller, method, params).await,
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    /// `projects.add`; a project new to this host gets its coordinator
    /// ([`Agents::project_added`]), however it was added.
    async fn add_project(self: &Arc<Self>, params: Value) -> ApiResult<Value> {
        let known: Vec<String> = self.workspace.projects().into_iter().map(|p| p.id).collect();
        let added = self.workspace.dispatch("projects.add", params).await?;
        if let Ok(project) = Project::deserialize(&added)
            && !known.contains(&project.id)
        {
            self.agents.project_added(&project).await;
        }
        Ok(added)
    }

    /// `projects.update`; a coordinator without a name and the Fleet Coordinator's role name their project.
    async fn update_project(&self, params: Value) -> ApiResult<Project> {
        let project: Project = serde_json::from_value(self.workspace.dispatch("projects.update", params).await?)?;
        if let Err(err) = self.agents.project_changed(&project) {
            tracing::warn!(project = %project.id, %err, "could not save the Fleet Coordinator's new project name");
        }
        Ok(project)
    }

    /// `fleet.projectAdd`: the Fleet Coordinator makes a folder of this host a project. A method
    /// of its own, not fields of `projects.add`: older daemons ignore unknown fields but refuse
    /// unknown methods.
    async fn fleet_project_add(self: &Arc<Self>, p: Value) -> ApiResult<Value> {
        let caller = self.agents.require_fleet_coordinator()?;
        let Registered { project, new, folder_created, repository, inside } = self.workspace.register(params(p)?).await?;
        let coordinator = self.agents.fleet_project_added(&caller, &project, new).await;
        let mut notes = Vec::new();
        if !new {
            notes.push("It was a project already and was left as it is: `name`, `create`, `gitInit` and `cloneUrl` had no effect.".to_owned());
            if !std::path::Path::new(&project.path).is_dir() {
                notes.push("Its folder does not exist at the moment.".to_owned());
            }
        }
        if let Some(root) = inside {
            notes.push(format!("git init was not run: the folder is in the repository {} already.", root.display()));
        }
        if repository == Repository::Initialized {
            notes.push("The new repository has no commit yet; agents can get a worktree of their own only after the first one.".to_owned());
        }
        if coordinator.is_null() {
            notes.push(if project.persona.is_some() {
                "It has no coordinator: its persona's assistant manages the agents.".to_owned()
            } else {
                "It has no coordinator: the user switched off the one this folder had, or none was set up.".to_owned()
            });
        }
        let mut result = json!({
            "projectId": project.id,
            "host": self.host_id,
            "hostName": self.config.lock().name.clone(),
            "name": project.name,
            "path": project.path,
            "new": new,
            "folderCreated": folder_created,
            "git": repository,
            "coordinator": coordinator,
        });
        if !notes.is_empty() {
            result["note"] = json!(notes.join(" "));
        }
        Ok(result)
    }

    /// `fleet.projectSet`: the Fleet Coordinator changes a project of this host. Unknown fields
    /// are refused: what a newer host asks for must not be dropped silently.
    async fn fleet_project_set(&self, p: Value) -> ApiResult<Value> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase", deny_unknown_fields)]
        struct P {
            project_id: String,
            name: Option<String>,
            dev_urls: Option<Vec<String>>,
            path: Option<String>,
        }
        let caller = self.agents.require_fleet_coordinator()?;
        let P { project_id, name, dev_urls, path } = params(p)?;
        if name.is_none() && dev_urls.is_none() && path.is_none() {
            return Err(ApiError::invalid("nothing to change: give `name`, `devUrls` or `path`"));
        }
        // Everything is checked before anything changes.
        if name.as_deref().is_some_and(|name| name.trim().is_empty() || name.contains(char::is_control)) {
            return Err(ApiError::invalid("`name` must be one line and not empty"));
        }
        if let Some(urls) = &dev_urls {
            check_dev_urls(urls)?;
        }
        let before: Project = serde_json::from_value(self.workspace.dispatch("projects.get", json!({ "id": project_id })).await?)?;
        let path = path.as_deref().map(absolute).transpose()?;
        let mut after = before.clone();
        let mut folder = None;
        // First, as this is what may still be refused.
        if let Some(path) = path {
            let own = self.agents.coordinator_agent(&project_id).as_deref() == Some(caller.as_str());
            let change = self.change_folder(&project_id, &path.to_string_lossy(), own).await?;
            after = change.project.clone();
            folder = (before.path != after.path).then_some(change);
        }
        if name.is_some() || dev_urls.is_some() {
            let update = json!({ "id": project_id, "name": name, "devUrls": dev_urls });
            after = self.update_project(update).await?;
        }

        let urls = |p: &Project| if p.dev_urls.is_empty() { "none".to_owned() } else { p.dev_urls.join(", ") };
        let changes: Vec<(&str, String, String)> =
            [("name", before.name.clone(), after.name.clone()), ("dev URLs", urls(&before), urls(&after)), ("folder", before.path.clone(), after.path.clone())]
                .into_iter()
                .filter(|(_, old, new)| old != new)
                .collect();
        let text = changes.iter().map(|(what, old, new)| format!("{what}: {old} → {new}")).collect::<Vec<_>>().join("; ");
        if !text.is_empty() {
            self.agents.fleet_project_changed(&caller, &project_id, &text).await;
        }
        let mut result = json!({
            "projectId": project_id,
            "host": self.host_id,
            "was": before.name,
            "name": after.name,
            "path": after.path,
            "devUrls": after.dev_urls,
            "changes": changes.iter().map(|(what, old, new)| json!({ "setting": what, "old": old, "new": new })).collect::<Vec<_>>(),
            "text": text,
        });
        if let Some(FolderChange { coordinator_moved, rules, .. }) = folder {
            result["coordinator"] = json!({ "moved": coordinator_moved, "rules": rules });
            let moved = if coordinator_moved {
                "The coordinator goes on in the new folder with its next message, in a fresh session with a note about its chat so far."
            } else {
                "There was no coordinator to move along."
            };
            let rules = match rules {
                RulesMove::None => "No rules file was copied: the old folder has none, or the new one has the same.",
                RulesMove::Copied => "Its rules file .coocoo/coordinator.md was copied to the new folder; the original stays.",
                RulesMove::Kept => "Both folders have a .coocoo/coordinator.md with different rules: the one in the new folder counts now, the old one was left as it is.",
            };
            result["note"] = json!(format!("{moved} {rules} Nothing else was copied or moved, and other agents stay where they work."));
        }
        Ok(result)
    }

    /// `projects.setPath`: the project gets another folder, its coordinator moves along
    /// ([`Agents::change_project_folder`]). A method of its own, not a field of
    /// `projects.update`: older daemons ignore unknown fields but refuse unknown methods.
    async fn set_project_path(&self, p: Value) -> ApiResult<Value> {
        #[derive(Deserialize)]
        struct P {
            id: String,
            path: String,
        }
        let P { id, path } = params(p)?;
        ok(self.change_folder(&id, &path, false).await?)
    }

    /// `own`: the project's coordinator itself asks for it, in the middle of a turn.
    async fn change_folder(&self, id: &str, path: &str, own: bool) -> ApiResult<FolderChange> {
        let (project, path) = self.workspace.check_folder(id, path).await?;
        if project.path == path {
            return Ok(FolderChange { project, coordinator_moved: false, rules: RulesMove::None });
        }
        if own {
            return Err(ApiError::conflict("that is your own project: its folder cannot change while you are in a turn; the user can do it afterwards (Change folder… in the project's menu)"));
        }
        self.agents.change_project_folder(&project, &path, self.workspace.set_folder(id, &path)).await
    }

    async fn system(self: &Arc<Self>, caller: &Caller, method: &str, p: Value) -> ApiResult<Value> {
        match method {
            "system.hello" => {
                #[derive(Deserialize, Default)]
                struct Client {
                    id: String,
                    device: String,
                }
                #[derive(Deserialize, Default)]
                struct P {
                    client: Option<Client>,
                }
                let p: P = if p.is_null() { P::default() } else { params(p)? };
                if let (Some(conn), Some(client)) = (&caller.conn, p.client) {
                    *conn.client.lock() = Some((client.id.chars().take(32).collect(), crate::insights::device(&client.device).to_owned()));
                }
                ok(json!({
                    "protocol": PROTOCOL_VERSION,
                    "host": self.local_info(),
                    "hosts": self.hosts_list(),
                }))
            }
            "system.subscribe" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "lowercase")]
                enum Scope {
                    All,
                    Local,
                }
                #[derive(Deserialize)]
                struct P {
                    scope: Scope,
                    /// The peer daemon's host id.
                    host: Option<String>,
                }
                let p: P = params(p)?;
                if p.host.as_ref() == Some(&self.host_id) {
                    return Err(ApiError::invalid("a peer link cannot take this daemon's own host id"));
                }
                if let Some(conn) = &caller.conn {
                    let local = matches!(p.scope, Scope::Local);
                    conn.scope_local.store(local, Ordering::Relaxed);
                    if local {
                        let host = p.host.filter(|h| !h.is_empty());
                        if let Some(host) = &host {
                            self.linked_from.lock().insert(caller.sink.id, host.clone());
                        }
                        *conn.peer_host.lock() = host;
                        conn.peer.store(true, Ordering::Relaxed);
                        if let Some(addr) = conn.addr {
                            self.listen.link_opened(caller.sink.id, addr.local);
                        }
                    }
                }
                ok(json!({}))
            }
            "system.ping" => ok(json!({})),
            "system.network" => self.network_method(caller, p).await,
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    async fn hosts(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        match method {
            "hosts.list" => ok(self.hosts_list()),
            "hosts.add" => ok(self.add_host(params(p)?).await?),
            "hosts.remove" => {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                }
                let P { id } = params(p)?;
                if id == self.host_id {
                    return Err(ApiError::invalid("the local host cannot be removed"));
                }
                let link = {
                    let mut peers = self.peers.write();
                    let idx = peers.iter().position(|l| l.id() == id).ok_or_else(|| ApiError::not_found(format_args!("host {id}")))?;
                    peers.remove(idx)
                };
                // A Fleet Coordinator or Improver of this host has nothing to do there any more
                // (older daemons know no such method; an unreachable one is released there by the
                // user).
                let leave = |method: &'static str| tokio::time::timeout(Duration::from_secs(3), link.request(method, json!({})));
                let _ = tokio::join!(leave("fleet.leave"), leave("improver.leave"));
                link.stop();
                self.save_config();
                self.emit_fleet(events::HOST_REMOVED, &json!({ "id": id }));
                ok(json!({}))
            }
            "hosts.rename" => {
                #[derive(Deserialize)]
                struct P {
                    id: String,
                    name: String,
                }
                let P { id, name } = params(p)?;
                let name = name.trim().to_owned();
                if name.is_empty() {
                    return Err(ApiError::invalid("name must not be empty"));
                }
                if id == self.host_id {
                    self.config.lock().name = name;
                    self.save_config();
                    let info = self.local_info();
                    self.emitter.emit(events::HOST_UPDATED, &info);
                    ok(info)
                } else {
                    let link = self.peer(&id).ok_or_else(|| ApiError::not_found(format_args!("host {id}")))?;
                    link.set_name(name);
                    self.save_config();
                    let info = link.info();
                    self.emit_fleet(events::HOST_UPDATED, &info);
                    ok(info)
                }
            }
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    async fn add_host(self: &Arc<Self>, p: AddHost) -> ApiResult<HostInfo> {
        let cfg = match p {
            AddHost::Direct { url, token, name } => {
                let (url, token) = crate::peer::parse_direct(&url, token.as_deref()).map_err(ApiError::invalid)?;
                PeerConfig {
                    id: None,
                    name: clean_name(name),
                    kind: PeerKind::Direct,
                    url: Some(url),
                    token: Some(token),
                    target: None,
                    ssh_port: None,
                    remote_port: None,
                    install: false,
                }
            }
            AddHost::Ssh { target, ssh_port, remote_port, token, install, name } => {
                let target = target.trim().to_owned();
                if target.is_empty() || target.starts_with('-') || target.contains(char::is_whitespace) {
                    return Err(ApiError::invalid("invalid ssh target"));
                }
                PeerConfig {
                    id: None,
                    name: clean_name(name),
                    kind: PeerKind::Ssh,
                    url: None,
                    token: token.map(|t| t.trim().to_owned()).filter(|t| !t.is_empty()),
                    target: Some(target),
                    ssh_port,
                    remote_port,
                    install,
                }
            }
        };
        let address = cfg.address();
        if self.peers.read().iter().any(|l| l.config().address() == address) {
            return Err(ApiError::conflict(format!("{address} is already in the fleet")));
        }
        let wait = match (cfg.kind, cfg.install) {
            (PeerKind::Direct, _) => Duration::from_secs(20),
            (PeerKind::Ssh, false) => Duration::from_secs(60),
            (PeerKind::Ssh, true) => Duration::from_secs(240),
        };
        let link = PeerLink::new(self, cfg, false);
        link.start();
        if let Err(err) = link.wait_first_outcome(wait).await {
            link.stop();
            return Err(ApiError::unavailable(err));
        }
        {
            let mut peers = self.peers.write();
            let id = link.id();
            if peers.iter().any(|l| l.id() == id) {
                drop(peers);
                link.stop();
                return Err(ApiError::conflict(format!("host {id} is already in the fleet")));
            }
            link.set_registered();
            peers.push(link.clone());
        }
        self.save_config();
        let info = link.info();
        self.emit_fleet(events::HOST_UPDATED, &info);
        Ok(info)
    }

    /// `HostInfo` of this daemon.
    pub fn local_info(&self) -> HostInfo {
        HostInfo {
            id: self.host_id.clone(),
            name: self.config.lock().name.clone(),
            kind: HostKind::Local,
            online: true,
            os: Some(std::env::consts::OS.to_owned()),
            arch: Some(std::env::consts::ARCH.to_owned()),
            version: Some(VERSION.to_owned()),
            address: None,
            error: None,
            omp_version: self.omp_version.get().cloned().flatten(),
        }
    }

    fn hosts_list(&self) -> Vec<HostInfo> {
        let mut hosts = vec![self.local_info()];
        hosts.extend(self.peers.read().iter().map(|p| p.info()));
        hosts
    }

    /// Ask `omp --version` once, at the start. No request waits for it: omp can take seconds on a
    /// busy machine. Clients that were faster learn it from `host.updated`.
    pub async fn probe_omp_version(&self) {
        let configured = self.config.lock().agents.omp_path.clone();
        let version = detect_omp_version(configured).await;
        if self.omp_version.set(version).is_ok() {
            self.emitter.emit(events::HOST_UPDATED, &self.local_info());
        }
    }
}

fn clean_name(name: Option<String>) -> Option<String> {
    name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty())
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", rename_all_fields = "camelCase")]
enum AddHost {
    /// `token` may be omitted when `url` is a pairing link carrying `#token=…`.
    Direct {
        url: String,
        token: Option<String>,
        name: Option<String>,
    },
    Ssh {
        target: String,
        ssh_port: Option<u16>,
        remote_port: Option<u16>,
        token: Option<String>,
        #[serde(default)]
        install: bool,
        name: Option<String>,
    },
}

async fn detect_omp_version(configured: Option<String>) -> Option<String> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let mut candidates: Vec<std::ffi::OsString> = configured.into_iter().map(Into::into).collect();
    candidates.push("omp".into());
    if let Some(home) = home {
        candidates.push(home.join(".local/bin/omp").into());
        candidates.push(home.join(".bun/bin/omp").into());
    }
    for candidate in candidates {
        let mut cmd = tokio::process::Command::new(&candidate);
        cmd.arg("--version").stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).kill_on_drop(true);
        let Ok(Ok(out)) = tokio::time::timeout(Duration::from_secs(15), cmd.output()).await else { continue };
        if !out.status.success() {
            continue;
        }
        let text = String::from_utf8_lossy(&out.stdout);
        let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
        // `omp/18.12.3`, `omp 18.12.3` or `omp v18.12.3`.
        let version = line.strip_prefix("omp").unwrap_or(line).trim_start_matches(['/', ' ']);
        let version = version.strip_prefix('v').unwrap_or(version);
        if !version.is_empty() {
            return Some(version.to_owned());
        }
    }
    None
}

/// [`Orchestrator`] handed to the agents subsystem.
pub(crate) struct Orch {
    pub app: Weak<App>,
    pub host_id: String,
}

impl Orchestrator for Orch {
    fn call(&self, host: Option<String>, method: String, params: Value) -> BoxFuture<'_, ApiResult<Value>> {
        Box::pin(async move {
            let app = self.app.upgrade().ok_or_else(|| ApiError::unavailable("daemon is shutting down"))?;
            let mut caller = app.detached_caller();
            // An agent's host tool acts for that agent; anything else here is the daemon's own
            // housekeeping (or nested in a request whose origin is already in scope).
            caller.origin = TOOL_AGENT.try_with(|id| Origin::agent(id.clone())).ok();
            app.call(&caller, host, &method, params).await?.into_value()
        })
    }

    fn local_host_id(&self) -> String {
        self.host_id.clone()
    }
}

/// Dev URLs as an agent may set them: whole, one per address (clients key their list by them).
fn check_dev_urls(urls: &[String]) -> ApiResult<()> {
    for (at, url) in urls.iter().enumerate() {
        let url = url.trim();
        let host = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://"));
        if host.is_none_or(str::is_empty) || url.contains(|c: char| c.is_whitespace() || c.is_control()) {
            return Err(ApiError::invalid(format!("`{url}` is not a full http(s) URL, like http://localhost:5173")));
        }
        if urls[..at].iter().any(|other| other.trim() == url) {
            return Err(ApiError::invalid(format!("`{url}` is in `devUrls` twice")));
        }
    }
    Ok(())
}
