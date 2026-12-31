//! `git.conflicts` against real `git` repositories.
#![cfg(unix)]

use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Once};

use coocoo_proto::util::new_id;
use coocoo_proto::{BranchConflicts, ConflictReport, Emitter, Paths, Project, WorktreeRef};
use coocoo_workspace::Workspace;
use serde_json::json;

/// In a repository below a directory `old-git`, git is one that has no `merge-tree --write-tree`.
fn old_git() {
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let real = String::from_utf8(Command::new("sh").args(["-c", "command -v git"]).output().unwrap().stdout).unwrap();
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("old-git");
        std::fs::create_dir_all(&dir).unwrap();
        let shim = dir.join("git");
        let script = format!("#!/bin/sh\ncase \"$*\" in *old-git*merge-tree*) echo 'usage: git merge-tree <base-tree> <branch1> <branch2>' >&2; exit 129;; esac\nexec {} \"$@\"\n", real.trim());
        std::fs::write(&shim, script).unwrap();
        std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        // SAFETY: every test of this binary comes through here before it does anything else.
        unsafe { std::env::set_var("PATH", path) };
    });
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit(dir: &Path, name: &str, content: &str) {
    std::fs::write(dir.join(name), content).unwrap();
    git(dir, &["add", "-A"]);
    git(dir, &["commit", "-q", "-m", name]);
}

const LINES: &str = "1\n2\n3\n4\n5\n6\n7\n8\n9\n";

struct Env {
    root: PathBuf,
    repo: PathBuf,
    ws: Arc<Workspace>,
    project: String,
}

impl Drop for Env {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Env {
    /// `main` with the files `a.txt` and `b.txt`.
    async fn new(below: &str) -> Self {
        old_git();
        let root = std::env::temp_dir().join(format!("coocoo-conflicts-{}", new_id()));
        std::fs::create_dir_all(root.join(below)).unwrap();
        let root = std::fs::canonicalize(root).unwrap();
        let repo = root.join(below).join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", "/dev/null")] {
            git(&repo, &["config", key, value]);
        }
        commit(&repo, "b.txt", LINES);
        commit(&repo, "a.txt", LINES);
        let ws = Workspace::new(Emitter::new("h", 256), &Paths::under(root.join(below).join("home")));
        let project: Project = serde_json::from_value(ws.dispatch("projects.add", json!({ "path": repo })).await.unwrap()).unwrap();
        Self { root, repo, ws, project: project.id }
    }

    async fn worktree(&self, branch: &str, base: &str) -> PathBuf {
        let made = self.ws.dispatch("git.worktreeCreate", json!({ "projectId": self.project, "branch": branch, "base": base })).await.unwrap();
        PathBuf::from(serde_json::from_value::<WorktreeRef>(made).unwrap().path)
    }

    async fn report(&self) -> ConflictReport {
        serde_json::from_value(self.ws.dispatch("git.conflicts", json!({ "projectId": self.project })).await.unwrap()).unwrap()
    }
}

fn of<'a>(report: &'a ConflictReport, path: &Path) -> &'a BranchConflicts {
    report.branches.iter().find(|b| Path::new(&b.path) == path).unwrap()
}

fn pairs(b: &BranchConflicts) -> Vec<(PathBuf, Vec<String>)> {
    b.with.iter().map(|p| (PathBuf::from(&p.path), p.files.clone())).collect()
}

#[tokio::test(flavor = "multi_thread")]
async fn with_the_base_and_between_two_branches() {
    let e = Env::new("x").await;
    let one = e.worktree("one", "main").await;
    let two = e.worktree("two", "main").await;
    let far = e.worktree("far", "main").await;
    commit(&one, "a.txt", &LINES.replace('5', "one"));
    commit(&two, "a.txt", &LINES.replace('5', "two"));
    // The same file at another place, and files of its own: no conflict.
    commit(&far, "a.txt", &LINES.replace('9', "far"));
    commit(&far, "ü b.txt", "new\n");

    let r = e.report().await;
    assert_eq!(r.base, "main");
    assert_eq!(pairs(of(&r, &one)), [(two.clone(), vec!["a.txt".to_owned()])]);
    assert_eq!(pairs(of(&r, &two)), [(one.clone(), vec!["a.txt".to_owned()])]);
    assert!(of(&r, &far).with.is_empty());
    assert!(r.branches.iter().all(|b| b.with_base.is_empty() && b.shares.is_empty() && !b.incomplete && b.uncommitted == Some(0)));

    // `one` is merged: now `two` conflicts with the base, and `one` with nothing any more.
    git(&e.repo, &["merge", "-q", "--no-ff", "-m", "one", "one"]);
    std::fs::write(two.join("b.txt"), "not committed\n").unwrap();
    let r = e.report().await;
    assert_eq!((of(&r, &two).with_base.clone(), of(&r, &two).uncommitted), (vec!["a.txt".to_owned()], Some(1)));
    assert!(of(&r, &two).with.is_empty() && of(&r, &one).with.is_empty());

    // A branch from the newer base changes another file: that `two` is behind is no conflict of theirs.
    let new = e.worktree("new", "main").await;
    commit(&new, "b.txt", &LINES.replace('5', "new"));
    commit(&two, "b.txt", &LINES.replace('1', "two"));
    let r = e.report().await;
    assert!(of(&r, &new).with.is_empty() && of(&r, &two).with.is_empty(), "{r:?}");
    assert_eq!(of(&r, &two).with_base, ["a.txt"]);

    // Only the worktrees asked for.
    let asked = e.ws.dispatch("git.conflicts", json!({ "projectId": e.project, "paths": [format!("{}/", two.display())] })).await.unwrap();
    assert_eq!(serde_json::from_value::<ConflictReport>(asked).unwrap().branches.len(), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_moved_file_is_one_both_change() {
    let e = Env::new("x").await;
    let moves = e.worktree("moves", "main").await;
    let edits = e.worktree("edits", "main").await;
    git(&moves, &["mv", "a.txt", "c.txt"]);
    commit(&moves, "c.txt", &LINES.replace('5', "moved"));
    commit(&edits, "a.txt", &LINES.replace('5', "edited"));
    let r = e.report().await;
    assert_eq!(pairs(of(&r, &edits)), [(moves, vec!["c.txt".to_owned()])]);
}

#[tokio::test(flavor = "multi_thread")]
async fn stacked_branches_and_a_squash_that_is_not_pulled_yet() {
    let e = Env::new("x").await;
    let bare = e.root.join("up.git");
    git(&e.root, &["clone", "-q", "--bare", e.repo.to_str().unwrap(), bare.to_str().unwrap()]);
    git(&e.repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    git(&e.repo, &["fetch", "-q"]);
    git(&e.repo, &["branch", "-q", "-u", "origin/main"]);
    let first = e.worktree("first", "main").await;
    commit(&first, "a.txt", &LINES.replace('5', "first"));
    let second = e.worktree("second", "first").await;
    commit(&second, "a.txt", &LINES.replace('5', "second"));

    // As on GitHub nothing conflicts now; that they are stacked is said.
    let r = e.report().await;
    assert_eq!(r.base, "main");
    for (own, other) in [(&first, &second), (&second, &first)] {
        let b = of(&r, own);
        assert!(b.with_base.is_empty() && b.with.is_empty(), "{b:?}");
        assert_eq!(b.shares, [other.to_str().unwrap()]);
    }

    // `first` is squashed on GitHub and fetched, the folder's branch stays behind.
    let other = e.root.join("other");
    git(&e.root, &["clone", "-q", bare.to_str().unwrap(), other.to_str().unwrap()]);
    for (key, value) in [("user.name", "Test"), ("user.email", "test@example.com")] {
        git(&other, &["config", key, value]);
    }
    git(&e.repo, &["push", "-q", "origin", "first"]);
    git(&other, &["fetch", "-q"]);
    git(&other, &["merge", "-q", "--squash", "origin/first"]);
    git(&other, &["commit", "-q", "-m", "First (#1)"]);
    git(&other, &["push", "-q", "origin", "main"]);
    git(&e.repo, &["fetch", "-q"]);
    let r = e.report().await;
    assert_eq!(r.base, "origin/main");
    assert!(of(&r, &first).in_base && of(&r, &first).with_base.is_empty());
    assert_eq!(of(&r, &second).with_base, ["a.txt"], "the squash and its own commits");
    assert!(of(&r, &second).shares.is_empty(), "nothing left to wait for");
}

#[tokio::test(flavor = "multi_thread")]
async fn an_old_git_says_nothing() {
    let e = Env::new("old-git").await;
    let one = e.worktree("one", "main").await;
    commit(&one, "a.txt", "one\n");
    commit(&e.repo, "a.txt", "main\n");
    assert!(e.report().await.branches.is_empty(), "not “no conflicts”");
}
