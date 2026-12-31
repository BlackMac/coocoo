//! `git.conflicts`: which branches of a project's worktrees collide with the base branch, and with
//! one another, before anybody merges them. Git replays the merges without touching a working tree
//! (`merge-tree --write-tree`, git ≥ 2.38).
//!
//! Only on request, never with a refresh: n branches are up to n² merges. Two branches are merged
//! only when they change a common file, and every result is kept under the commits it came from.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::hash::Hash;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use coocoo_proto::{ApiError, ApiResult, BranchConflicts, BranchPair, ConflictReport};
use parking_lot::Mutex;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::Workspace;
use crate::git;

/// What is not known by then is left to the next request, which finds what this one got done.
const TIME_LIMIT: Duration = Duration::from_secs(25);
const CACHE_MAX: usize = 4000;
/// Commits of a branch looked at to find what it shares with others.
const COMMITS_MAX: &str = "--max-count=2000";

/// What a branch adds to the base.
#[derive(Default)]
struct Changes {
    files: HashSet<String>,
    commits: HashSet<String>,
}

type Cache<K, V> = LazyLock<Mutex<HashMap<K, Arc<V>>>>;
/// Merges at the same time: the rest of what Coocoo asks git need not queue behind them all.
static MERGING: Semaphore = Semaphore::const_new(3);
/// By base and head.
static CHANGES: Cache<(String, String), Changes> = LazyLock::new(Mutex::default);
/// Files in which merging the two commits conflicts.
static MERGES: Cache<(String, String), BTreeSet<String>> = LazyLock::new(Mutex::default);

fn keep<K: Eq + Hash, V>(cache: &Mutex<HashMap<K, Arc<V>>>, key: K, value: V) -> Arc<V> {
    let value = Arc::new(value);
    let mut cache = cache.lock();
    if cache.len() >= CACHE_MAX {
        cache.clear();
    }
    cache.insert(key, value.clone());
    value
}

fn records(raw: &[u8]) -> impl Iterator<Item = String> {
    raw.split(|b| *b == 0).filter(|r| !r.is_empty()).map(|r| String::from_utf8_lossy(r).into_owned())
}

/// `None`: git cannot tell.
async fn changes(repo: &Path, base: &str, head: &str) -> Option<Arc<Changes>> {
    let key = (base.to_owned(), head.to_owned());
    let known = CHANGES.lock().get(&key).cloned();
    if known.is_some() {
        return known;
    }
    let (range, own) = (format!("{base}...{head}"), format!("{base}..{head}"));
    // A moved file counts under both names.
    let files = git::read(repo, &["diff", "--name-only", "--no-renames", "-z", &range, "--"]).await.ok().filter(|o| o.ok)?;
    let commits = git::read(repo, &["rev-list", COMMITS_MAX, &own, "--"]).await.ok().filter(|o| o.ok)?;
    let commits = String::from_utf8_lossy(&commits.stdout).lines().map(str::to_owned).collect();
    Some(keep(&CHANGES, key, Changes { files: records(&files.stdout).collect(), commits }))
}

/// The files in which `a` and `b` conflict; `None` when git cannot tell (too old, no common past).
async fn merge(repo: &Path, a: &str, b: &str) -> Option<Arc<BTreeSet<String>>> {
    let key = (a.to_owned(), b.to_owned());
    let known = MERGES.lock().get(&key).cloned();
    if known.is_some() {
        return known;
    }
    let _slot = MERGING.acquire().await.ok()?;
    let out = git::read(repo, &["merge-tree", "--write-tree", "--name-only", "--no-messages", "-z", a, b]).await.ok()?;
    let files = parse_merge(out.ok, &out.stdout)?;
    Some(keep(&MERGES, key, files))
}

/// A merge that conflicts fails, too, but names the tree it got to before the files.
fn parse_merge(ok: bool, stdout: &[u8]) -> Option<BTreeSet<String>> {
    let mut records = records(stdout);
    let tree = records.next()?;
    if tree.trim().len() < 40 || !tree.trim().chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let files: BTreeSet<String> = records.collect();
    // Conflicts without a file: do not pass them off as none.
    (ok || !files.is_empty()).then_some(files)
}

/// The commit branches are compared with, and its name: the branch checked out in the project's
/// folder, or its upstream when that is just further on (merged on GitHub, not pulled here yet).
async fn base(repo: &Path, branch: &str, head: &str) -> ApiResult<(String, String)> {
    let local = (branch.to_owned(), head.to_owned());
    let full = format!("refs/heads/{branch}");
    let out = git::read(repo, &["for-each-ref", "--format=%(upstream)%00%(upstream:short)%00%(upstream:track,nobracket)", &full]).await?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    let mut fields = text.lines().next().unwrap_or_default().split('\0');
    let (Some(upstream), Some(name), Some(track)) = (fields.next(), fields.next(), fields.next()) else { return Ok(local) };
    if !track.starts_with("behind") {
        return Ok(local);
    }
    let commit = git::read(repo, &["rev-parse", "--verify", "-q", &format!("{upstream}^{{commit}}")]).await?;
    Ok(if commit.ok { (name.to_owned(), commit.stdout_line()) } else { local })
}

struct Branch {
    path: String,
    head: String,
    uncommitted: Option<u32>,
    in_base: bool,
    changes: Arc<Changes>,
    with_base: Arc<BTreeSet<String>>,
}

/// `None`: git cannot tell.
async fn branch(repo: PathBuf, base: String, path: String, head: String) -> Option<Branch> {
    let tree = PathBuf::from(&path);
    // Afresh: edits touch no file Coocoo watches.
    let status = git::read(&tree, &["status", "--porcelain=v2", "-z"]).await.ok().filter(|o| o.ok);
    let uncommitted = status.map(|o| git::parse_status(&o.stdout).changed);
    let ((ahead, _), in_base) = git::standing(&repo, base.clone(), head.clone()).await?;
    let with_base = merge(&repo, &base, &head).await?;
    let in_base = in_base && ahead > 0;
    // Merged or without commits of its own: nothing that could meet another branch.
    let changes = if ahead == 0 || in_base { Arc::default() } else { changes(&repo, &base, &head).await? };
    Some(Branch { path, head, uncommitted, in_base, changes, with_base })
}

/// The files in which `a` and `b` collide by what both did; what one of them has to settle with the
/// base anyway shows up in a merge of the two as well, when the other one has the newer base.
fn of_both(files: &BTreeSet<String>, a: &Branch, b: &Branch) -> Vec<String> {
    let both = |f: &String| a.changes.files.contains(f) && b.changes.files.contains(f);
    let with_base = |f: &String| a.with_base.contains(f) || b.with_base.contains(f);
    files.iter().filter(|f| both(f) || !with_base(f)).cloned().collect()
}

impl Workspace {
    /// How the branches of the worktrees at `paths` (default: all linked ones) of a project stand to
    /// its base branch and to one another.
    pub(crate) async fn conflicts(&self, project_id: &str, paths: Option<Vec<String>>) -> ApiResult<ConflictReport> {
        let project = self.git_project(project_id)?;
        tokio::time::timeout(TIME_LIMIT, conflicts(PathBuf::from(&project.path), paths))
            .await
            .map_err(|_| ApiError::unavailable("comparing the branches takes long; ask again for the rest"))?
    }
}

async fn conflicts(repo: PathBuf, paths: Option<Vec<String>>) -> ApiResult<ConflictReport> {
    let worktrees = git::worktrees(&repo).await?;
    let main = worktrees.iter().find(|w| w.is_main).and_then(|w| Some((w.branch.clone()?, w.head.clone()?)));
    let (main_branch, main_head) = main.ok_or_else(|| ApiError::conflict("the project's folder has no branch checked out to compare with"))?;
    let (name, base) = base(&repo, &main_branch, &main_head).await?;

    let wanted = |path: &str| paths.as_ref().is_none_or(|p| p.iter().any(|p| p.trim_end_matches('/') == path));
    let mut looking = JoinSet::new();
    for w in worktrees.into_iter().filter(|w| !w.is_main && w.branch.is_some() && wanted(&w.path) && Path::new(&w.path).is_dir()) {
        if let Some(head) = w.head {
            looking.spawn(branch(repo.clone(), base.clone(), w.path, head));
        }
    }
    let mut branches: Vec<Branch> = looking.join_all().await.into_iter().flatten().collect();
    branches.sort_by(|a, b| a.path.cmp(&b.path));

    let mut report: Vec<BranchConflicts> = branches
        .iter()
        .map(|b| BranchConflicts {
            path: b.path.clone(),
            in_base: b.in_base,
            uncommitted: b.uncommitted,
            // Its changes are in there, whatever came after them.
            with_base: if b.in_base { Vec::new() } else { b.with_base.iter().cloned().collect() },
            with: Vec::new(),
            shares: Vec::new(),
            incomplete: false,
        })
        .collect();
    let mut merging = JoinSet::new();
    for (i, a) in branches.iter().enumerate() {
        for (j, b) in branches.iter().enumerate().skip(i + 1) {
            if !a.changes.commits.is_disjoint(&b.changes.commits) {
                report[i].shares.push(b.path.clone());
                report[j].shares.push(a.path.clone());
            }
            if a.head != b.head && !a.changes.files.is_disjoint(&b.changes.files) {
                let (repo, a, b) = (repo.clone(), a.head.clone(), b.head.clone());
                merging.spawn(async move { (i, j, merge(&repo, &a, &b).await) });
            }
        }
    }
    let mut merged = merging.join_all().await;
    merged.sort_by_key(|(i, j, _)| (*i, *j));
    for (i, j, files) in merged {
        let Some(files) = files else {
            (report[i].incomplete, report[j].incomplete) = (true, true);
            continue;
        };
        let files = of_both(&files, &branches[i], &branches[j]);
        if !files.is_empty() {
            report[i].with.push(BranchPair { path: branches[j].path.clone(), files: files.clone() });
            report[j].with.push(BranchPair { path: branches[i].path.clone(), files });
        }
    }
    Ok(ConflictReport { base: name, branches: report })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_git_says_about_a_merge() {
        let tree = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
        assert_eq!(parse_merge(true, format!("{tree}\0").as_bytes()), Some(BTreeSet::new()));
        let files = parse_merge(false, format!("{tree}\0src/a b.ts\0ü.ts\0").as_bytes()).unwrap();
        assert_eq!(files.into_iter().collect::<Vec<_>>(), ["src/a b.ts", "ü.ts"]);
        // git < 2.38 prints its usage to stderr; that is no merge without conflicts.
        assert_eq!(parse_merge(false, b""), None);
        assert_eq!(parse_merge(false, format!("{tree}\0").as_bytes()), None);
        assert_eq!(parse_merge(true, b"usage: git merge-tree <base-tree> <branch1> <branch2>"), None);
    }
}
