//! Whether a change is in the project's main branch and in a release (`git.change`, `git.landed`,
//! `git.releases`), for the Feed. Decided from git and GitHub alone, so it works when the branch is
//! gone, and after a squash or rebase made other commits of it.
//!
//! What this module needs to keep in the repository has refs of its own below `refs/coocoo/`: the
//! commit of a change that waits (`feed/<id>`), and the tags of releases (`releases/<tag>`), so the
//! user's tags stay as they are.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use coocoo_proto::error::params;
use coocoo_proto::orchestrator::BoxFuture;
use coocoo_proto::{ApiError, ApiResult, FeedRelease, Landing};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::fs::expand;
use crate::{Workspace, git};

/// Commits of the main branch that are compared with a change.
const COMPARED: &str = "--max-count=500";
/// With more files than that, the comparison takes all of a commit.
const MAX_PATHS: usize = 200;
const RELEASES: usize = 30;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ReleasesParams {
    project_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ChangeParams {
    project_id: String,
    /// The worktree the change was made in; it must belong to the project's repository.
    cwd: String,
    /// The commit that completes it; else what is checked out.
    commit: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct PinParams {
    project_id: String,
    id: String,
    /// Kept in the repository until it is let go of (absent).
    commit: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Change {
    id: String,
    commit: String,
    branch: Option<String>,
    /// Address of its pull request.
    pr: Option<String>,
    /// Since when it waits (Unix ms).
    since: i64,
    /// What brought it into the main branch, as far as known.
    landed: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct LandedParams {
    project_id: String,
    changes: Vec<Change>,
    /// Look into this commit instead of the main branch.
    target: Option<String>,
    #[serde(default)]
    releases: bool,
}

/// A pull request as `gh` tells it.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Pr {
    number: u64,
    url: String,
    state: String,
    base_ref_name: String,
    head_ref_oid: String,
    merge_commit: Option<Oid>,
    merged_at: Option<String>,
    closed_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct Oid {
    oid: String,
}

const PR_FIELDS: &str = "number,url,state,baseRefName,headRefOid,mergeCommit,mergedAt,closedAt";
/// Times as Unix ms, in text.
const MS: &str = "def ms: if . then (fromdateiso8601 * 1000 | tostring) else null end;";

#[derive(Debug, Clone, Deserialize)]
struct Release {
    tag: String,
    url: String,
    /// Unix ms.
    at: i64,
    /// Published, and no pre-release.
    normal: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Here {
    commit: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    branch: Option<String>,
    /// The project's main branch is checked out.
    main: bool,
    /// There are changes that are not committed.
    dirty: bool,
}

/// The project's main branch.
struct Main {
    name: String,
    /// The remote's, if there is one.
    full: String,
}

impl Workspace {
    /// Boxed in a function of its own: inlined, its large state would be on the stack of every call,
    /// also of others.
    pub(crate) fn landing_method<'a>(&'a self, method: &'a str, p: Value) -> BoxFuture<'a, ApiResult<Value>> {
        Box::pin(async move {
            match method {
                "git.change" => self.change_here(params(p)?).await,
                "git.pin" => self.pin(params(p)?).await,
                "git.releases" => self.releases_of(&params::<ReleasesParams>(p)?.project_id).await,
                "git.landed" => self.landed(params(p)?).await,
                _ => Err(ApiError::unknown_method(method)),
            }
        })
    }

    /// `git.change`: what `cwd` has checked out.
    async fn change_here(&self, p: ChangeParams) -> ApiResult<Value> {
        let project = self.git_project(&p.project_id)?;
        let top = git::toplevel(&expand(&p.cwd)).await?;
        let common = |path: PathBuf| async move { git::git_dirs(&path).await.map(|(_, common)| common) };
        if common(top.clone()).await != common(PathBuf::from(&project.path)).await {
            return Err(ApiError::conflict(format!("{} belongs to another repository than the project {}", top.display(), project.name)));
        }
        let wanted = p.commit.as_deref().unwrap_or("HEAD");
        let commit = commit_of(&top, wanted).await?.ok_or_else(|| ApiError::invalid(format!("there is no commit {wanted}")))?;
        let branch = Some(git::run(&top, &["symbolic-ref", "--short", "-q", "HEAD"]).await?.stdout_line()).filter(|b| !b.is_empty());
        let main = main_branch(&top).await?.is_some_and(|m| branch.as_ref() == Some(&m.name));
        let dirty = !git::run_ok(&top, &["status", "--porcelain"]).await?.stdout.is_empty();
        Ok(json!(Here { commit, branch, main, dirty }))
    }

    /// `git.pin`: keep a commit although its branch goes, or let go of it.
    async fn pin(&self, p: PinParams) -> ApiResult<Value> {
        let path = PathBuf::from(self.git_project(&p.project_id)?.path);
        if p.id.is_empty() || !p.id.bytes().all(|b| b.is_ascii_alphanumeric()) {
            return Err(ApiError::invalid("not an id"));
        }
        let name = format!("refs/coocoo/feed/{}", p.id);
        match &p.commit {
            Some(commit) => git::run_ok(&path, &["update-ref", &name, "--end-of-options", commit]).await?,
            None => git::run(&path, &["update-ref", "-d", &name]).await?,
        };
        Ok(json!({}))
    }

    /// `git.releases`: what the project's repository is like, for the rule of its feed. An error
    /// means that GitHub could not be asked.
    async fn releases_of(&self, project_id: &str) -> ApiResult<Value> {
        let Ok(project) = self.git_project(project_id) else { return Ok(json!({ "git": false })) };
        let path = PathBuf::from(&project.path);
        let remotes = git::remotes(&path).await;
        let latest = match &remotes.github {
            Some(repo) => self.releases(&path, repo).await?.into_iter().find(|r| r.normal),
            None => None,
        };
        let latest = latest.map(|r| json!({ "version": version(&r.tag), "at": r.at }));
        Ok(json!({ "git": true, "remote": remotes.default.is_some(), "github": remotes.github.is_some(), "latest": latest }))
    }

    /// `git.landed`: where `changes` stand, one [`Landing`] each. The main branch is fetched first;
    /// what cannot be asked now (no network, no `gh`) leaves a change where it was known to be.
    async fn landed(&self, p: LandedParams) -> ApiResult<Value> {
        let path = PathBuf::from(self.git_project(&p.project_id)?.path);
        let remotes = git::remotes(&path).await;
        let waiting = |c: &Change| Landing { id: c.id.clone(), pr: c.pr.clone(), ..Landing::default() };
        let Some(main) = main_branch(&path).await? else {
            return Ok(json!(p.changes.iter().map(waiting).collect::<Vec<_>>()));
        };
        let target = match &p.target {
            Some(target) => commit_of(&path, target).await?.ok_or_else(|| ApiError::invalid(format!("there is no commit {target}")))?,
            None => {
                if let Some(remote) = &remotes.default {
                    let refspec = format!("+refs/heads/{}:{}", main.name, main.full);
                    let fetched = git::run_network(&path, &["fetch", "--no-tags", "--no-auto-gc", "--quiet", remote, &refspec]).await?;
                    if !fetched.ok {
                        tracing::debug!(project = %p.project_id, "cannot fetch the main branch: {}", fetched.error_text());
                    }
                }
                commit_of(&path, &main.full).await?.ok_or_else(|| ApiError::conflict(format!("{} has no commit", main.name)))?
            }
        };
        let repo = remotes.github.as_deref().filter(|_| p.target.is_none());
        let releases = match repo.filter(|_| p.releases) {
            Some(repo) => self.release_commits(&path, repo, remotes.default.as_deref().unwrap_or("origin")).await?,
            None => Vec::new(),
        };
        let mut out = Vec::with_capacity(p.changes.len());
        for change in &p.changes {
            let mut landing = waiting(change);
            let pr = match repo {
                Some(repo) if change.landed.is_none() => self.pull_request(&path, repo, change, &main).await,
                _ => None,
            };
            let mut commits = vec![change.commit.clone()];
            let mut open = false;
            if let Some(pr) = &pr {
                landing.pr = Some(pr.url.clone());
                match (pr.state.as_str(), &pr.merge_commit) {
                    // Merged into another branch, it still has to get into the main one.
                    ("MERGED", Some(merge)) => {
                        landing.merged_at = ms(&pr.merged_at).filter(|_| pr.base_ref_name == main.name);
                        commits.insert(0, merge.oid.clone());
                    }
                    ("OPEN", _) => open = true,
                    _ => {}
                }
            }
            let mut brought = None;
            for commit in change.landed.iter().chain(&commits).filter(|_| !open) {
                brought = landing_commit(&path, commit, &target).await?;
                if brought.is_some() {
                    break;
                }
            }
            landing.dropped = brought.is_none() && pr.as_ref().is_some_and(|pr| pr.state == "CLOSED");
            if let Some(brought) = brought {
                let number = pr.as_ref().map(|pr| pr.number).or_else(|| change.pr.as_deref()?.rsplit('/').next()?.parse().ok());
                let known = Brought { commit: &brought, tip: &change.commit, repo, number };
                landing.reverted = reverted(&path, &known, &target).await?;
                // The oldest one that has it.
                for (release, tag) in releases.iter().rev() {
                    let has = is_ancestor(&path, &brought, tag).await?;
                    if has && reverted(&path, &known, tag).await? {
                        landing.release = None;
                    } else if has && landing.release.is_none() {
                        landing.release = Some(FeedRelease { version: version(&release.tag), url: release.url.clone() });
                    }
                }
                landing.commit = Some(brought);
            }
            out.push(landing);
        }
        Ok(json!(out))
    }

    /// The pull request of `change`: the one it names, else of its branch, unless that was over
    /// before the change was there (a name used again).
    async fn pull_request(&self, path: &Path, repo: &str, change: &Change, main: &Main) -> Option<Pr> {
        let jq = format!("{MS} [(if type == \"array\" then .[] else . end) | .mergedAt |= ms | .closedAt |= ms]");
        let args: Vec<&str> = match (&change.pr, &change.branch) {
            (Some(url), _) => vec!["pr", "view", url, "--json", PR_FIELDS, "--jq", &jq],
            (None, Some(branch)) if *branch != main.name => {
                vec!["pr", "list", "--repo", repo, "--head", branch, "--state", "all", "--limit", "10", "--json", PR_FIELDS, "--jq", &jq]
            }
            _ => return None,
        };
        let asked = match self.github.ensure_ready(path).await {
            Ok(()) => self.github.gh(path, &args, None).await,
            Err(err) => Err(err),
        };
        let prs: Vec<Pr> = match asked.and_then(|out| serde_json::from_slice(&out.stdout).map_err(ApiError::internal)) {
            Ok(prs) => prs,
            Err(err) => {
                tracing::debug!(%repo, change = %change.id, %err, "cannot look the pull request of a change up");
                return None;
            }
        };
        let mut fitting = Vec::new();
        for pr in prs {
            let over = ms(&pr.merged_at).or(ms(&pr.closed_at));
            if change.pr.is_some() || over.is_none_or(|at| at >= change.since) || is_ancestor(path, &change.commit, &pr.head_ref_oid).await.unwrap_or(false) {
                fitting.push(pr);
            }
        }
        // An open one goes on; of those that are over a merged one counts.
        fitting.into_iter().max_by_key(|pr| (match pr.state.as_str() { "OPEN" => 2, "MERGED" => 1, _ => 0 }, pr.number))
    }

    /// The repository's releases on GitHub, the latest first.
    async fn releases(&self, path: &Path, repo: &str) -> ApiResult<Vec<Release>> {
        self.github.ensure_ready(path).await?;
        let url = format!("repos/{repo}/releases?per_page={RELEASES}");
        let jq = "[.[] | select(.draft | not) | {tag: .tag_name, url: .html_url, at: ((.published_at // .created_at) | fromdateiso8601 * 1000), normal: (.prerelease | not)}]";
        let out = self.github.gh(path, &["api", &url, "--jq", jq], None).await?;
        let mut releases: Vec<Release> = serde_json::from_slice(&out.stdout).map_err(|e| ApiError::internal(format!("gh api {url}: {e}")))?;
        releases.sort_by_key(|r| std::cmp::Reverse(r.at));
        Ok(releases)
    }

    /// The commits of the releases that count, the latest first.
    async fn release_commits(&self, path: &Path, repo: &str, remote: &str) -> ApiResult<Vec<(Release, String)>> {
        let releases: Vec<Release> = self.releases(path, repo).await?.into_iter().filter(|r| r.normal).collect();
        let mut out = Vec::new();
        for release in releases {
            let name = format!("refs/coocoo/releases/{}", release.tag);
            let mut commit = commit_of(path, &name).await?;
            if commit.is_none() {
                let refspec = format!("+refs/tags/{}:{name}", release.tag);
                let fetched = git::run_network(path, &["fetch", "--no-tags", "--no-auto-gc", "--quiet", remote, &refspec]).await?;
                if !fetched.ok {
                    tracing::debug!(%repo, tag = %release.tag, "cannot fetch the tag of a release: {}", fetched.error_text());
                }
                commit = commit_of(path, &name).await?;
            }
            out.extend(commit.map(|c| (release, c)));
        }
        Ok(out)
    }
}

/// A change that got somewhere.
struct Brought<'a> {
    commit: &'a str,
    /// Its own commit.
    tip: &'a str,
    repo: Option<&'a str>,
    number: Option<u64>,
}

fn ms(text: &Option<String>) -> Option<i64> {
    text.as_deref()?.parse().ok()
}

/// `v1.2.0` is version 1.2.0.
fn version(tag: &str) -> String {
    tag.strip_prefix('v').filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit())).unwrap_or(tag).to_owned()
}

async fn commit_of(path: &Path, name: &str) -> ApiResult<Option<String>> {
    let out = git::run(path, &["rev-parse", "--verify", "-q", "--end-of-options", &format!("{name}^{{commit}}")]).await?;
    // `rev-parse` may repeat its own option.
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    Ok(text.lines().last().filter(|l| out.ok && !l.is_empty()).map(str::to_owned))
}

async fn is_ancestor(path: &Path, commit: &str, of: &str) -> ApiResult<bool> {
    Ok(git::run(path, &["merge-base", "--is-ancestor", commit, of]).await?.ok)
}

/// The main branch: the remote's default branch, else `main` or `master`, else what the project's
/// checkout is on. `None`: there is none yet.
async fn main_branch(path: &Path) -> ApiResult<Option<Main>> {
    let lines = |out: git::GitOutput| -> Vec<String> { String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect() };
    if let Some(remote) = git::remotes(path).await.default {
        let prefix = format!("refs/remotes/{remote}/");
        let head = git::run(path, &["symbolic-ref", "-q", &format!("{prefix}HEAD")]).await?.stdout_line();
        let name = match head.strip_prefix(&prefix) {
            Some(name) => Some(name.to_owned()),
            None => {
                let known = lines(git::run(path, &["for-each-ref", "--format=%(refname)", &prefix]).await?);
                ["main", "master"].into_iter().find(|n| known.contains(&format!("{prefix}{n}"))).map(str::to_owned)
            }
        };
        return Ok(name.map(|name| Main { full: format!("{prefix}{name}"), name }));
    }
    let known = lines(git::run(path, &["for-each-ref", "--format=%(refname:short)", "refs/heads/main", "refs/heads/master"]).await?);
    let name = match known.as_slice() {
        [one] => Some(one.clone()),
        _ => git::worktrees(path).await?.into_iter().find(|w| w.is_main).and_then(|w| w.branch),
    };
    Ok(name.map(|name| Main { full: format!("refs/heads/{name}"), name }))
}

/// The commit of `target`'s own line that brought `commit` there: itself, the merge, or the squashed
/// or rebased commit with the same changes. `None`: it is not in there, as far as can be told.
async fn landing_commit(path: &Path, commit: &str, target: &str) -> ApiResult<Option<String>> {
    if commit_of(path, commit).await?.is_none() {
        return Ok(None);
    }
    let range = format!("{commit}..{target}");
    let list = |args: Vec<String>| async move {
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let out = git::run_ok(path, &args).await?;
        Ok::<Vec<String>, ApiError>(String::from_utf8_lossy(&out.stdout).lines().map(str::to_owned).collect())
    };
    if is_ancestor(path, commit, target).await? {
        // `<commit> <parents…>`, the latest first.
        let line = list(vec!["rev-list".into(), "--first-parent".into(), "--parents".into(), range.clone()]).await?;
        let on_line = line.last().is_none_or(|l| l.split(' ').nth(1) == Some(commit));
        if on_line {
            return Ok(Some(commit.to_owned()));
        }
        let after: HashSet<String> = list(vec!["rev-list".into(), "--ancestry-path".into(), range]).await?.into_iter().collect();
        let merge = line.iter().rev().filter_map(|l| l.split(' ').next()).find(|c| after.contains(*c));
        return Ok(Some(merge.unwrap_or(commit).to_owned()));
    }
    let base = git::run(path, &["merge-base", commit, target]).await?;
    let base = base.stdout_line();
    if base.is_empty() || git::run(path, &["diff", "--quiet", &base, commit]).await?.ok {
        return Ok(None);
    }
    let files = list(vec!["diff".into(), "--name-only".into(), "--no-renames".into(), base.clone(), commit.to_owned()]).await?;
    let own = patch_ids(path, &["diff", "--no-ext-diff", "--no-renames", "--full-index", &base, commit]).await?;
    let behind = format!("{base}..{target}");
    let mut log = vec!["log", "-p", "--no-ext-diff", "--no-renames", "--full-index", "--first-parent", "--diff-merges=first-parent", "--format=commit %H", COMPARED, &behind];
    if files.len() <= MAX_PATHS {
        log.push("--");
        log.extend(files.iter().map(String::as_str));
    }
    let theirs = patch_ids(path, &log).await?;
    if let Some(squashed) = own.keys().next().and_then(|id| theirs.get(id)) {
        return Ok(Some(squashed.clone()));
    }
    // Rebased: every commit of it has its like there; the last one completes it.
    let cherry = list(vec!["cherry".into(), target.to_owned(), commit.to_owned()]).await?;
    if !cherry.is_empty() && cherry.iter().all(|l| l.starts_with('-')) {
        let parent = format!("{commit}^");
        let last = patch_ids(path, &["diff", "--no-ext-diff", "--no-renames", "--full-index", &parent, commit]).await?;
        let there = patch_ids(path, &["log", "-p", "--no-ext-diff", "--no-renames", "--full-index", "--first-parent", "--format=commit %H", COMPARED, &behind]).await?;
        return Ok(Some(last.keys().next().and_then(|id| there.get(id)).cloned().unwrap_or_else(|| target.to_owned())));
    }
    // Merged by hand with other changes: bringing it in once more would change nothing.
    let tree = git::run_ok(path, &["rev-parse", &format!("{target}^{{tree}}")]).await?.stdout_line();
    let merged = git::run(path, &["merge-tree", "--write-tree", "--no-messages", target, commit]).await?;
    Ok((merged.ok && merged.stdout_line() == tree).then(|| target.to_owned()))
}

/// The patches git prints for `args` by what they change: id → commit (empty for a plain diff).
async fn patch_ids(path: &Path, args: &[&str]) -> ApiResult<HashMap<String, String>> {
    let patches = git::run_ok(path, args).await?.stdout;
    let mut child = git::command(path)
        .args(["patch-id", "--stable"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(git::spawn_error)?;
    let mut pipe = child.stdin.take().ok_or_else(|| ApiError::internal("no pipe to git"))?;
    let write = async move {
        let _ = pipe.write_all(&patches).await;
    };
    let ((), out) = tokio::join!(write, child.wait_with_output());
    let text = String::from_utf8_lossy(&out?.stdout).into_owned();
    // The latest first in a log: the oldest one with these changes brought them.
    Ok(text.lines().filter_map(|l| l.split_once(' ')).map(|(id, commit)| (id.to_owned(), commit.to_owned())).collect())
}

/// Whether a later commit in `target` took it out again, by what git and GitHub write into such a
/// commit.
async fn reverted(path: &Path, brought: &Brought<'_>, target: &str) -> ApiResult<bool> {
    let range = format!("{}..{target}", brought.commit);
    let out = git::run_ok(path, &["log", "--reverse", "--topo-order", "-i", "-E", "--grep=reverts (commit|[^ ]*#)", "--format=%H%x1f%B%x1e", &range]).await?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut there: Vec<String> = vec![format!("reverts commit {}", brought.commit), format!("reverts commit {}", brought.tip)];
    if let (Some(repo), Some(number)) = (brought.repo, brought.number) {
        there.extend([format!("reverts #{number}"), format!("reverts {}#{number}", repo.to_lowercase())]);
    }
    let mut out_by: Option<String> = None;
    for (sha, body) in text.split('\x1e').filter_map(|c| c.trim_start().split_once('\x1f')) {
        let body = body.to_lowercase();
        match &out_by {
            None if there.iter().any(|t| names(&body, t)) => out_by = Some(format!("reverts commit {sha}")),
            Some(by) if names(&body, by) => {
                there.push(format!("reverts commit {sha}"));
                out_by = None;
            }
            _ => {}
        }
    }
    Ok(out_by.is_some())
}

/// Whether `body` has `words`, and not as the beginning of a longer number.
fn names(body: &str, words: &str) -> bool {
    body.match_indices(words).any(|(at, _)| !body[at + words.len()..].starts_with(|c: char| c.is_ascii_alphanumeric()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_number_is_not_the_beginning_of_another() {
        assert!(names("reverts acme/shop#12", "reverts acme/shop#12"));
        assert!(names("reverts #12.", "reverts #12"));
        assert!(!names("reverts #123", "reverts #12"));
    }

    #[test]
    fn versions_from_tags() {
        assert_eq!([version("v1.2.0"), version("1.2.0"), version("vnext"), version("app-3")], ["1.2.0", "1.2.0", "vnext", "app-3"]);
    }
}
