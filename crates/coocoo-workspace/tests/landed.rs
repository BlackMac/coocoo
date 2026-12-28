//! `git.landed` against real `git`, and a `gh` that answers from files.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, LazyLock};

use coocoo_proto::util::new_id;
use coocoo_proto::{Emitter, Landing, Paths, Project};
use coocoo_workspace::Workspace;
use serde_json::{Value, json};

struct Temp(PathBuf);

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn temp() -> Temp {
    let dir = std::env::temp_dir().join(format!("coocoo-landed-{}", new_id()));
    std::fs::create_dir_all(&dir).unwrap();
    Temp(std::fs::canonicalize(&dir).unwrap())
}

/// Puts a `gh` first on the PATH that prints `<repository>/.gh/{releases,prs}.json` (what its `--jq`
/// would make of GitHub's answer) and fails without that file.
static GH: LazyLock<Temp> = LazyLock::new(|| {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp();
    let gh = dir.0.join("gh");
    let script = "#!/bin/sh\ncase \"$1\" in\nauth) exit 0 ;;\napi) exec cat .gh/releases.json ;;\npr) exec cat .gh/prs.json ;;\nesac\nexit 1\n";
    std::fs::write(&gh, script).unwrap();
    std::fs::set_permissions(&gh, std::fs::Permissions::from_mode(0o755)).unwrap();
    let path = format!("{}:{}", dir.0.display(), std::env::var("PATH").unwrap());
    // SAFETY: every test takes this first, while nothing else reads the environment.
    unsafe { std::env::set_var("PATH", path) };
    dir
});

struct Shop {
    _tmp: Temp,
    ws: Arc<Workspace>,
    repo: PathBuf,
    id: String,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git").arg("-C").arg(dir).args(args).env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_NOSYSTEM", "1").output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

impl Shop {
    /// With `remote`, the repository's `origin` is `acme/shop` on GitHub (a directory here).
    async fn new(remote: bool) -> Self {
        LazyLock::force(&GH);
        let tmp = temp();
        let repo = tmp.0.join("repo");
        std::fs::create_dir_all(repo.join(".gh")).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        for (key, value) in [("user.name", "Test"), ("user.email", "t@example.com"), ("commit.gpgsign", "false"), ("core.hooksPath", "/dev/null")] {
            git(&repo, &["config", key, value]);
        }
        std::fs::write(repo.join(".git/info/exclude"), ".gh\n").unwrap();
        let s = Self { ws: Workspace::new(Emitter::new("h", 256), &Paths::under(tmp.0.join("home"))), repo, id: String::new(), _tmp: tmp };
        s.commit("base", "1\n2\n3\n", "base");
        if remote {
            let bare = s._tmp.0.join("origin.git");
            git(&s.repo, &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()]);
            git(&s.repo, &["config", &format!("url.{}.insteadOf", bare.display()), "https://github.com/acme/shop.git"]);
            git(&s.repo, &["remote", "add", "origin", "https://github.com/acme/shop.git"]);
            git(&s.repo, &["push", "-q", "-u", "origin", "main"]);
        }
        let project: Project = serde_json::from_value(s.ws.dispatch("projects.add", json!({ "path": s.repo })).await.unwrap()).unwrap();
        Self { id: project.id, ..s }
    }

    fn commit(&self, file: &str, text: &str, message: &str) -> String {
        std::fs::write(self.repo.join(file), text).unwrap();
        git(&self.repo, &["add", "-A"]);
        git(&self.repo, &["commit", "-q", "-m", message]);
        git(&self.repo, &["rev-parse", "HEAD"])
    }

    /// A branch with two commits; the second one completes it.
    fn feature(&self, name: &str) -> String {
        git(&self.repo, &["switch", "-q", "-c", name, "main"]);
        self.commit(&format!("{name}-1"), "one\n", "first");
        let tip = self.commit(&format!("{name}-2"), "two\n", "second");
        git(&self.repo, &["switch", "-q", "main"]);
        tip
    }

    fn gh(&self, file: &str, answer: Value) {
        std::fs::write(self.repo.join(".gh").join(file), answer.to_string()).unwrap();
    }

    async fn landed(&self, change: Value, more: Value) -> Landing {
        let mut p = json!({ "projectId": self.id, "changes": [change] });
        p.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        let mut all: Vec<Landing> = serde_json::from_value(self.ws.dispatch("git.landed", p).await.unwrap()).unwrap();
        all.remove(0)
    }

    async fn of(&self, tip: &str) -> Landing {
        self.landed(json!({ "id": "x", "commit": tip, "since": 0 }), json!({})).await
    }
}

fn pr(number: u64, state: &str, base: &str, head: &str, merge: Option<&str>) -> Value {
    json!({
        "number": number, "url": format!("https://github.com/acme/shop/pull/{number}"), "state": state, "baseRefName": base, "headRefOid": head,
        "mergeCommit": merge.map(|oid| json!({ "oid": oid })), "mergedAt": merge.map(|_| "5000"), "closedAt": (state != "OPEN").then_some("5000"),
    })
}

#[tokio::test(flavor = "multi_thread")]
async fn merges_squashes_and_rebases_are_found_without_a_pull_request() {
    let s = Shop::new(false).await;
    let (merged, squashed, rebased, open) = (s.feature("merged"), s.feature("squashed"), s.feature("rebased"), s.feature("open"));
    assert_eq!(s.of(&merged).await.commit, None, "a branch is not there");
    s.commit("other", "x\n", "other work");
    git(&s.repo, &["merge", "-q", "--no-ff", "-m", "Merge it", "merged"]);
    let merge = git(&s.repo, &["rev-parse", "HEAD"]);
    git(&s.repo, &["merge", "-q", "--squash", "squashed"]);
    let squash = s.commit("squashed-extra", "and more\n", "Squashed, with something else");
    git(&s.repo, &["cherry-pick", "rebased~1", "rebased"]);
    let picked = git(&s.repo, &["rev-parse", "HEAD"]);
    for branch in ["merged", "squashed", "rebased"] {
        git(&s.repo, &["branch", "-q", "-D", branch]);
    }
    // What came later in the same files does not hide them.
    let last = s.commit("squashed-1", "one\nchanged since\n", "later");
    assert_eq!(s.of(&merged).await.commit.as_ref(), Some(&merge));
    assert_eq!(s.of(&squashed).await.commit.as_ref(), Some(&squash));
    assert_eq!(s.of(&rebased).await.commit.as_ref(), Some(&picked));
    assert_eq!(s.of(&last).await.commit.as_ref(), Some(&last), "made on the main branch itself");
    assert_eq!(s.of(&open).await.commit, None);
    // Part of a branch is not the branch.
    git(&s.repo, &["cherry-pick", "open~1"]);
    assert_eq!(s.of(&open).await.commit, None);
    // What was live before the merge does not have it.
    let live = s.landed(json!({ "id": "x", "commit": merged, "since": 0 }), json!({ "target": format!("{merge}^1") })).await;
    assert_eq!(live.commit, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_revert_takes_it_out_and_another_brings_it_back() {
    let s = Shop::new(false).await;
    let tip = s.feature("f");
    git(&s.repo, &["merge", "-q", "--no-ff", "-m", "Merge it", "f"]);
    git(&s.repo, &["revert", "--no-edit", "-m", "1", "HEAD"]);
    assert!(s.of(&tip).await.reverted);
    git(&s.repo, &["revert", "--no-edit", "HEAD"]);
    assert!(!s.of(&tip).await.reverted);
}

#[tokio::test(flavor = "multi_thread")]
async fn with_a_remote_only_its_main_branch_counts() {
    let s = Shop::new(true).await;
    s.gh("prs.json", json!([]));
    let tip = s.feature("f");
    git(&s.repo, &["merge", "-q", "f"]);
    assert_eq!(s.of(&tip).await.commit, None, "not pushed");
    git(&s.repo, &["push", "-q", "origin", "main"]);
    // Only the fetch of `git.landed` can know it.
    git(&s.repo, &["update-ref", "refs/remotes/origin/main", "main~2"]);
    assert_eq!(s.of(&tip).await.commit.as_ref(), Some(&tip));
}

#[tokio::test(flavor = "multi_thread")]
async fn pull_requests_decide_when_there_is_one() {
    let s = Shop::new(true).await;
    let tip = s.feature("f");
    let ask = |more: Value| {
        let mut change = json!({ "id": "x", "commit": tip, "branch": "f", "since": 1000 });
        change.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        change
    };
    // The same content by another way counts for nothing while it is open.
    git(&s.repo, &["merge", "-q", "--squash", "f"]);
    // Squashed on GitHub and changed there, so that only the pull request tells.
    std::fs::write(s.repo.join("f-1"), "edited while merging\n").unwrap();
    git(&s.repo, &["add", "-A"]);
    git(&s.repo, &["commit", "-q", "-m", "Feature (#7)"]);
    let squash = git(&s.repo, &["rev-parse", "HEAD"]);
    git(&s.repo, &["push", "-q", "origin", "main"]);
    s.gh("prs.json", json!([pr(7, "OPEN", "main", &tip, None)]));
    let l = s.landed(ask(json!({})), json!({})).await;
    assert_eq!((l.commit, l.dropped, l.pr.as_deref()), (None, false, Some("https://github.com/acme/shop/pull/7")));
    s.gh("prs.json", json!([pr(3, "CLOSED", "main", &tip, None), pr(7, "MERGED", "main", &tip, Some(&squash))]));
    let l = s.landed(ask(json!({})), json!({})).await;
    assert_eq!((l.commit.as_ref(), l.merged_at, l.dropped), (Some(&squash), Some(5000), false));
    s.gh("prs.json", json!([pr(7, "CLOSED", "main", &tip, None)]));
    assert!(s.landed(ask(json!({})), json!({})).await.dropped);
    // One of an earlier branch with that name, over before this began.
    s.gh("prs.json", json!([pr(2, "CLOSED", "main", &git(&s.repo, &["rev-parse", "main~1"]), None)]));
    let l = s.landed(ask(json!({ "since": 9000 })), json!({})).await;
    assert_eq!((l.pr, l.dropped), (None, false));
    // Merged into another branch than the main one.
    s.gh("prs.json", json!([pr(8, "MERGED", "stack", &tip, Some(&tip))]));
    let l = s.landed(ask(json!({})), json!({})).await;
    assert_eq!((l.commit, l.merged_at, l.dropped), (None, None, false));
    // GitHub does not answer: it stays as it was.
    std::fs::remove_file(s.repo.join(".gh/prs.json")).unwrap();
    let l = s.landed(ask(json!({ "pr": "https://github.com/acme/shop/pull/7" })), json!({})).await;
    assert_eq!((l.commit, l.dropped, l.pr.as_deref()), (None, false, Some("https://github.com/acme/shop/pull/7")));
    // Reverted by the button on GitHub.
    s.gh("prs.json", json!([pr(7, "MERGED", "main", &tip, Some(&squash))]));
    s.commit("f-1", "gone\n", "Revert \"Feature\" (#9)\n\nReverts acme/shop#7");
    git(&s.repo, &["push", "-q", "origin", "main"]);
    assert!(s.landed(ask(json!({})), json!({})).await.reverted);
}

#[tokio::test(flavor = "multi_thread")]
async fn only_a_normal_release_after_the_merge_has_it() {
    let s = Shop::new(true).await;
    let release = |tag: &str, at: i64, normal: bool| json!({ "tag": tag, "url": format!("https://github.com/acme/shop/releases/tag/{tag}"), "at": at, "normal": normal });
    let publish = |tag: &str| {
        git(&s.repo, &["tag", tag]);
        git(&s.repo, &["push", "-q", "origin", "main", tag]);
        git(&s.repo, &["tag", "-d", tag]);
    };
    publish("v1.0.0");
    let tip = s.commit("new", "x\n", "new thing");
    publish("v1.1.0");
    let ask = || s.landed(json!({ "id": "x", "commit": tip, "since": 0 }), json!({ "releases": true }));
    s.gh("prs.json", json!([]));
    s.gh("releases.json", json!([release("v1.1.0", 2, false), release("v1.0.0", 1, true)]));
    let l = ask().await;
    assert_eq!((l.commit.as_ref(), l.release), (Some(&tip), None), "merged, and only in a pre-release");
    s.commit("later", "x\n", "later");
    publish("v1.2.0");
    s.gh("releases.json", json!([release("v1.2.0", 3, true), release("v1.1.0", 2, true), release("v1.0.0", 1, true)]));
    assert_eq!(ask().await.release.unwrap().version, "1.1.0", "the first one");
    assert_eq!(git(&s.repo, &["tag"]), "", "the user's tags stay as they are");
    // Taken out again: once a release without it is there.
    git(&s.repo, &["revert", "--no-edit", &tip]);
    git(&s.repo, &["push", "-q", "origin", "main"]);
    let l = ask().await;
    assert_eq!((l.reverted, l.release.is_some()), (true, true));
    publish("v1.3.0");
    s.gh("releases.json", json!([release("v1.3.0", 4, true), release("v1.1.0", 2, true)]));
    let l = ask().await;
    assert_eq!((l.reverted, l.release), (true, None));

    let known = |v: Value| (v["github"] == true, v["latest"]["version"].as_str().map(str::to_owned));
    let asked = || s.ws.dispatch("git.releases", json!({ "projectId": s.id }));
    assert_eq!(known(asked().await.unwrap()), (true, Some("1.3.0".to_owned())));
    std::fs::remove_file(s.repo.join(".gh/releases.json")).unwrap();
    assert!(asked().await.is_err(), "unknown is not “none”");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_pinned_commit_outlives_its_branch() {
    let s = Shop::new(false).await;
    let tip = s.feature("f");
    let pin = |commit: Option<&str>| s.ws.dispatch("git.pin", json!({ "projectId": s.id, "id": "e1", "commit": commit }));
    pin(Some(&tip)).await.unwrap();
    let drop_all = || {
        git(&s.repo, &["reflog", "expire", "--expire=now", "--expire-unreachable=now", "--all"]);
        git(&s.repo, &["gc", "-q", "--prune=now"]);
    };
    git(&s.repo, &["branch", "-q", "-D", "f"]);
    drop_all();
    git(&s.repo, &["cat-file", "-e", &tip]);
    pin(None).await.unwrap();
    drop_all();
    assert_eq!(s.of(&tip).await.commit, None, "gone, and no error");

    let here = |commit: Option<&str>| s.ws.dispatch("git.change", json!({ "projectId": s.id, "cwd": s.repo, "commit": commit }));
    let h = here(None).await.unwrap();
    assert_eq!((&h["branch"], &h["main"], &h["dirty"]), (&json!("main"), &json!(true), &json!(false)));
    std::fs::write(s.repo.join("loose"), "x").unwrap();
    assert_eq!(here(None).await.unwrap()["dirty"], true);
    assert!(here(Some("--all")).await.is_err() && here(Some("nope")).await.is_err());
}
