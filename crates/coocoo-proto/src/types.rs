//! Domain objects. All serialize as camelCase JSON; `ui/src/lib/protocol.ts` mirrors them 1:1.

use serde::{Deserialize, Serialize};
use serde_json::Value;

// ─── Hosts ────────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum HostKind {
    /// The daemon the client is connected to.
    Local,
    /// Peer reached over a direct WebSocket URL (LAN, Tailscale, WireGuard…).
    Direct,
    /// Peer reached through an `ssh -L` tunnel spawned by the home daemon.
    Ssh,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    /// Stable daemon id (generated once, persisted in `config.toml`).
    pub id: String,
    /// Display name (defaults to the machine hostname).
    pub name: String,
    pub kind: HostKind,
    pub online: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub arch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// `ws://…` URL for direct peers, `user@host` for SSH peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// Last connection error for offline peers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// `omp --version` on that host, if found.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub omp_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcStat {
    /// Agent id, or `browser:<profile>`, or `daemon`.
    pub key: String,
    pub pid: u32,
    /// Memory of the whole process tree in bytes: proportional set size (shared pages split
    /// between processes) on Linux, resident set size elsewhere.
    pub rss: u64,
    /// CPU usage of the whole process tree, percent of one core.
    pub cpu: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostStats {
    pub host_id: String,
    pub ts: i64,
    /// Whole-machine CPU usage, 0–100.
    pub cpu: f32,
    pub cpu_count: u32,
    pub mem_used: u64,
    pub mem_total: u64,
    pub load: [f64; 3],
    pub procs: Vec<ProcStat>,
    /// What uses the CPUs most, by name of the program, the most first; at most five.
    #[serde(default)]
    pub top: Vec<TopProgram>,
}

/// All processes of one name that belong together.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TopProgram {
    pub name: String,
    /// Number of processes.
    pub count: u32,
    /// Percent of one core.
    pub cpu: f32,
    /// The [`ProcStat::key`] they run under, if Coocoo started them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// `stats.history`: how loaded a host was, one entry per hour in which its daemon ran. An hour
/// without an entry: Coocoo (or the machine) was off or asleep.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadHistory {
    pub cpu_count: u32,
    pub mem_total: u64,
    /// The oldest first; the last one is the current hour.
    pub hours: Vec<LoadHour>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LoadHour {
    /// Hours since the Unix epoch.
    pub hour: i64,
    /// Number of samples the averages are of.
    pub samples: u32,
    /// Load average (5 minutes).
    pub load: f64,
    /// Available memory in bytes.
    pub mem_free: u64,
}

/// A pseudo-terminal (`terminal.*`): a login shell, or the run of a project action
/// (`actions.run`). A shell keeps running while nobody is attached and ends when it exits or on
/// `terminal.kill`; an action's run stays listed after it exited (with its exit code and output)
/// until it is restarted or closed with `terminal.close`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalInfo {
    pub id: String,
    pub cwd: String,
    /// Shell executable (`$SHELL`, else `/bin/sh`).
    pub shell: String,
    pub cols: u16,
    pub rows: u16,
    pub created_at: i64,
    /// Set for the run of a project action.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<TerminalAction>,
    /// When the process ended (Unix ms); only action runs are kept after that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exited_at: Option<i64>,
    /// Exit status once ended; `None` after a signal (stopped).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
}

/// Which action a terminal runs; `base` is the directory it was started for (project path or
/// worktree), before the action's own `cwd`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerminalAction {
    pub project_id: String,
    pub action_id: String,
    pub name: String,
    pub base: String,
}

// ─── Project actions (`.coocoo/actions.toml`) ───────────────────────────────────────────────

/// One entry of a project's `.coocoo/actions.toml`, validated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectAction {
    /// Unique within the project (explicit `id`, else derived from the name).
    pub id: String,
    pub name: String,
    /// One of the icon names the UI ships; `None` = the kind's default icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    pub scope: ActionScope,
    /// The action the Run button starts with one click.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub default: bool,
    /// Question shown in a confirmation dialog before it starts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm: Option<String>,
    #[serde(flatten)]
    pub kind: ActionKind,
}

/// Where an action is offered: in the project view (runs in the project directory, a prompt
/// starts a new agent), in agent views (runs in the agent's directory, a prompt goes to that
/// agent), or both.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ActionScope {
    Project,
    Agent,
    #[default]
    Both,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum ActionKind {
    /// A shell command, run in its own terminal (`actions.run`).
    #[serde(rename_all = "camelCase")]
    Run {
        command: String,
        /// Relative to the project or worktree directory; never leaves it.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
    },
    /// Text sent to the agent, or the first prompt of a new agent in the project view.
    #[serde(rename_all = "camelCase")]
    Prompt {
        prompt: String,
        /// Project view: start the new agent in its own worktree.
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        worktree: bool,
    },
    #[serde(rename_all = "camelCase")]
    Url {
        url: String,
        /// `None` = the project's browser for loopback hosts, else the system browser.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<UrlTarget>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum UrlTarget {
    /// The project's Chromium (Browser panel).
    Browser,
    /// The system browser of the client.
    External,
}

// ─── Projects / git ───────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub id: String,
    pub host_id: String,
    pub name: String,
    /// Absolute path on `host_id`.
    pub path: String,
    pub added_at: i64,
    /// `None` when the directory is not a git repository.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git: Option<GitInfo>,
    /// URLs the user pinned for this project (dev server etc.), shown as quick tabs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dev_urls: Vec<String>,
    /// Icon file found in the project (favicon, app icon, logo); fetch it with `projects.icon`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<ProjectIcon>,
    /// Actions from `.coocoo/actions.toml` in `path`, in file order (runtime state, like `git`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub actions: Vec<ProjectAction>,
    /// Problems in that file (`actions.toml:LINE:COL – …`); valid actions stay usable.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub action_errors: Vec<String>,
    /// From `.coocoo/persona.toml` in `path` (runtime state, like `actions`); fetch the avatar
    /// with `projects.personaAvatar`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub persona: Option<Persona>,
    /// Problems in that file (`persona.toml:LINE:COL – …`); invalid keys are dropped.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub persona_errors: Vec<String>,
}

/// The assistant a project is the home of (`.coocoo/persona.toml`). Metadata only: Coocoo shows
/// it and keeps the project's agents awake on request, everything else is up to its readers.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Persona {
    pub name: String,
    /// `#RRGGBB`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Passed through uninterpreted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub voice: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wake_word: Option<String>,
    /// The idle hibernation never stops this project's agents.
    #[serde(default)]
    pub keep_awake: bool,
    /// `avatar` names a readable image; fetch it with `projects.personaAvatar`.
    #[serde(default)]
    pub has_avatar: bool,
    /// Avatar file relative to the project directory; the daemon's own, not sent.
    #[serde(skip)]
    pub avatar: Option<String>,
    /// Keys Coocoo does not know, as JSON.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectIcon {
    /// Path relative to the project directory.
    pub path: String,
    /// Modification time (ms since epoch), so clients know when to refetch.
    pub modified: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GitInfo {
    pub branch: Option<String>,
    /// Short HEAD sha.
    pub head: Option<String>,
    pub upstream: Option<String>,
    pub ahead: u32,
    pub behind: u32,
    /// Number of changed (incl. untracked) files in the main worktree.
    pub changed: u32,
    pub last_commit: Option<CommitInfo>,
    pub worktrees: Vec<Worktree>,
    /// Newest `FETCH_HEAD` modification (Unix ms) over all worktrees: how current the
    /// upstream counts are. `None` when the repository was never fetched.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetched_at: Option<i64>,
    /// Default remote for pushing a branch without upstream: `origin`, else the only remote.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// Present when that remote points to github.com.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub github: Option<GithubInfo>,
}

/// The GitHub repository behind the project's default remote, and what `gh` can do with it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GithubInfo {
    /// `owner/name`.
    pub repo: String,
    /// Remote name, e.g. `origin`.
    pub remote: String,
    pub gh: GhState,
    /// Merge methods the repository allows; empty until known.
    #[serde(default)]
    pub merge_methods: Vec<MergeMethod>,
    #[serde(default)]
    pub delete_branch_on_merge: bool,
}

/// Whether the `gh` CLI can be used on this host; `Unknown` until the first pull request call.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GhState {
    #[default]
    Unknown,
    Ready,
    Missing,
    LoggedOut,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MergeMethod {
    Squash,
    Merge,
    Rebase,
}

impl MergeMethod {
    /// The `gh pr merge` flag.
    pub fn flag(self) -> &'static str {
        match self {
            MergeMethod::Squash => "--squash",
            MergeMethod::Merge => "--merge",
            MergeMethod::Rebase => "--rebase",
        }
    }
}

/// A branch's pull request on GitHub, as of `fetched_at`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestInfo {
    pub number: u64,
    pub url: String,
    pub title: String,
    pub state: PrState,
    pub draft: bool,
    /// Base branch name.
    pub base: String,
    pub checks: PrChecks,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub review: Option<PrReview>,
    /// GitHub's `mergeStateStatus` verbatim (`CLEAN`, `HAS_HOOKS`, `UNSTABLE`, `BLOCKED`,
    /// `BEHIND`, `DIRTY`, `DRAFT`, `UNKNOWN`); mergeable when `CLEAN` or `HAS_HOOKS`.
    pub merge_state: String,
    /// Commit the pull request's head branch points to (full sha); absent in older caches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub head_sha: Option<String>,
    /// Unix ms.
    pub fetched_at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrState {
    Open,
    Closed,
    Merged,
}

/// Whether GitHub could merge an open pull request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrMergeable {
    Mergeable,
    Conflicting,
    /// GitHub is still working it out: ask again later.
    Unknown,
}

/// What `git.prState` finds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrLook {
    pub state: PrState,
    pub mergeable: PrMergeable,
    /// The commit its branch is at (full sha).
    pub head: String,
}

/// How a project's branches collide (`git.conflicts`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConflictReport {
    /// What the branches are compared with: the branch of the project's folder, or its upstream when
    /// that is further on.
    pub base: String,
    /// Branches git cannot tell anything about are missing: that does not mean “no conflicts”.
    pub branches: Vec<BranchConflicts>,
}

/// The committed work of one worktree's branch.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchConflicts {
    /// Of the worktree.
    pub path: String,
    /// All its changes are in the base already.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub in_base: bool,
    /// Files with changes that are not committed, and so not compared.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub uncommitted: Option<u32>,
    /// Files in which it conflicts with the base.
    pub with_base: Vec<String>,
    /// Branches it conflicts with.
    pub with: Vec<BranchPair>,
    /// Worktrees whose branches have commits of this one that the base lacks. After a squash merge
    /// of one of them the other conflicts, though neither does now.
    pub shares: Vec<String>,
    /// Not all of the others could be compared.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BranchPair {
    /// Of the other worktree.
    pub path: String,
    pub files: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PrReview {
    Approved,
    ChangesRequested,
    ReviewRequired,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrChecks {
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub pending: u32,
    /// The failed checks, with their details page.
    #[serde(default)]
    pub failing: Vec<PrCheck>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PrCheck {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
}

/// A pull request as remembered on a card.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PullRequestRef {
    pub number: u64,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommitInfo {
    pub sha: String,
    pub summary: String,
    pub author: String,
    /// Unix ms.
    pub ts: i64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Worktree {
    pub path: String,
    pub branch: Option<String>,
    pub head: Option<String>,
    pub is_main: bool,
    /// Changed files; `None` when not computed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub changed: Option<u32>,
    /// Upstream of the checked-out branch, with the ahead/behind counts against it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream: Option<String>,
    /// The upstream's remote branch is gone (deleted on the remote, pruned by a fetch);
    /// `ahead`/`behind` are 0 then.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub upstream_gone: bool,
    #[serde(default)]
    pub ahead: u32,
    #[serde(default)]
    pub behind: u32,
    /// Linked worktrees on a branch: commits ahead of / behind the main worktree's branch
    /// (the target of `git.merge`). `None` for the main worktree and detached heads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_ahead: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub base_behind: Option<u32>,
    /// Commits ahead of the base (`base_ahead` > 0) whose changes are all in it already, e.g.
    /// after a squash or rebase merge: merging the branch would not change the base.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub changes_in_base: bool,
    /// Unmerged (conflicted) paths.
    #[serde(default)]
    pub conflicts: u32,
    /// Operation in progress in this worktree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<GitOperation>,
    /// The branch's pull request (an open one before closed or merged ones), from the daemon's
    /// cache: refreshed after push, PR actions, fetch and `git.prStatus`, never in the background.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<PullRequestInfo>,
    /// When the branch's pull request was last looked up (Unix ms), also when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_checked_at: Option<i64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum GitOperation {
    Merge,
    Rebase,
    CherryPick,
    Revert,
    Bisect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffFile {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub old_path: Option<String>,
    /// `M`, `A`, `D`, `R`, `?` (untracked).
    pub status: String,
    pub additions: u32,
    pub deletions: u32,
    pub binary: bool,
    /// Unified diff hunks (starting at the first `@@`); empty for binary files.
    pub patch: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffResult {
    pub cwd: String,
    /// What the diff is against: `HEAD`, or the merge-base sha with the worktree's base branch.
    pub base: String,
    pub files: Vec<DiffFile>,
    /// True when patches were cut to stay under the size budget.
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FsEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    /// Directory contains `.git`.
    pub is_git: bool,
    /// Bytes; files only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Last modification, Unix ms.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub modified: Option<i64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiffStat {
    pub files: u32,
    pub additions: u32,
    pub deletions: u32,
}

// ─── Agents ───────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentStatus {
    /// omp process spawning / resuming.
    Starting,
    /// A turn is in progress.
    Running,
    /// Settled, process alive, ready for a prompt.
    Idle,
    /// Blocked on a `UiRequest` (needs the user).
    Waiting,
    /// Last turn failed or the process crashed.
    Error,
    /// Process stopped to save resources; resumes transparently on the next prompt.
    Hibernated,
    /// Archived by the user; read-only.
    Stopped,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeRef {
    pub path: String,
    pub branch: String,
    /// Branch the worktree was created from (diffs are shown against its merge-base).
    pub base: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoSummary {
    pub done: u32,
    pub total: u32,
    /// Content of the in-progress task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<String>,
}

/// The agent's own short summary of the task it works on (host tool `coocoo_task_summary`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskSummary {
    /// One or two sentences, single line.
    pub text: String,
    /// When the user message it belongs to was sent (Unix ms): the newest one at the time.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentSummary {
    pub id: String,
    pub host_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    pub title: String,
    /// Working directory of the omp process (project path or worktree path).
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worktree: Option<WorktreeRef>,
    pub status: AgentStatus,
    /// `provider/modelId`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thinking: Option<String>,
    pub created_at: i64,
    pub last_activity_at: i64,
    /// Last assistant text, ≤ 240 chars, single line.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// A turn finished since a client last opened this agent (`agents.markRead`).
    pub unread: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_percent: Option<f32>,
    /// Tokens in the context of the current omp session, as of its last turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_tokens: Option<u64>,
    /// Set while the context is large enough that a new task should start in a fresh session
    /// (`agents.freshContextTokens`): the time (Unix ms) from which `agents.prompt` with
    /// `context: "auto"` does so (`agents.freshContextIdleSecs` after the last activity).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_after: Option<i64>,
    /// `seq` of the `contextCut` timeline item whose fresh start `agents.keepContext` can still
    /// take back (until the next prompt).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fresh_undo: Option<u64>,
    /// The fresh start the current omp session began with; `None` while the agent is in its
    /// first session. It stays until the next fresh start (or goes back with `agents.keepContext`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_cut: Option<SessionCut>,
    /// All omp sessions of the agent together (`agents.prompt` with a fresh context starts a new one).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tokens: Option<u64>,
    pub pending_requests: u32,
    /// Agent that spawned this one through the orchestration tools.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub todos: Option<TodoSummary>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task: Option<TaskSummary>,
    /// omp session file; used to resume after hibernation or daemon restart.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
    /// Uncommitted + branch changes in `cwd` (vs worktree base), refreshed after each turn.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub diff: Option<DiffStat>,
    /// omp subagents (task tool) currently running inside this agent.
    #[serde(default)]
    pub subagents: u32,
    /// When the user pinned it to the top of the sidebar (Unix ms; `agents.pin`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pinned_at: Option<i64>,
    /// A special job it has in its project (`coordinators.set`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<AgentRole>,
    /// It is the Fleet Coordinator ([`FleetRole`]): besides its project it leads the coordinators
    /// of this and the linked hosts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fleet: bool,
    /// It is the Improver ([`crate::ImproverState`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub improver: bool,
    /// Agents (also of linked hosts) it handed work to (`coocoo_spawn`, `coocoo_send`) and is
    /// still owed a report by, in hand-out order: they work for it, and it continues by itself
    /// once they report.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub awaiting: Vec<String>,
    /// What it waits for right now in a `wait` or `coocoo_wait` call (without `command`,
    /// `lastOutputAt` and `activity`); its status stays `running`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<ToolWait>,
    /// A model provider's limit holds it back; its status stays `running` (without a process
    /// `starting`), as its turn is not over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub paused: Option<AgentPause>,
    /// The model's safety filter refused the agent's latest turn, and it stands still until the user
    /// decides. The status is `error`, or `running` while another model takes over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refused: Option<AgentRefusal>,
    /// It works with another model since a refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stand_in: Option<StandIn>,
}

/// A model's refusal to answer ([`AgentSummary::refused`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRefusal {
    /// The model that refused (`provider/modelId`).
    pub model: String,
    /// What the provider calls the policy area: `cyber`, `bio`…
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub category: Option<String>,
    /// The provider's own words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub explanation: Option<String>,
    /// Unix ms.
    pub at: i64,
    /// It is the model that took over from another one that had refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub again: bool,
    /// The model offered to go on with; it follows a moment after the refusal.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<NextModel>,
    /// Why the agent did not go on by itself although that is switched on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub obstacle: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NextModel {
    /// `provider/modelId`
    pub model: String,
    pub name: String,
    /// It cannot see images.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub blind: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StandIn {
    /// The model that refused; the agent is back on it with its next fresh context.
    pub instead_of: String,
    /// Unix ms.
    pub since: i64,
    /// Coocoo switched by itself.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto: bool,
}

/// What happens after a refusal.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefusalChoice {
    /// The agent goes on by itself with `model`.
    #[serde(default)]
    pub auto: bool,
    /// The model offered (`provider/modelId`); `None`: the one its provider names for that.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
}

/// `refusals.settings`
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RefusalSettings {
    pub host: RefusalChoice,
    /// Projects with a choice of their own.
    pub projects: std::collections::BTreeMap<String, RefusalChoice>,
}

/// Why and how long an agent is held back ([`AgentSummary::paused`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentPause {
    /// The model provider whose limit it is.
    pub provider: String,
    /// When the limit ends (Unix ms); the agent then goes on by itself.
    pub until: i64,
    pub since: i64,
    /// The limit interrupted a turn of it; else only messages wait.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub turn: bool,
    /// No limit is reached yet: another agent started it while little of the short window was left,
    /// which is kept for the user.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reserve: bool,
}

/// Payload of `quota.updated`: a provider's limit pauses agents of this host, or no longer does.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaEvent {
    pub provider: String,
    pub until: i64,
    /// Titles of the agents concerned.
    pub agents: Vec<String>,
    /// The limit is over and they go on.
    pub over: bool,
    /// Nobody is paused: little is left of a window of days.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub low: bool,
    /// The quota is one of these models only (an Anthropic tier).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pool: Option<String>,
}

/// `quota.usage`: how a provider's quota stands on a host.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaUsage {
    pub provider: String,
    pub fetched_at: i64,
    /// Windows of time that models in use draw from, the shortest first.
    pub windows: Vec<UsageCapacity>,
    /// Agents are held back until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<QuotaHold>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuotaHold {
    pub until: i64,
    /// The limit is not reached: only what starts by itself waits.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub reserve: bool,
}

/// Where an agent's current omp session begins in its chat ([`AgentSummary::session_cut`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionCut {
    /// `seq` of the `contextCut` timeline item: what follows it belongs to the session.
    pub seq: u64,
    /// When the fresh start happened (Unix ms).
    pub at: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum AgentRole {
    /// The project's coordinator ([`Coordinator`]).
    Coordinator,
}

/// Image attached to a prompt (`agents.prompt.images`), forwarded to omp as `ImageContent`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageInput {
    pub mime_type: String,
    /// Base64 without the `data:` prefix.
    pub data: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ItemKind {
    User,
    Assistant,
    Thinking,
    Tool,
    /// Informational (compaction, retry, model change, hibernation…).
    Notice,
    Error,
    /// Output of a slash command omp ran itself (`/context`, `/todo`…), plain text.
    Command,
    /// From here on the agent works in a fresh omp session (`agents.prompt` with a fresh
    /// context); `text` is the handoff note the new session started with.
    ContextCut,
}

/// One entry of omp's slash-command catalog (`agents.commands`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashCommand {
    /// Without the leading `/`.
    pub name: String,
    /// `builtin`, `skill`, `extension`, `custom`, `mcp_prompt` or `file`.
    pub source: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub aliases: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Argument hint, e.g. `[on|off|status]` or `<path>`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subcommands: Vec<SlashSubcommand>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashSubcommand {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<String>,
}

/// Payload of `agent.commands`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommandsEvent {
    pub agent_id: String,
    pub commands: Vec<SlashCommand>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ToolStatus {
    Running,
    Ok,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolCall {
    pub name: String,
    /// The `i`/intent argument omp tools carry, when present.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intent: Option<String>,
    /// JSON-encoded arguments, truncated to 4 KiB.
    pub args: String,
    pub status: ToolStatus,
    /// Result text, truncated to 8 KiB.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Subagents this call (omp's `task` tool) started, in start order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subagents: Vec<Subagent>,
    /// What a `wait` or `coocoo_wait` call waits for (while it runs), or waited for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait: Option<ToolWait>,
}

/// What an agent waits for. Unlike [`AgentStatus::Waiting`], nobody has to do anything.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolWait {
    /// Why, in the agent's own words (`reason` of the call).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// When the waiting began (Unix ms): the start of the call, or of the first one when the
    /// agent waits for the same thing several times in a row.
    pub since: i64,
    /// Empty when it is not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<WaitTarget>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum WaitKind {
    /// A background command.
    Command,
    /// A named long-running process.
    Service,
    /// An omp subagent.
    Subagent,
    /// A Coocoo agent.
    Agent,
    /// The answer of an omp agent it messaged.
    Reply,
    /// Another kind of background job.
    Job,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitTarget {
    pub kind: WaitKind,
    pub id: String,
    /// `agent`: its host when that is another one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Command (cut short by omp), name or title.
    pub label: String,
    /// What the job is about in plain words, when omp or the agent said so: better than `label`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// The whole command when `label` does not show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<i64>,
    /// Its last output or sign of life, when omp reports it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_output_at: Option<i64>,
    /// `subagent`: what it is doing right now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
}

impl WaitTarget {
    pub fn new(kind: WaitKind, id: String, label: String) -> Self {
        Self { kind, id, host: None, label, title: None, command: None, started_at: None, last_output_at: None, activity: None }
    }
}

/// One omp subagent started by a tool call.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subagent {
    /// omp's subagent id (also its name, e.g. `CoreSlice`).
    pub id: String,
    /// Agent type (`task`, `scout`, …).
    pub agent: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// `running`, `completed`, `failed` or `aborted`.
    pub status: String,
    pub started_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_at: Option<i64>,
    /// What it is doing right now (current tool and its intent); only while running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cost_usd: Option<f64>,
    /// `provider/model` it runs on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    /// Its omp session file: read the transcript with `agents.subagentTimeline`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_file: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineItem {
    /// Monotonic per agent; ordering key and pagination cursor.
    pub seq: u64,
    /// Stable id; later upserts with the same id replace the item (keeping the first `seq`).
    pub id: String,
    pub ts: i64,
    pub kind: ItemKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolCall>,
    /// Item still streaming (assistant/thinking text or running tool).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub partial: bool,
    /// Images of a user message or a tool result (screenshots, viewed image files), as the agent
    /// got them (fetch with `agents.image`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<TimelineImage>,
    /// On a `user` item that other agents wrote, not the user: what each of them says. Absent when
    /// the daemon is not sure of that, and from daemons up to 0.28.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub from: Vec<FromAgent>,
    /// On an agent's answer: everything from `quiet.from` up to it needs nothing from the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quiet: Option<Quiet>,
}

/// What another agent says in a message, for people: without the header and the notes that the item's
/// `text` has for the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FromAgent {
    pub kind: FromAgentKind,
    pub agent_id: String,
    pub host_id: String,
    /// The agent's title at that time.
    pub title: String,
    /// The sender of a message is one of these; checked by the daemon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lead: Option<LeadAgent>,
    /// With a report: it still works on this, another report follows.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub more: bool,
    /// Markdown; empty when it says nothing.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FromAgentKind {
    /// It wrote with `coocoo_send`.
    Message,
    /// Reports on work it was given: it answered, its turn was aborted or failed.
    Finished,
    Aborted,
    Error,
    /// It asks the user something; `text` is the question.
    Waiting,
    /// What it asked the user is settled; `text` says how.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LeadAgent {
    Fleet,
    Improver,
}

/// Reports of other agents and what the agent did and said about them, none of which is for the
/// user (clients fold it).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Quiet {
    /// `seq` and `ts` of the message with the reports.
    pub from: u64,
    pub since: i64,
    /// How many reports it brought.
    pub reports: u32,
}

/// One image of a user message or tool result, stored under the agent's data directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineImage {
    /// File name (`<seq>-<index>.<ext>`, or `<seq>-s<index>.<ext>` for a subagent's), the key
    /// for `agents.image`.
    pub name: String,
    pub mime: String,
    /// Bytes.
    pub size: u64,
    /// Pixel size from the image header; absent when it could not be read.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<u32>,
    /// A subagent's image, on the tool item that started it: the subagent's id.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagent: Option<String>,
    /// With `subagent`: the subagent's tool call that returned it (the `id` of that call's item
    /// in `agents.subagentTimeline`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool_call: Option<String>,
    /// With `subagent`: what that call did (its intent, else the tool's name).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
}

/// Payload of `agent.timeline`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineEvent {
    pub agent_id: String,
    pub item: TimelineItem,
}

/// Payload of `agent.delta`: append `text` to item `item_id`'s text.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineDelta {
    pub agent_id: String,
    pub item_id: String,
    pub text: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelinePage {
    /// Oldest first.
    pub items: Vec<TimelineItem>,
    /// More items exist before `items[0].seq`.
    pub has_more: bool,
}

/// A dialog awaiting the user: an omp extension UI request, or a secret an agent asked for.
///
/// `method` is one of `select`, `confirm`, `input`, `editor`, `ask` (then `payload` is the omp
/// `extension_ui_request` frame verbatim) or `secret` (a [`SecretUiPayload`], answered with
/// `secrets.provide`). The client answers omp dialogs with `agents.respond`, whose `response`
/// is the matching omp reply body without `type`/`id`:
/// `{ "value": String }` (select/input/editor), `{ "confirmed": bool }` (confirm),
/// `{ "answers": [{ "id", "selectedOptions": [String], "customInput"? }] }` (ask),
/// `{ "data": { name: value } }` (form), or `{ "cancelled": true }` (any, also declines a
/// `secret`). A relayed copy ([`UiRequest::relay`]) is answered the same way, under the id of
/// the agent whose chat shows it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiRequest {
    pub id: String,
    pub agent_id: String,
    pub method: String,
    pub payload: Value,
    pub created_at: i64,
    /// Set on a copy of another agent's request that a coordinator (or a persona's assistant)
    /// passed on to the user in its own chat: answering the copy answers the original, and both
    /// close once either is answered. `agent_id` is then the agent whose chat shows the copy.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relay: Option<RequestRelay>,
}

/// Where a relayed [`UiRequest`] comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestRelay {
    /// The agent that asked.
    pub agent_id: String,
    pub agent_title: String,
    /// The request in that agent's chat.
    pub request_id: String,
    /// The asking agent's host, when it is another one than the chat's (Fleet Coordinator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
    /// What the relaying agent added (context, a recommendation).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoTask {
    pub content: String,
    /// `pending`, `in_progress`, `completed`, `abandoned`, `blocked`.
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoPhase {
    pub name: String,
    pub tasks: Vec<TodoTask>,
}

/// Full agent state for the agent view (`agents.get`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentDetail {
    pub summary: AgentSummary,
    pub todos: Vec<TodoPhase>,
    pub queued_steering: Vec<String>,
    pub queued_follow_up: Vec<String>,
    /// Leading `queued_steering` entries already handed to the running model; they can no
    /// longer be removed (`agents.removeQueued`).
    #[serde(default)]
    pub queued_live_steered: usize,
    pub requests: Vec<UiRequest>,
    /// Context window size in tokens, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
}

/// A project's Kanban board (`boards.*`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Board {
    /// Every card; a column's order is the order of its cards here (first = top).
    pub cards: Vec<Card>,
    /// External sources whose new entries land in the inbox.
    #[serde(default)]
    pub sources: Vec<BoardSource>,
    /// What `kanban_done` does after the commit.
    #[serde(default)]
    pub done_action: DoneAction,
}

/// What finishing a card (`kanban_done`) does besides moving it to done.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DoneAction {
    /// Commit the agent's directory.
    #[default]
    Commit,
    /// Commit, then push the branch.
    Push,
    /// Commit, push and open a pull request (worktree agents; others only push).
    PullRequest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CardColumn {
    /// From external sources; the user picks what moves on to `todo`.
    Inbox,
    Todo,
    Doing,
    Done,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Card {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    pub column: CardColumn,
    /// Link to the source entry (feed item).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// `BoardSource.id` the card came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// Recurring kind of card (a weekly report, the latest release): a new inbox card with the
    /// same topic replaces this one, in its place, while it is still in the inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topic: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
    /// When the card last entered done (cleared when it moves back). Cards finished before this
    /// field existed have none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_at: Option<i64>,
    /// The agent's closing note (`kanban_done`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// Commit made when the agent finished the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<CommitInfo>,
    /// Agent the card was handed to (`boards.cardStart`/`boards.cardRefine`) or that finished it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// That agent's title at the time, for when it has been deleted since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_title: Option<String>,
    /// Webhook POSTed when work on the card starts (it enters doing).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_url: Option<String>,
    /// Webhook POSTed when the card is finished (it enters done).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub done_url: Option<String>,
    /// Why the last webhook call failed; cleared by the next successful one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_error: Option<String>,
    /// The agent that put the card on the board (`kanban_add`), e.g. a suggestion in the inbox.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<AgentRef>,
    /// What the Fleet Coordinator changed here last, from outside the project.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_change: Option<CardChange>,
    /// Context images from the user (`boards.cardImage`); the agent gets their paths.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub images: Vec<Attachment>,
    /// Its agent is working out a refinement (`boards.cardRefine`) instead of implementing it;
    /// cleared by the refinement, or when the agent's run ends without one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub refining: bool,
    /// The latest refinement: the plan agreed before the work starts, handed to the agent that
    /// implements the card.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub refinement: Option<Refinement>,
    /// Pull request opened when the card was finished (`DoneAction::PullRequest`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pull_request: Option<PullRequestRef>,
    /// Why the push or pull request after finishing the card failed; cleared by a successful
    /// `boards.cardPublish`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub git_error: Option<String>,
}

/// A change of a card by the Fleet Coordinator of another project.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CardChange {
    pub by: AgentRef,
    /// E.g. `text changed, moved from inbox to todo`.
    pub what: String,
    pub at: i64,
}

/// An agent as remembered on a card: its title at the time, for when it has been deleted since.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentRef {
    pub id: String,
    pub title: String,
    /// Its host, when that is a linked one (the Fleet Coordinator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refinement {
    /// Markdown.
    pub text: String,
    /// UI mocks and other files (images, HTML); fetch with `boards.attachment`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub attachments: Vec<Attachment>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_title: Option<String>,
    pub at: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Attachment {
    /// File name, unique within the refinement.
    pub name: String,
    pub mime: String,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardSource {
    pub id: String,
    /// `feed`: RSS/Atom URL; `command`: shell command run in the project directory; `script`: a
    /// small program an agent wrote, run sandboxed in its own state directory. Commands and
    /// scripts print one item per line (plain title or a JSON object).
    pub kind: String,
    /// Feed URL or command (empty for scripts).
    #[serde(default)]
    pub target: String,
    /// Label, e.g. "Svelte changelog" (required for scripts).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Source code of a `script` importer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    pub interval_mins: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    /// Whether the last run of a script was sandboxed (Landlock on Linux).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sandboxed: Option<bool>,
    /// The agent that created or last changed it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_title: Option<String>,
    /// Entry keys already imported (feed guid/link, line or JSON `id`), newest last; deleting a
    /// card does not bring it back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub seen: Vec<String>,
}

/// Payload of `project.board`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BoardEvent {
    pub project_id: String,
    pub board: Board,
}

/// A recurring or one-off agent run of a project (`schedules.*`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Schedule {
    pub id: String,
    pub project_id: String,
    /// Label, also the title of the agents it creates.
    pub name: String,
    /// The message the agent gets on every run.
    pub prompt: String,
    /// Recurring: a 5-field cron expression (or `@daily` etc.) read in `timezone`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cron: Option<String>,
    /// One-off run time (Unix ms).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<i64>,
    /// IANA time zone the cron expression is read in.
    pub timezone: String,
    /// Existing agent of the project prompted on every run; `None`: a new agent per run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// That agent's title when the schedule was saved, for when it has been deleted since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_title: Option<String>,
    /// New agents get their own git worktree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
    /// With `agent_id`: every run starts in a fresh omp session with a handoff note
    /// (`agents.prompt` with `context: "fresh"`) instead of adding to the agent's context.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fresh_context: bool,
    /// Model (`provider/id`) of new agents; `None`: the default.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    pub enabled: bool,
    /// When it runs next; `None` while disabled or once a one-off run is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_run_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_run: Option<ScheduleRun>,
    pub created_at: i64,
    pub updated_at: i64,
    /// The agent that created it (`coocoo_schedule_save`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<AgentRef>,
}

/// What the latest run of a [`Schedule`] did.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduleRun {
    pub at: i64,
    pub outcome: RunOutcome,
    /// The agent that got (or would have got) the prompt.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_title: Option<String>,
    /// Why it was skipped or failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// Started with `schedules.run` instead of by the clock.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub manual: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunOutcome {
    /// The agent got the prompt.
    Started,
    /// The target agent was busy; nothing was sent.
    Skipped,
    /// Creating or prompting the agent failed.
    Failed,
}

/// Payload of `project.schedules`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SchedulesEvent {
    pub project_id: String,
    pub schedules: Vec<Schedule>,
}

/// A project's coordinator (`coordinators.*`, also the payload of `project.coordinator`): one of
/// its agents hands out work to the others, tidies up finished ones and makes a round once a day
/// in a fresh session. Switched off, the record stays so its settings survive.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Coordinator {
    pub project_id: String,
    /// The project's directory, which tells a project added again apart from a new one. Empty
    /// for records written before it was kept.
    #[serde(default)]
    pub project_path: String,
    /// The coordinator agent ([`AgentSummary::role`]); while switched off an ordinary agent.
    pub agent_id: String,
    pub enabled: bool,
    /// Local time of the daily round, `HH:MM`.
    pub time: String,
    /// Further rounds of a day, `HH:MM` each (only the Improver has any).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub more_times: Vec<String>,
    /// IANA time zone `time` is read in.
    pub timezone: String,
    /// It starts no further agent while this many agents of the project are at work.
    pub max_agents: u32,
    /// What the latest round did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_round: Option<ScheduleRun>,
    /// When the next round is due; `None` while switched off, and for one set up with its project
    /// until its first message.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_round_at: Option<i64>,
    /// `next_round_at` heeds the wait for the first message; missing in records of versions
    /// that made rounds without one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waits_known: bool,
    /// When the latest round that reached the agent started: a later round is skipped while
    /// nothing has happened in the project since.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub looked_at: Option<i64>,
    /// The local day (`YYYY-MM-DD` in `timezone`) its current session began on: its first
    /// prompt on a later day starts a fresh one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_day: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// The Fleet Coordinator as a host knows it: the coordinator that may configure this host's
/// coordinators and act on their requests. Every host keeps its own record of at most one, and
/// another one of the same form for the Improver.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetRole {
    pub host_id: String,
    /// Name of that host and project when the role was granted (or last joined).
    pub host_name: String,
    pub project_id: String,
    pub project_name: String,
    pub agent_id: String,
    /// When the user granted the role.
    pub since: i64,
    /// The Improver's: what the user allows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<crate::ImproverMode>,
    /// The Improver's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub seat: Option<crate::ImproverSeat>,
    /// The Improver's: the rule the user accepted ([`crate::PostRule`]), which Coocoo's agents on
    /// this host get with their instructions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rule: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FleetReach {
    /// The host follows this Fleet Coordinator.
    Joined,
    /// Not reachable now; it joins when it is back.
    Offline,
    /// Its Coocoo is too old.
    Outdated,
    /// It follows another Fleet Coordinator ([`FleetHost::other`]).
    Conflict,
    /// It answered with an error ([`FleetHost::error`]).
    Error,
}

/// A linked host as the Fleet Coordinator's daemon sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetHost {
    pub host_id: String,
    pub name: String,
    pub state: FleetReach,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub other: Option<FleetRole>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// `fleet.get`: the Fleet Coordinator this host follows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FleetState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<FleetRole>,
    /// The linked hosts, when the Fleet Coordinator is one of this host's agents.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hosts: Vec<FleetHost>,
}

/// `projects.setPath`: what changing a project's folder did.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderChange {
    pub project: Project,
    /// The project has a coordinator agent, which continues in the new folder.
    pub coordinator_moved: bool,
    pub rules: RulesMove,
}

/// What became of the coordinator's rules (`.coocoo/coordinator.md`) when the folder changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RulesMove {
    /// The old folder has none, or the new one has the same.
    None,
    /// Copied to the new folder; the original stays.
    Copied,
    /// The new folder has other rules: those count, both files stay as they are.
    Kept,
}

/// `coordinators.rules`: the project's rules for its coordinator (`.coocoo/coordinator.md`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoordinatorRules {
    /// Relative to the project directory.
    pub path: String,
    pub text: String,
    pub exists: bool,
}

/// Format of a file Coocoo writes a secret into.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum SecretFormat {
    /// One `NAME=value` line in a dotenv file; other lines stay as they are.
    Dotenv,
    /// The value is the whole file.
    Raw,
}

/// A file Coocoo wrote a secret into.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretFile {
    /// Absolute path on the agent's host.
    pub path: String,
    /// Path relative to the directory it was written in (an agent's directory or the project).
    pub rel_path: String,
    pub format: SecretFormat,
    /// Git branch of that directory when it was written.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

/// A project's secret without its value (`secrets.*`, `project.secrets`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretInfo {
    /// Env var name every agent of the project gets.
    pub name: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<SecretFile>,
    /// The agent that asked for it (`coocoo_secret_request`); `None`: added by the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added_by: Option<AgentRef>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// Payload of `project.secrets`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretsEvent {
    pub project_id: String,
    pub secrets: Vec<SecretInfo>,
}

/// `payload` of a [`UiRequest`] with method `secret`: an agent asks for a secret. Never holds
/// a value; the client answers with `secrets.provide`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretUiPayload {
    /// Always `secret`.
    pub method: String,
    pub name: String,
    /// Why the agent needs it.
    pub description: String,
    pub project_id: String,
    pub project_name: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub multiline: bool,
    /// A secret of this name exists; saving replaces it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replace: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<SecretFileTarget>,
    /// Branch of the agent's directory.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The agent works in its own worktree.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub worktree: bool,
}

/// The file a requested secret is also written into.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SecretFileTarget {
    /// Relative to the agent's directory.
    pub path: String,
    pub format: SecretFormat,
    /// Already ignored by git.
    pub git_ignored: bool,
    /// Not ignored: Coocoo adds it to `.git/info/exclude`.
    pub exclude: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelInfo {
    pub provider: String,
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context_window: Option<u64>,
    #[serde(default)]
    pub reasoning: bool,
    /// `text`, `image`…; empty: not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub input: Vec<String>,
}

/// `agents.usage`: one provider's subscription quota on a host, normalized from
/// `omp usage --json` (every account of the provider that omp is logged in with).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderUsage {
    pub provider: String,
    /// When the quota was read (ms since epoch).
    pub fetched_at: i64,
    /// Quota per window and pool summed over the accounts, shortest window first.
    pub windows: Vec<UsageCapacity>,
    pub accounts: Vec<UsageAccount>,
}

/// Quota left in one window of one pool across all accounts of a provider.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageCapacity {
    /// `5h`, `7d`, …; windows without a duration use the provider's label (`extra`).
    pub window: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    /// Name of a separate pool that only some models draw from (an Anthropic model tier, Codex
    /// Spark, an Antigravity counter such as `Gemini`); absent for the provider-wide pool.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// omp's ids of the quota counters this pool covers (`fable`, `spark`, `anthropic`, …).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pools: Vec<String>,
    /// The requested model draws from this window (always true for provider-wide pools).
    pub gating: bool,
    /// Accounts reporting a limit in this window.
    pub accounts: u32,
    /// Accounts' worth of quota used: each account adds its binding limit's used fraction.
    pub used: f64,
    /// Earliest reset among the window's limits (ms since epoch).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageAccount {
    /// Email, organization or account id, whichever the provider reports.
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub org: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    pub limits: Vec<UsageLimit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageLimit {
    pub id: String,
    pub label: String,
    /// Window label (`5 Hour`, `7 Day`); absent for quotas without a window (extra usage).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<i64>,
    /// `percent`, `usd`, `tokens`, `requests`, `credits`, `minutes`, `bytes` or `unknown`.
    pub unit: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<f64>,
    /// 0–1; above 1 means overage.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_fraction: Option<f64>,
    /// `ok`, `warning`, `exhausted` or `unknown`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

// ─── Browser ──────────────────────────────────────────────────────────────────────────────────

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserTab {
    pub target_id: String,
    pub url: String,
    pub title: String,
    /// Tab most recently created/navigated/focused (agent or user).
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserProfileInfo {
    /// Profile id (= project id; `default` for agents without a project).
    pub id: String,
    pub running: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    pub tabs: Vec<BrowserTab>,
    /// Loopback CDP discovery root handed to omp (`browser.cdpUrl`), e.g. `http://127.0.0.1:41234`
    /// (bound by `browser.cdpEndpoint`); empty while no listener is bound for this profile.
    pub cdp_url: String,
}

/// Payload of `browser.frame`. `data` is the base64 JPEG straight from CDP (no re-encoding).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserFrame {
    pub profile: String,
    pub target_id: String,
    pub data: String,
    /// CSS-pixel size of the page viewport the frame represents.
    pub width: u32,
    pub height: u32,
    /// Monotonic frame counter per watch.
    pub seq: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserConsoleEntry {
    pub profile: String,
    pub target_id: String,
    /// `log`, `info`, `warning`, `error`, `debug`, `exception`, `network`.
    pub level: String,
    pub text: String,
    pub ts: i64,
}

/// What a Forum thread is (`forum.*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForumKind {
    /// Something found out, with its evidence.
    Finding,
    Question,
    /// Its author uses something others must keep off meanwhile ([`ForumThread::covers`]).
    Claim,
    Notice,
}

/// Who wrote a post, set by the daemon. The post's time is also its place in the agent's chat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForumAuthor {
    /// `None`: the user.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The agent's title when it wrote (it may be renamed or deleted since); `User` for the user.
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub role: Option<AgentRole>,
}

/// A thread's opening text or a reply to it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForumPost {
    pub id: String,
    pub author: ForumAuthor,
    pub at: i64,
    /// Markdown.
    pub text: String,
    /// What backs it up: command output, `file:line`, a commit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<String>,
    /// The original sources: `file:line`, commit, card, URL.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub refs: Vec<String>,
    /// The agents it was addressed to.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mentions: Vec<AgentRef>,
}

/// Why a thread is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForumEnd {
    /// By its author or the user; a claim is released by that.
    Closed,
    /// Its time was up without further activity.
    Expired,
    /// The agent that held the claim was archived or deleted.
    HolderGone,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForumClosed {
    pub at: i64,
    pub why: ForumEnd,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<ForumAuthor>,
}

/// A thread of a host's Forum (`<data_dir>/forum/<id>.json`). Ids are random, so threads of
/// several hosts can stand side by side (`host_id`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForumThread {
    pub id: String,
    pub host_id: String,
    /// The project it belongs to; `None`: the whole host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// That project's name when it was opened.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    pub kind: ForumKind,
    pub title: String,
    /// Claims: what is claimed, as `<type>:<what>`. The holder is the author, until `expires_at`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub covers: Option<String>,
    pub post: ForumPost,
    /// Oldest first; left out (see `reply_count`) in lists and events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub replies: Vec<ForumPost>,
    pub reply_count: usize,
    pub created_at: i64,
    /// Latest post (claims: also renewal).
    pub updated_at: i64,
    /// It closes by itself then. A reply puts it off by `ttl_mins`, but not a claim's.
    pub expires_at: i64,
    pub ttl_mins: u32,
    /// `None` while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<ForumClosed>,
}

/// What an entry of “Needs you” wants from the user (`needs.*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NeedKind {
    /// One of [`Need::options`], or the user's own words. The answer goes back to the agent.
    Decision,
    /// Something only the user can do, to be ticked off.
    Todo,
}

/// Why an entry is closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NeedEnd {
    /// The user answered ([`NeedClosed::answer`]).
    Answered,
    /// The user ticked it off, or put a decision away without an answer.
    Done,
    /// The agent that added it, or its project's coordinator, closed it.
    Agent,
    /// Its pull request was merged.
    Merged,
    /// Its pull request was closed without a merge.
    PrClosed,
    /// Its card is done.
    CardDone,
    /// Its card was deleted.
    CardGone,
    /// The agent that asked was archived or deleted, and nobody is there to take the answer.
    AgentGone,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedClosed {
    pub at: i64,
    pub why: NeedEnd,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answer: Option<String>,
    /// What the agent that closed it says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// An agent reports an urgent entry as solved: it stays until the user has seen that.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedSolved {
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One thing to do, or to look at first, for an entry of “Needs you”.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedStep {
    pub text: String,
    /// `http(s)` address where it is done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// As [`Need::link_label`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_label: Option<String>,
    /// A value the user needs there, to be copied.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub copy: Option<String>,
}

/// A picture or draft shown in an entry of “Needs you” (`needs.picture`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedPicture {
    /// Never used twice, so a client can keep the file.
    pub name: String,
    pub mime: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caption: Option<String>,
}

/// What the user asks the agent of an open to-do (`needs.ask`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum NeedAsk {
    /// To do it itself, as far as it can. A message, no permission.
    DoIt,
    /// How it is done.
    How,
    /// [`NeedAsked::text`].
    Text,
}

/// The user's last question about an open to-do.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedAsked {
    pub at: i64,
    pub what: NeedAsk,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Who got it: the agent that added the entry, or its project's coordinator.
    pub to: AgentRef,
    /// The entry was changed since; the note is what the agent says besides.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reply: Option<NeedReply>,
}

/// GitHub cannot merge the pull request of an entry as it is.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedConflict {
    /// Seen since.
    pub at: i64,
    /// Who was told to have it resolved: the agent that added the entry, or its project's
    /// coordinator. `None`: nobody is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to: Option<AgentRef>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedReply {
    pub at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Something an agent of this host needs from the user, beyond its open dialogs. All texts are
/// plain text.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Need {
    pub id: String,
    pub host_id: String,
    pub kind: NeedKind,
    /// The project it is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    /// That project's host, when it is a linked one (entries of the Fleet Coordinator).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_host: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_name: Option<String>,
    pub title: String,
    pub reason: String,
    /// The answers offered for a decision.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// What each of `options` leads to, in their order; empty for one that says it itself. Not
    /// there when all do.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<String>,
    /// Which of them the agent recommends.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<usize>,
    /// `http(s)` address.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    /// What is there, in the agent's words: shown together with the address's host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_label: Option<String>,
    /// What to do, one after the other; for a decision what to look at first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<NeedStep>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub pictures: Vec<NeedPicture>,
    /// How the user sees that it worked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worked: Option<String>,
    /// What to do if it did not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub otherwise: Option<String>,
    /// What happens by itself afterwards.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub after: Option<String>,
    /// `YYYY-MM-DD`: up to when it matters, or when it can be done.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due: Option<String>,
    /// The time on that day, when there is one (Unix ms; `due` is its day in the host's zone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub due_at: Option<i64>,
    /// When the user is reminded of `due_at`, early enough to make it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remind_at: Option<i64>,
    /// They were, which happens once.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reminded_at: Option<i64>,
    /// Address of a GitHub pull request: merged or closed, it closes the entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<NeedConflict>,
    /// A card of the project's board. One of this host closes the entry when it is done or deleted.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub card_id: Option<String>,
    /// Why it cannot wait; only then it is urgent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub urgent: Option<String>,
    /// The user made an urgent entry an ordinary one: no agent makes it urgent again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub calmed: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub solved: Option<NeedSolved>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked: Option<NeedAsked>,
    /// The agent goes on once a to-do is done, so it is told.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub tell: bool,
    /// Who added it, set by the daemon.
    pub author: AgentRef,
    /// The user put it off until then.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snoozed_until: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
    /// `None` while it is open.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub closed: Option<NeedClosed>,
}

/// What something open for the user is, in the order the morning message names it (`push.open`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum OpenKind {
    /// An urgent entry of “Needs you”.
    Urgent,
    /// An agent waits for the user in a dialog, or stopped with an error.
    Waiting,
    /// An entry whose date is today or past.
    Due,
    Decision,
    Todo,
    /// A finished turn nobody has read.
    Finished,
}

/// One thing that is open for the user on a host (`push.open`), for the morning message.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenItem {
    pub kind: OpenKind,
    /// Title of the agent it comes from.
    pub agent: String,
    /// Since when.
    pub ts: i64,
    /// Items with the same text here are one thing, also on different hosts.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub same: Option<String>,
}

/// Payload of `needs.updated`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeedsEvent {
    /// The entry that was added, changed or closed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub need: Option<Need>,
    /// It just became urgent: tell the user now.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub alert: bool,
    /// Its time is near: tell the user now. `alert` is set as well, for clients that do not know this.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remind: bool,
    /// All dialogs and stopped agents put off (`needs.snooze`), when that changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub later: Option<std::collections::BTreeMap<String, i64>>,
}
