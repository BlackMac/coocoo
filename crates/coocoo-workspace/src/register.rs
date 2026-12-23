//! Make a folder a project, whatever is there already (`fleet.projectAdd`): the folder may exist
//! or be made, get a git repository or be cloned. Unlike `projects.add` it can be repeated: a
//! folder that is a project comes back as it is. Nothing that was there before is written over or
//! removed; what a failed attempt made itself goes again.

use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use coocoo_proto::{ApiError, ApiResult, Project};
use serde::{Deserialize, Serialize};

use crate::projects::{Emit, clone_into};
use crate::{Workspace, fs, git};

/// Unknown fields are refused: what a newer host asks for must not be dropped silently.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Register {
    /// Absolute, or below the home directory with `~`.
    path: String,
    /// Of a new project only; default: the folder's name.
    name: Option<String>,
    /// Make the folder (with missing parents) when it does not exist.
    #[serde(default)]
    create: bool,
    /// `git init`, unless the folder is in a repository already.
    #[serde(default)]
    git_init: bool,
    /// Clone this into the folder, which must be missing or empty.
    clone_url: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Repository {
    None,
    /// It was in one before.
    Present,
    Initialized,
    Cloned,
}

#[derive(Debug)]
pub struct Registered {
    pub project: Project,
    /// It was not a project of this host before.
    pub new: bool,
    pub folder_created: bool,
    pub repository: Repository,
    /// The repository that made `gitInit` unnecessary.
    pub inside: Option<PathBuf>,
}

/// `path` as an absolute one of this host.
pub fn absolute(path: &str) -> ApiResult<PathBuf> {
    let path = path.trim();
    if !(path.starts_with('/') || path == "~" || path.starts_with("~/")) {
        return Err(ApiError::invalid(format!("`{path}` is not an absolute path: give the full path on that host, or start with `~/`")));
    }
    let path = fs::expand(path);
    if path.components().any(|c| c == Component::ParentDir) {
        return Err(ApiError::invalid("give the path without `..`"));
    }
    Ok(path)
}

/// Why `path` cannot be used.
fn reason(path: &Path, err: std::io::Error) -> ApiError {
    let at = path.display();
    match err.kind() {
        ErrorKind::PermissionDenied => ApiError::new("forbidden", format!("no permission for {at} on this host ({err})")),
        ErrorKind::AlreadyExists => ApiError::conflict(format!("something that is no folder is at {at} already (a broken link?)")),
        _ => ApiError::conflict(format!("{at}: {err}")),
    }
}

/// `dir` with the links of its existing part resolved, and the directories missing on the way to
/// it, itself first.
async fn locate(dir: &Path) -> ApiResult<(PathBuf, Vec<PathBuf>)> {
    let mut missing = Vec::new();
    for at in dir.ancestors() {
        match tokio::fs::metadata(at).await {
            Ok(meta) if meta.is_dir() => {
                let base = tokio::fs::canonicalize(at).await.map_err(|e| reason(at, e))?;
                let resolved = |p: &Path| p.strip_prefix(at).map_or_else(|_| p.to_owned(), |rest| base.join(rest));
                // Joining an empty rest would add a slash.
                let dir = if missing.is_empty() { base.clone() } else { resolved(dir) };
                return Ok((dir, missing.iter().map(|p: &PathBuf| resolved(p)).collect()));
            }
            Ok(_) => return Err(ApiError::invalid(format!("{} is a file, not a folder", at.display()))),
            Err(err) if matches!(err.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => missing.push(at.to_owned()),
            Err(err) => return Err(reason(at, err)),
        }
    }
    Err(ApiError::invalid(format!("{} cannot be reached", dir.display())))
}

/// The repository `dir` is in, if any. An error when git is missing or cannot tell, so that
/// `git init` never runs on a repository git has trouble with.
async fn repository(dir: &Path) -> ApiResult<Option<PathBuf>> {
    let found = git::run(dir, &["rev-parse", "--absolute-git-dir"]).await?;
    if found.ok {
        let top = git::run(dir, &["rev-parse", "--show-toplevel"]).await?;
        let line = if top.ok && !top.stdout.is_empty() { top.stdout_line() } else { found.stdout_line() };
        return Ok(Some(PathBuf::from(line)));
    }
    let why = found.error_text();
    if why.contains("not a git repository (or any") && tokio::fs::symlink_metadata(dir.join(".git")).await.is_err() {
        return Ok(None);
    }
    Err(ApiError::conflict(format!("git cannot tell whether {} is a repository, so nothing was changed: {why}", dir.display())))
}

/// `git init` where [`repository`] found none.
async fn init(dir: &Path) -> ApiResult<()> {
    let out = git::run(dir, &["init", "--quiet"]).await?;
    if out.ok {
        return Ok(());
    }
    // There was no `.git` before: what is there now is the failed attempt's.
    let _ = tokio::fs::remove_dir_all(dir.join(".git")).await;
    Err(ApiError::conflict(format!("git init failed in {}: {}", dir.display(), out.error_text())))
}

impl Workspace {
    pub async fn register(self: &Arc<Self>, p: Register) -> ApiResult<Registered> {
        self.ensure_started();
        let clone = p.clone_url.as_deref().map(str::trim).filter(|url| !url.is_empty());
        if clone.is_some() && p.git_init {
            return Err(ApiError::invalid("a clone is a repository already: give either `cloneUrl` or `gitInit`"));
        }
        let wanted = absolute(&p.path)?;
        let (dir, missing) = locate(&wanted).await?;
        let path = dir.to_str().ok_or_else(|| ApiError::invalid("the path is not valid UTF-8"))?;
        let known = self.projects().into_iter().find(|project| project.path == path);
        if let Some(project) = known {
            return self.registered(project.id, false, false, None, None).await;
        }
        if missing.is_empty() {
            drop(tokio::fs::read_dir(&dir).await.map_err(|e| reason(&dir, e))?);
        } else if !p.create && clone.is_none() {
            return Err(ApiError::new("not_found", format!("the folder {} does not exist on this host; `create: true` makes it", wanted.display())));
        }
        // Asked before anything is made, where the folder is or will be.
        let base = missing.last().and_then(|top| top.parent()).unwrap_or(&dir);
        let inside = if p.git_init { repository(base).await? } else { None };

        let work = async {
            if !missing.is_empty() {
                let parent = dir.parent().unwrap_or(&dir);
                tokio::fs::create_dir_all(parent).await.map_err(|e| reason(parent, e))?;
            }
            let made = if let Some(url) = clone {
                clone_into(url, &dir).await?;
                Some(Repository::Cloned)
            } else {
                if !missing.is_empty() {
                    tokio::fs::create_dir(&dir).await.map_err(|e| reason(&dir, e))?;
                }
                if p.git_init && inside.is_none() {
                    init(&dir).await?;
                    Some(Repository::Initialized)
                } else {
                    None
                }
            };
            let (id, new) = self.insert(path.to_owned(), p.name)?;
            Ok((id, new, made))
        };
        match work.await {
            Ok((id, new, made)) => self.registered(id, new, !missing.is_empty(), made, inside).await,
            Err(err) => {
                // Only what is empty goes, so nothing anybody put there meanwhile.
                for dir in &missing {
                    let _ = tokio::fs::remove_dir(dir).await;
                }
                Err(err)
            }
        }
    }

    async fn registered(&self, id: String, new: bool, folder_created: bool, made: Option<Repository>, inside: Option<PathBuf>) -> ApiResult<Registered> {
        let project = self.refresh(&id, if new { Emit::Always } else { Emit::IfChanged }).await?;
        let repository = made.unwrap_or(if project.git.is_some() { Repository::Present } else { Repository::None });
        Ok(Registered { project, new, folder_created, repository, inside })
    }
}
