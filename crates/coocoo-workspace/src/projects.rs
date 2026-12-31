//! Projects registry, method dispatch and git operations bound to projects.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};

use coocoo_proto::error::{ok, params};
use coocoo_proto::util::{new_id, now_ms, read_json, write_json_atomic};
use coocoo_proto::{ApiError, ApiResult, Emitter, Paths, Project, WorktreeRef, events};
use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::fs::expand;
use crate::watch::{Kind, Queue, Watches};
use crate::{Workspace, actions, diff, fs, git, icon, persona, watch};

#[derive(Default)]
pub(crate) struct State {
    pub projects: Vec<Project>,
    /// Project id → git metadata paths currently watched for it.
    watched: HashMap<String, Vec<PathBuf>>,
    /// Project id → paths watched for its `.coocoo` files.
    watched_config: HashMap<String, Vec<PathBuf>>,
}

pub(crate) fn create(emitter: Emitter, paths: &Paths) -> Arc<Workspace> {
    let file = paths.data_dir.join("projects.json");
    let mut projects: Vec<Project> = match read_json(&file) {
        Ok(list) => list.unwrap_or_default(),
        Err(err) => {
            let backup = file.with_extension("json.corrupt");
            tracing::warn!("cannot read {}: {err}; moved aside to {}", file.display(), backup.display());
            let _ = std::fs::rename(&file, &backup);
            Vec::new()
        }
    };
    for project in &mut projects {
        project.host_id = emitter.host_id().to_owned();
        project.git = None;
        project.icon = None;
        project.actions = Vec::new();
        project.action_errors = Vec::new();
        project.persona = None;
        project.persona_errors = Vec::new();
    }
    let ws = Arc::new(Workspace {
        emitter,
        data_dir: paths.data_dir.clone(),
        file,
        state: Mutex::new(State { projects, ..State::default() }),
        watches: Watches::new(),
        refresh_locks: Mutex::new(HashMap::new()),
        github: Arc::default(),
        started: AtomicBool::new(false),
    });
    if tokio::runtime::Handle::try_current().is_ok() {
        ws.ensure_started();
    }
    ws
}

/// Serializes the refreshes of a project, and counts those that began.
#[derive(Default)]
pub(crate) struct RefreshLock {
    running: tokio::sync::Mutex<()>,
    begun: AtomicU64,
}

impl RefreshLock {
    async fn lock(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.running.lock().await
    }
}

#[derive(Deserialize)]
struct IdParams {
    id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct AddParams {
    path: String,
    name: Option<String>,
    /// Create `path` as a new, empty directory first; it must not exist.
    #[serde(default)]
    create: bool,
    /// `git clone` this URL into `path` first; `path` must not exist or be empty.
    clone_url: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct UpdateParams {
    id: String,
    name: Option<String>,
    dev_urls: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct CwdBaseParams {
    cwd: String,
    base: Option<String>,
}

#[derive(Deserialize)]
struct LogParams {
    cwd: String,
    limit: Option<u32>,
}

#[derive(Deserialize)]
struct CommitParams {
    cwd: String,
    message: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct MergeParams {
    project_id: String,
    branch: String,
    /// The worktree that has the branch, to refuse one of another repository.
    path: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectParams {
    project_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct FastForwardParams {
    project_id: String,
    path: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConflictsParams {
    project_id: String,
    paths: Option<Vec<String>>,
}

#[derive(Deserialize)]
struct PrStateParams {
    url: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrCreateParams {
    project_id: String,
    path: String,
    title: String,
    #[serde(default)]
    body: String,
    #[serde(default)]
    draft: bool,
    base: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PrMergeParams {
    project_id: String,
    path: String,
    method: coocoo_proto::MergeMethod,
    #[serde(default)]
    delete_branch: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeCreateParams {
    project_id: String,
    branch: Option<String>,
    base: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct WorktreeRemoveParams {
    project_id: String,
    path: String,
    #[serde(default)]
    delete_branch: bool,
}

#[derive(Deserialize)]
struct FsListParams {
    path: Option<String>,
    #[serde(default)]
    hidden: bool,
}

#[derive(Deserialize)]
struct FsReadParams {
    path: String,
    #[serde(default)]
    offset: u64,
    length: Option<usize>,
}

#[derive(Deserialize)]
struct FsCancelParams {
    path: String,
    root: Option<String>,
}

/// Emit `project.updated` only when something visible changed, or always.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Emit {
    IfChanged,
    Always,
}

impl Workspace {
    pub(crate) async fn handle(self: &Arc<Self>, method: &str, p: Value) -> ApiResult<Value> {
        self.ensure_started();
        match method {
            "projects.list" => ok(self.projects()),
            "projects.get" => ok(self.get(&params::<IdParams>(p)?.id)?),
            "projects.add" => {
                let p: AddParams = params(p)?;
                let dir = expand(&p.path);
                if let Some(url) = p.clone_url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
                    clone_into(url, &dir).await?;
                } else if p.create {
                    create_dir(&dir).await?;
                }
                ok(self.add(&dir, p.name).await?)
            }
            "projects.update" => ok(self.update(params(p)?)?),
            "projects.remove" => {
                self.remove(&params::<IdParams>(p)?.id)?;
                ok(json!({}))
            }
            "projects.refresh" => ok(self.refresh(&params::<IdParams>(p)?.id, Emit::IfChanged).await?),
            "projects.icon" => {
                let project = self.get(&params::<IdParams>(p)?.id)?;
                let found = project.icon.as_ref().ok_or_else(|| ApiError::not_found(format!("icon of {}", project.name)))?;
                ok(icon::read(Path::new(&project.path), found).await?)
            }
            "projects.personaAvatar" => {
                let project = self.get(&params::<IdParams>(p)?.id)?;
                ok(persona::read_avatar(Path::new(&project.path), project.persona.as_ref()).await?)
            }
            "git.diff" => {
                let p: CwdBaseParams = params(p)?;
                ok(diff::diff(&expand(&p.cwd), p.base.as_deref()).await?)
            }
            "git.diffStat" => {
                let p: CwdBaseParams = params(p)?;
                ok(diff::diff_stat(&expand(&p.cwd), p.base.as_deref()).await?)
            }
            "git.log" => {
                let p: LogParams = params(p)?;
                let top = git::toplevel(&expand(&p.cwd)).await?;
                let limit = p.limit.unwrap_or(20).clamp(1, 1000);
                ok(git::log(&top, limit).await?.into_iter().map(|e| e.commit).collect::<Vec<_>>())
            }
            "git.commit" => {
                let p: CommitParams = params(p)?;
                ok(self.commit(&expand(&p.cwd), &p.message).await?)
            }
            "git.merge" => {
                let p: MergeParams = params(p)?;
                if let Some(path) = &p.path {
                    self.worktree_at(&p.project_id, path).await?;
                }
                let (ok_, output) = self.merge(&p.project_id, &p.branch).await?;
                ok(json!({ "ok": ok_, "output": output }))
            }
            "git.fetch" => {
                let (ok_, output) = self.fetch(&params::<ProjectParams>(p)?.project_id).await?;
                ok(json!({ "ok": ok_, "output": output }))
            }
            "git.fastForward" => {
                let p: FastForwardParams = params(p)?;
                let (ok_, output) = self.fast_forward(&p.project_id, &p.path).await?;
                ok(json!({ "ok": ok_, "output": output }))
            }
            "git.resetToBase" => {
                let p: FastForwardParams = params(p)?;
                let (ok_, output) = self.reset_to_base(&p.project_id, &p.path).await?;
                ok(json!({ "ok": ok_, "output": output }))
            }
            "git.push" => {
                let p: FastForwardParams = params(p)?;
                let pushed = self.push(&p.project_id, &p.path).await?;
                ok(json!({ "ok": pushed.ok, "output": pushed.output, "rejected": pushed.rejected }))
            }
            "git.outgoing" => {
                let p: FastForwardParams = params(p)?;
                ok(self.outgoing(&p.project_id, &p.path).await?)
            }
            "git.prStatus" => {
                let p: FastForwardParams = params(p)?;
                ok(self.pr_status(&p.project_id, &p.path).await?)
            }
            "git.prState" => {
                let p: PrStateParams = params(p)?;
                ok(crate::github::pr_state(&p.url).await?)
            }
            "git.conflicts" => {
                let p: ConflictsParams = params(p)?;
                ok(self.conflicts(&p.project_id, p.paths).await?)
            }
            "git.change" | "git.pin" | "git.releases" | "git.landed" => self.landing_method(method, p).await,
            "git.prCreate" => {
                let p: PrCreateParams = params(p)?;
                ok(self.pr_create(&p.project_id, &p.path, &p.title, &p.body, p.draft, p.base).await?)
            }
            "git.prMerge" => {
                let p: PrMergeParams = params(p)?;
                let (ok_, output) = self.pr_merge(&p.project_id, &p.path, p.method, p.delete_branch).await?;
                ok(json!({ "ok": ok_, "output": output }))
            }
            "git.worktreeCreate" => {
                let p: WorktreeCreateParams = params(p)?;
                ok(self.worktree_create(&p.project_id, p.branch, p.base).await?)
            }
            "git.worktreeRemove" => {
                let p: WorktreeRemoveParams = params(p)?;
                self.worktree_remove(&p.project_id, &p.path, p.delete_branch).await?;
                ok(json!({}))
            }
            "fs.list" => {
                let p: FsListParams = params(p)?;
                ok(fs::list(p.path.as_deref(), p.hidden).await?)
            }
            "fs.read" => {
                let p: FsReadParams = params(p)?;
                ok(fs::read(&p.path, p.offset, p.length).await?)
            }
            "fs.upload" => ok(fs::upload(params(p)?).await?),
            "fs.uploadCancel" => {
                let p: FsCancelParams = params(p)?;
                fs::upload_cancel(&p.path, p.root.as_deref()).await?;
                ok(json!({}))
            }
            _ => Err(ApiError::unknown_method(method)),
        }
    }

    /// Start the debounced refresh task and the initial git scan (once, inside a runtime).
    pub(crate) fn ensure_started(self: &Arc<Self>) {
        if self.started.swap(true, Ordering::AcqRel) {
            return;
        }
        tokio::spawn(refresh_loop(Arc::downgrade(self), self.watches.queue()));
        for project in self.projects() {
            self.watches.schedule(&project.id, Kind::Git);
        }
    }

    pub(crate) fn get(&self, id: &str) -> ApiResult<Project> {
        self.state
            .lock()
            .projects
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| ApiError::not_found(format!("project {id}")))
    }

    /// Persist the registry (git info, icon, actions and persona are runtime state and not stored).
    fn save(&self, projects: &[Project]) -> ApiResult<()> {
        let stored: Vec<Project> = projects
            .iter()
            .map(|p| Project {
                git: None,
                icon: None,
                actions: Vec::new(),
                action_errors: Vec::new(),
                persona: None,
                persona_errors: Vec::new(),
                ..p.clone()
            })
            .collect();
        write_json_atomic(&self.file, &stored).map_err(ApiError::from)
    }

    /// The project `id` and `raw` as a folder it may have: an existing directory, canonicalised,
    /// that no other project uses (`conflict`).
    pub async fn check_folder(&self, id: &str, raw: &str) -> ApiResult<(Project, String)> {
        let project = self.get(id)?;
        let path = project_dir(&expand(raw)).await?;
        refuse_taken(&self.state.lock().projects, id, &path)?;
        Ok((project, path))
    }

    /// Give the project `id` the folder `path` (from [`Self::check_folder`]): what is derived from
    /// it and the file watches follow before this returns.
    pub async fn set_folder(&self, id: &str, path: &str) -> ApiResult<Project> {
        {
            // A refresh under way still belongs to the old folder: let it finish first.
            let lock = self.refresh_lock(id);
            let _guard = lock.lock().await;
            let mut state = self.state.lock();
            refuse_taken(&state.projects, id, path)?;
            let at = state.projects.iter().position(|p| p.id == id).ok_or_else(|| ApiError::not_found(format!("project {id}")))?;
            let old = std::mem::replace(&mut state.projects[at].path, path.to_owned());
            if let Err(err) = self.save(&state.projects) {
                state.projects[at].path = old;
                return Err(err);
            }
            let project = &mut state.projects[at];
            (project.git, project.icon) = (None, None);
            apply_config(project, actions::Loaded::default(), persona::Loaded::default());
        }
        self.refresh(id, Emit::Always).await
    }

    async fn add(self: &Arc<Self>, raw: &Path, name: Option<String>) -> ApiResult<Project> {
        let path = project_dir(raw).await?;
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty());
        let (id, new) = self.insert(path, name.clone())?;
        if !new && let Some(name) = name {
            self.update(UpdateParams { id: id.clone(), name: Some(name), dev_urls: None })?;
        }
        self.refresh(&id, if new { Emit::Always } else { Emit::IfChanged }).await
    }

    /// The id of the project in the folder `path` (canonical), added with `name` (default: the
    /// folder's) unless there is one: then `false`, and it stays as it is.
    pub(crate) fn insert(&self, path: String, name: Option<String>) -> ApiResult<(String, bool)> {
        let name = name.map(|n| n.trim().to_owned()).filter(|n| !n.is_empty()).unwrap_or_else(|| {
            Path::new(&path).file_name().map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned())
        });
        let project = Project {
            id: new_id(),
            host_id: self.emitter.host_id().to_owned(),
            name,
            path,
            added_at: now_ms(),
            git: None,
            dev_urls: Vec::new(),
            icon: None,
            actions: Vec::new(),
            action_errors: Vec::new(),
            persona: None,
            persona_errors: Vec::new(),
        };
        let mut state = self.state.lock();
        if let Some(existing) = state.projects.iter().find(|p| p.path == project.path) {
            return Ok((existing.id.clone(), false));
        }
        let id = project.id.clone();
        state.projects.push(project);
        if let Err(err) = self.save(&state.projects) {
            state.projects.pop();
            return Err(err);
        }
        Ok((id, true))
    }

    fn update(&self, p: UpdateParams) -> ApiResult<Project> {
        let project = {
            let mut state = self.state.lock();
            let project = state
                .projects
                .iter_mut()
                .find(|x| x.id == p.id)
                .ok_or_else(|| ApiError::not_found(format!("project {}", p.id)))?;
            if let Some(name) = p.name {
                let name = name.trim();
                if name.is_empty() {
                    return Err(ApiError::invalid("name must not be empty"));
                }
                project.name = name.to_owned();
            }
            if let Some(urls) = p.dev_urls {
                project.dev_urls = urls.into_iter().map(|u| u.trim().to_owned()).filter(|u| !u.is_empty()).collect();
            }
            let project = project.clone();
            self.save(&state.projects)?;
            project
        };
        self.emitter.emit(events::PROJECT_UPDATED, &project);
        Ok(project)
    }

    fn remove(&self, id: &str) -> ApiResult<()> {
        let (git_paths, config_paths) = {
            let mut state = self.state.lock();
            let before = state.projects.len();
            state.projects.retain(|p| p.id != id);
            if state.projects.len() == before {
                return Err(ApiError::not_found(format!("project {id}")));
            }
            self.save(&state.projects)?;
            (state.watched.remove(id).unwrap_or_default(), state.watched_config.remove(id).unwrap_or_default())
        };
        self.watches.remove(id, Kind::Git, &git_paths);
        self.watches.remove(id, Kind::Config, &config_paths);
        self.refresh_locks.lock().remove(id);
        self.emitter.emit(events::PROJECT_REMOVED, &json!({ "id": id }));
        Ok(())
    }

    fn refresh_lock(&self, id: &str) -> Arc<RefreshLock> {
        self.refresh_locks.lock().entry(id.to_owned()).or_default().clone()
    }

    /// Recompute a project's git info, icon, actions and persona, re-sync its watches and emit
    /// when it changed. Those who ask while one is under way share the next one.
    pub(crate) async fn refresh(&self, id: &str, emit: Emit) -> ApiResult<Project> {
        let lock = self.refresh_lock(id);
        let asked = lock.begun.load(Ordering::Acquire);
        let _guard = lock.lock().await;
        if emit == Emit::IfChanged && lock.begun.load(Ordering::Acquire) > asked {
            // Began after this call, and is over.
            return self.get(id);
        }
        lock.begun.fetch_add(1, Ordering::AcqRel);
        let path = PathBuf::from(self.get(id)?.path);
        let (info, found_icon, (actions, persona)) = tokio::join!(Box::pin(git::info(&path)), icon::find(&path), load_config(&path));
        let mut info = match info {
            Ok(info) => Some(info),
            // What was known stays, watches too.
            Err(err) => {
                tracing::warn!(project = id, %err, "cannot look at the repository now");
                None
            }
        };
        let targets = match &mut info {
            Some(Some(info)) => {
                self.github.decorate(info);
                git::git_dirs(&path).await.map(|(git_dir, common)| watch::targets(&git_dir, &common))
            }
            Some(None) => Some(Vec::new()),
            None => None,
        };

        let (project, changed) = {
            let mut state = self.state.lock();
            let project = state
                .projects
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or_else(|| ApiError::not_found(format!("project {id}")))?;
            let config_changed = apply_config(project, actions, persona);
            let info = info.unwrap_or_else(|| project.git.clone());
            let changed = config_changed || !same_json(&project.git, &info) || project.icon != found_icon;
            project.git = info;
            project.icon = found_icon;
            (project.clone(), changed)
        };
        if let Some(targets) = targets {
            self.sync_watches(id, Kind::Git, targets);
        }
        self.sync_watches(id, Kind::Config, watch::config_targets(&path));

        if changed || emit == Emit::Always {
            self.emitter.emit(events::PROJECT_UPDATED, &project);
        }
        Ok(project)
    }

    /// Re-read only the `.coocoo` files (one changed on disk) and emit when that changed.
    async fn reload_config(&self, id: &str) -> ApiResult<()> {
        let lock = self.refresh_lock(id);
        let _guard = lock.lock().await;
        let path = PathBuf::from(self.get(id)?.path);
        let (actions, persona) = load_config(&path).await;
        let project = {
            let mut state = self.state.lock();
            let project = state
                .projects
                .iter_mut()
                .find(|p| p.id == id)
                .ok_or_else(|| ApiError::not_found(format!("project {id}")))?;
            apply_config(project, actions, persona).then(|| project.clone())
        };
        // `.coocoo` may have just appeared or gone.
        self.sync_watches(id, Kind::Config, watch::config_targets(&path));
        if let Some(project) = project {
            self.emitter.emit(events::PROJECT_UPDATED, &project);
        }
        Ok(())
    }

    /// Make the project's watches of `kind` match `targets`.
    fn sync_watches(&self, id: &str, kind: Kind, targets: Vec<watch::Target>) {
        fn paths(state: &mut State, kind: Kind) -> &mut HashMap<String, Vec<PathBuf>> {
            match kind {
                Kind::Git => &mut state.watched,
                Kind::Config => &mut state.watched_config,
            }
        }
        let old = {
            let mut state = self.state.lock();
            let map = paths(&mut state, kind);
            match map.get(id) {
                Some(cur) if cur.iter().eq(targets.iter().map(|t| &t.path)) => return,
                Some(_) => map.remove(id).unwrap_or_default(),
                None if targets.is_empty() => return,
                None => Vec::new(),
            }
        };
        self.watches.remove(id, kind, &old);
        let watched = self.watches.add(id, kind, &targets);
        let mut state = self.state.lock();
        if state.projects.iter().any(|p| p.id == id) {
            paths(&mut state, kind).insert(id.to_owned(), targets.into_iter().map(|t| t.path).collect());
        } else {
            drop(state);
            // Removed while we were refreshing.
            self.watches.remove(id, kind, &watched);
        }
    }

    pub(crate) fn git_project(&self, id: &str) -> ApiResult<Project> {
        let project = self.get(id)?;
        if project.git.is_none() && !Path::new(&project.path).join(".git").exists() {
            return Err(ApiError::invalid(format!("project {} ({}) is not a git repository", project.name, project.path)));
        }
        Ok(project)
    }

    /// Schedule refreshes for every project whose repository contains `top`.
    fn touch(&self, top: &Path) {
        let top = top.to_string_lossy();
        let ids: Vec<String> = self
            .state
            .lock()
            .projects
            .iter()
            .filter(|p| p.path == top || p.git.as_ref().is_some_and(|g| g.worktrees.iter().any(|w| w.path == top)))
            .map(|p| p.id.clone())
            .collect();
        for id in ids {
            self.watches.schedule(&id, Kind::Git);
        }
    }

    /// Stage and commit everything. [`ApiError::nothing_to_commit`] only when that is so: a refusing
    /// hook, a locked index and every other failure of git is a `conflict` with its message.
    async fn commit(&self, cwd: &Path, message: &str) -> ApiResult<coocoo_proto::CommitInfo> {
        if message.trim().is_empty() {
            return Err(ApiError::invalid("commit message must not be empty"));
        }
        let top = git::toplevel(cwd).await?;
        git::run_ok(&top, &["add", "-A"]).await?;
        let unchanged = git::run(&top, &["diff", "--cached", "--quiet"]).await?.ok;
        // A merge is concluded by its commit, also when it changes no file.
        if unchanged && !git::run(&top, &["rev-parse", "-q", "--verify", "MERGE_HEAD"]).await?.ok {
            return Err(ApiError::nothing_to_commit());
        }
        git::run_ok(&top, &["commit", "-q", "-m", message]).await?;
        let commit = git::log(&top, 1)
            .await?
            .into_iter()
            .next()
            .map(|e| e.commit)
            .ok_or_else(|| ApiError::internal("commit not found after git commit"))?;
        self.touch(&top);
        Ok(commit)
    }

    async fn merge(&self, project_id: &str, branch: &str) -> ApiResult<(bool, String)> {
        let project = self.git_project(project_id)?;
        if branch.is_empty() || branch.starts_with('-') {
            return Err(ApiError::invalid(format!("invalid branch `{branch}`")));
        }
        let path = PathBuf::from(&project.path);
        let out = git::run(&path, &["merge", "--no-ff", "--no-edit", branch]).await?;
        let result = if out.ok {
            (true, out.combined())
        } else {
            // Leave the checkout exactly as it was; harmless when no merge was started.
            let _ = git::run(&path, &["merge", "--abort"]).await;
            (false, out.combined())
        };
        self.refresh(project_id, Emit::IfChanged).await?;
        Ok(result)
    }

    /// `git fetch --all --prune` in the project's checkout (upstreams deleted on the remote then
    /// show as gone), then the pull request status of every linked worktree with an upstream.
    /// Never prompts: credentials come from the configured helpers/keys or the fetch fails with
    /// git's message.
    pub(crate) async fn fetch(&self, project_id: &str) -> ApiResult<(bool, String)> {
        let project = self.git_project(project_id)?;
        let path = PathBuf::from(&project.path);
        let out = git::run_network(&path, &["fetch", "--all", "--prune", "--no-auto-gc", "--quiet"]).await?;
        if out.ok {
            self.refresh_prs_after_fetch(&path).await;
        }
        self.refresh(project_id, Emit::IfChanged).await?;
        Ok((out.ok, out.combined()))
    }

    /// Fast-forward the worktree at `wt_path` to its upstream (as of the last fetch). Refused
    /// with `conflict` unless the branch has an upstream, no local commits and a clean tree.
    async fn fast_forward(&self, project_id: &str, wt_path: &str) -> ApiResult<(bool, String)> {
        let project = self.git_project(project_id)?;
        let path = PathBuf::from(&project.path);
        let wanted = expand(wt_path);
        let wanted = std::fs::canonicalize(&wanted).unwrap_or(wanted);
        let worktrees = git::worktrees(&path).await?;
        let wt = worktrees.iter().find(|w| Path::new(&w.path) == wanted).ok_or_else(|| no_worktree(&project, &wanted))?;
        let wt_path = PathBuf::from(&wt.path);
        let status = git::parse_status(&git::run_ok(&wt_path, &["status", "--porcelain=v2", "--branch", "-z"]).await?.stdout);
        let Some(upstream) = status.upstream else {
            return Err(ApiError::conflict("the branch has no upstream"));
        };
        if status.upstream_gone {
            return Err(ApiError::conflict(format!("{upstream} was deleted on the remote")));
        }
        if status.ahead > 0 {
            return Err(ApiError::conflict(format!(
                "the branch has {} commit(s) not on {upstream}; a fast-forward is not possible",
                status.ahead
            )));
        }
        if status.changed > 0 {
            return Err(ApiError::conflict(format!("{} uncommitted file(s); commit or stash them first", status.changed)));
        }
        if status.behind == 0 {
            return Ok((true, format!("Already up to date with {upstream}")));
        }
        let out = git::run(&wt_path, &["merge", "--ff-only", "-q", "@{upstream}"]).await?;
        self.refresh(project_id, Emit::IfChanged).await?;
        Ok((out.ok, out.combined()))
    }

    /// Reset the linked worktree at `wt_path` to the project checkout's branch (the base) once
    /// everything on its branch is in there, e.g. after a squash merge; a gone upstream is unset,
    /// so the next push creates the remote branch again. Refused with `conflict` on a detached
    /// HEAD, uncommitted files, an operation in progress or changes the base does not have.
    async fn reset_to_base(&self, project_id: &str, wt_path: &str) -> ApiResult<(bool, String)> {
        let project = self.git_project(project_id)?;
        let wanted = expand(wt_path);
        let wanted = std::fs::canonicalize(&wanted).unwrap_or(wanted);
        let info = git::info(Path::new(&project.path)).await?.ok_or_else(|| ApiError::conflict("not a git repository"))?;
        let wt = info.worktrees.iter().find(|w| Path::new(&w.path) == wanted).ok_or_else(|| no_worktree(&project, &wanted))?;
        if wt.is_main {
            return Err(ApiError::invalid("the project checkout has no base to reset to"));
        }
        let Some(branch) = &wt.branch else {
            return Err(ApiError::conflict("the worktree is on a detached HEAD"));
        };
        let Some(base) = info.worktrees.iter().find(|w| w.is_main).and_then(|w| w.branch.as_deref()).filter(|b| b != branch)
        else {
            return Err(ApiError::conflict("the project checkout is not on another branch"));
        };
        if wt.operation.is_some() || wt.conflicts > 0 {
            return Err(ApiError::conflict("finish or abort the operation in progress first"));
        }
        if let Some(changed) = wt.changed.filter(|n| *n > 0) {
            return Err(ApiError::conflict(format!("{changed} uncommitted file(s); commit or stash them first")));
        }
        let ahead = wt.base_ahead.unwrap_or(0);
        if ahead > 0 && !wt.changes_in_base {
            return Err(ApiError::conflict(format!("{branch} has {ahead} commit(s) with changes not in {base}")));
        }
        let path = PathBuf::from(&wt.path);
        let target = format!("refs/heads/{base}");
        let out = git::run(&path, &["reset", "--keep", "-q", &target]).await?;
        let mut output = out.combined();
        if out.ok {
            if wt.upstream_gone {
                let unset = git::run(&path, &["branch", "--unset-upstream"]).await?;
                output.push_str(&unset.combined());
            }
            if output.trim().is_empty() {
                output = format!("{branch} is at {base} now");
            }
        }
        self.refresh(project_id, Emit::IfChanged).await?;
        Ok((out.ok, output))
    }

    async fn worktree_create(
        &self,
        project_id: &str,
        branch: Option<String>,
        base: Option<String>,
    ) -> ApiResult<WorktreeRef> {
        let project = self.git_project(project_id)?;
        let path = PathBuf::from(&project.path);
        let branch = branch.map(|b| b.trim().to_owned()).filter(|b| !b.is_empty()).unwrap_or_else(|| format!("coocoo/{}", new_id()));
        if !git::run(&path, &["check-ref-format", "--branch", &branch]).await?.ok || branch.starts_with('-') {
            return Err(ApiError::invalid(format!("invalid branch name `{branch}`")));
        }
        let base = match base.map(|b| b.trim().to_owned()).filter(|b| !b.is_empty()) {
            Some(base) if base.starts_with('-') => return Err(ApiError::invalid(format!("invalid base `{base}`"))),
            Some(base) => base,
            None => current_base(&path).await?,
        };
        let dir = self
            .data_dir
            .join("worktrees")
            .join(format!("{}-{}", slug(&project.name), project.id))
            .join(slug(&branch));
        if dir.exists() {
            return Err(ApiError::conflict(format!("worktree directory {} already exists", dir.display())));
        }
        if let Some(parent) = dir.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let dir_str = dir.to_str().ok_or_else(|| ApiError::invalid("worktree path is not valid UTF-8"))?;
        git::run_ok(&path, &["worktree", "add", "-q", "-b", &branch, dir_str, &base]).await?;
        self.refresh(project_id, Emit::IfChanged).await?;
        Ok(WorktreeRef { path: dir_str.to_owned(), branch, base })
    }

    /// The main checkout of the repository the worktree `wanted` belongs to, when Coocoo created
    /// it for this project: another one than the project's once its folder was changed.
    async fn repository_of(&self, project_id: &str, wanted: &Path) -> Option<PathBuf> {
        let root = self.data_dir.join("worktrees");
        let root = std::fs::canonicalize(&root).unwrap_or(root);
        let dir = wanted.parent()?;
        if dir.parent()? != root || !dir.file_name()?.to_str()?.ends_with(&format!("-{project_id}")) || !wanted.is_dir() {
            return None;
        }
        let main = git::worktrees(wanted).await.ok()?.into_iter().find(|w| w.is_main)?;
        Some(PathBuf::from(main.path))
    }

    /// Remove a worktree of the project, also one Coocoo created before its folder was changed.
    async fn worktree_remove(&self, project_id: &str, wt_path: &str, delete_branch: bool) -> ApiResult<()> {
        let project = self.get(project_id)?;
        let wanted = expand(wt_path);
        let wanted = std::fs::canonicalize(&wanted).unwrap_or(wanted);
        let path = match self.repository_of(project_id, &wanted).await {
            Some(repository) => repository,
            None => PathBuf::from(self.git_project(project_id)?.path),
        };
        let worktrees = git::worktrees(&path).await?;
        let wt = worktrees.iter().find(|w| Path::new(&w.path) == wanted).ok_or_else(|| no_worktree(&project, &wanted))?;
        if wt.is_main {
            return Err(ApiError::invalid("cannot remove the main worktree"));
        }
        if wanted.exists() {
            git::run_ok(&path, &["worktree", "remove", "--force", &wt.path]).await?;
        } else {
            git::run_ok(&path, &["worktree", "prune"]).await?;
        }
        if delete_branch && let Some(branch) = &wt.branch {
            git::run_ok(&path, &["branch", "-D", branch]).await?;
        }
        // Drop the per-project worktrees directory once it is empty (fails harmlessly otherwise).
        if let Some(parent) = wanted.parent()
            && parent.starts_with(self.data_dir.join("worktrees"))
        {
            let _ = std::fs::remove_dir(parent);
        }
        self.refresh(project_id, Emit::IfChanged).await?;
        Ok(())
    }
}

/// `raw` as a project's folder: an existing directory, canonicalised.
async fn project_dir(raw: &Path) -> ApiResult<String> {
    let dir = tokio::fs::canonicalize(raw).await.map_err(|_| ApiError::not_found(format!("directory {}", raw.display())))?;
    if !tokio::fs::metadata(&dir).await?.is_dir() {
        return Err(ApiError::invalid(format!("{} is not a directory", dir.display())));
    }
    dir.into_os_string().into_string().map_err(|_| ApiError::invalid("path is not valid UTF-8"))
}

/// `conflict` when a project other than `id` has the folder `path`.
fn refuse_taken(projects: &[Project], id: &str, path: &str) -> ApiResult<()> {
    match projects.iter().find(|p| p.path == path && p.id != id) {
        Some(other) => Err(ApiError::conflict(format!("{path} is already the folder of the project “{}”", other.name))),
        None => Ok(()),
    }
}

/// Why the directory `path` is no worktree of `project`: gone, or of another repository, as
/// after the project's folder was changed.
pub(crate) fn no_worktree(project: &Project, path: &Path) -> ApiError {
    if path.is_dir() {
        ApiError::conflict(format!(
            "{} does not belong to the repository of the project “{}” ({}); if the project's folder was changed, use git there directly",
            path.display(),
            project.name,
            project.path
        ))
    } else {
        ApiError::not_found(format!("worktree {}", path.display()))
    }
}

/// Create `dir` as a new directory (with missing parents); `conflict` when it exists.
async fn create_dir(dir: &Path) -> ApiResult<()> {
    if let Some(parent) = dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    match tokio::fs::create_dir(dir).await {
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            Err(ApiError::conflict(format!("{} already exists", dir.display())))
        }
        other => Ok(other?),
    }
}

/// `git clone url dir`; `dir` must not exist or be an empty directory, missing parents are
/// created. On failure `dir` is left as it was before.
pub(crate) async fn clone_into(url: &str, dir: &Path) -> ApiResult<()> {
    let existed = match tokio::fs::read_dir(dir).await {
        Ok(mut entries) => {
            if entries.next_entry().await?.is_some() {
                return Err(ApiError::conflict(format!("{} is not empty", dir.display())));
            }
            true
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => false,
        Err(err) => return Err(ApiError::invalid(format!("{}: {err}", dir.display()))),
    };
    let parent = dir.parent().ok_or_else(|| ApiError::invalid("cannot clone into the root directory"))?;
    let target = dir.to_str().ok_or_else(|| ApiError::invalid("path is not valid UTF-8"))?;
    tokio::fs::create_dir_all(parent).await?;
    let out = git::run_network_within(parent, &["clone", "--quiet", "--", url, target], git::CLONE_TIMEOUT).await?;
    if out.ok {
        return Ok(());
    }
    // git removes what it wrote on failure, but not when killed by the timeout.
    if tokio::fs::try_exists(dir).await.unwrap_or(false) {
        let _ = tokio::fs::remove_dir_all(dir).await;
        if existed {
            let _ = tokio::fs::create_dir(dir).await;
        }
    }
    Err(ApiError::conflict(format!("git clone failed: {}", out.error_text())))
}

/// Current branch, or the HEAD sha when detached.
async fn current_base(path: &Path) -> ApiResult<String> {
    let out = git::run(path, &["symbolic-ref", "--short", "-q", "HEAD"]).await?;
    if out.ok && git::has_head(path).await? {
        return Ok(out.stdout_line());
    }
    let out = git::run(path, &["rev-parse", "--verify", "-q", "HEAD^{commit}"]).await?;
    if !out.ok {
        return Err(ApiError::conflict("repository has no commits yet; commit something before creating a worktree"));
    }
    Ok(out.stdout_line())
}

/// Filesystem-safe name: `coocoo/abc` → `coocoo-abc`.
fn slug(s: &str) -> String {
    let slug: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' })
        .collect();
    let slug = slug.trim_matches(|c| c == '-' || c == '.');
    if slug.is_empty() { "x".to_owned() } else { slug.to_owned() }
}

/// `.coocoo/actions.toml` and `.coocoo/persona.toml` of the project at `path`.
async fn load_config(path: &Path) -> (actions::Loaded, persona::Loaded) {
    tokio::join!(actions::load(path), persona::load(path))
}

/// Store freshly loaded `.coocoo` files in `project`; `true` when anything changed.
fn apply_config(project: &mut Project, actions: actions::Loaded, persona: persona::Loaded) -> bool {
    let changed = project.actions != actions.actions
        || project.action_errors != actions.errors
        || project.persona != persona.persona
        || project.persona_errors != persona.errors;
    project.actions = actions.actions;
    project.action_errors = actions.errors;
    project.persona = persona.persona;
    project.persona_errors = persona.errors;
    changed
}

fn same_json<T: serde::Serialize>(a: &T, b: &T) -> bool {
    match (serde_json::to_value(a), serde_json::to_value(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    }
}

/// Runs debounced refreshes until the workspace is dropped.
async fn refresh_loop(ws: Weak<Workspace>, queue: Queue) {
    while let Some(due) = queue.next_due().await {
        let Some(ws) = ws.upgrade() else { return };
        for (id, kind) in due {
            let ws = Arc::clone(&ws);
            tokio::spawn(async move {
                let result = match kind {
                    Kind::Git => ws.refresh(&id, Emit::IfChanged).await.map(drop),
                    Kind::Config => ws.reload_config(&id).await,
                };
                if let Err(err) = result
                    && err.code != "not_found"
                {
                    tracing::debug!("project {id} refresh failed: {err}");
                }
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::slug;

    #[test]
    fn slugs() {
        assert_eq!(slug("coocoo/abc"), "coocoo-abc");
        assert_eq!(slug("My Project!"), "My-Project");
        assert_eq!(slug("///"), "x");
    }
}
