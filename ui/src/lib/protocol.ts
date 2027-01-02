// TS mirror of crates/coocoo-proto/src/{types,wire}.rs and the method table in docs/PROTOCOL.md.
// All JSON is camelCase; Rust `Option` fields are optional properties here.

// ─── Envelopes ────────────────────────────────────────────────────────────────────────────────

import type { QuotaEvent } from './quotaNews';

export interface RequestFrame {
  id: number;
  method: string;
  params?: unknown;
  host?: string;
}

export interface ApiError {
  code: ApiErrorCode | string;
  message: string;
}

export type ApiErrorCode =
  | 'invalid_params'
  | 'not_found'
  | 'unknown_method'
  | 'conflict'
  | 'nothing_to_commit'
  | 'unauthorized'
  | 'unavailable'
  | 'forbidden'
  | 'internal';

export interface ResponseFrame {
  id: number;
  result?: unknown;
  error?: ApiError;
}

export interface EventFrame {
  event: string;
  host: string;
  data: unknown;
}

export type ServerFrame = ResponseFrame | EventFrame;

// ─── Hosts ────────────────────────────────────────────────────────────────────────────────────

export type HostKind = 'local' | 'direct' | 'ssh';

export interface HostInfo {
  id: string;
  name: string;
  kind: HostKind;
  online: boolean;
  os?: string;
  arch?: string;
  version?: string;
  /** `ws://…` for direct peers, `user@host` for SSH peers. */
  address?: string;
  error?: string;
  ompVersion?: string;
}

export interface ProcStat {
  /** Agent id, `browser:<profile>`, or `daemon`. */
  key: string;
  pid: number;
  rss: number;
  cpu: number;
}

export interface HostStats {
  hostId: string;
  ts: number;
  cpu: number;
  cpuCount: number;
  memUsed: number;
  memTotal: number;
  load: [number, number, number];
  procs: ProcStat[];
  /** What uses the CPUs most, the most first; missing from an older daemon. */
  top?: TopProgram[];
}

/** All processes of one name that belong together. */
export interface TopProgram {
  name: string;
  count: number;
  /** Percent of one core. */
  cpu: number;
  /** The `ProcStat.key` they run under, if Coocoo started them. */
  key?: string;
}

/**
 * A pseudo-terminal: a login shell (keeps running while nobody is attached), or the run of a
 * project action, which stays listed after it ended until restarted or closed.
 */
export interface TerminalInfo {
  id: string;
  cwd: string;
  shell: string;
  cols: number;
  rows: number;
  createdAt: number;
  action?: TerminalAction;
  /** When the process ended (ms); only action runs are kept after that. */
  exitedAt?: number;
  /** Exit status; missing after a signal (stopped). */
  exitCode?: number;
}

export interface TerminalAction {
  projectId: string;
  actionId: string;
  name: string;
  /** Directory it was started for (project path or agent cwd), before the action's own `cwd`. */
  base: string;
}

// ─── Projects / git ───────────────────────────────────────────────────────────────────────────

export type ActionScope = 'project' | 'agent' | 'both';

/** One entry of `.coocoo/actions.toml`. */
export type ProjectAction = {
  id: string;
  name: string;
  icon?: string;
  scope: ActionScope;
  default?: boolean;
  confirm?: string;
} & (
  | { kind: 'run'; command: string; cwd?: string }
  | { kind: 'prompt'; prompt: string; worktree?: boolean }
  | { kind: 'url'; url: string; target?: 'browser' | 'external' }
);

export interface Project {
  id: string;
  hostId: string;
  name: string;
  path: string;
  addedAt: number;
  git?: GitInfo;
  devUrls?: string[];
  /** Favicon/app icon/logo found in the project; fetch with `projects.icon`. */
  icon?: { path: string; modified: number };
  /** From `.coocoo/actions.toml`, in file order. */
  actions?: ProjectAction[];
  /** Problems in that file (`actions.toml:LINE:COL – …`). */
  actionErrors?: string[];
  /** From `.coocoo/persona.toml`: the assistant this project is the home of. */
  persona?: Persona;
  /** Problems in that file (`persona.toml:LINE:COL – …`). */
  personaErrors?: string[];
}

export interface Persona {
  name: string;
  /** `#RRGGBB`. */
  color?: string;
  /** Uninterpreted. */
  voice?: string;
  wakeWord?: string;
  /** The idle hibernation never stops the project's agents (worktrees excepted). */
  keepAwake: boolean;
  /** Fetch it with `projects.personaAvatar`. */
  hasAvatar: boolean;
  /** Keys Coocoo does not know. */
  extra?: Record<string, unknown>;
}

export interface GitInfo {
  branch?: string | null;
  head?: string | null;
  upstream?: string | null;
  ahead: number;
  behind: number;
  changed: number;
  lastCommit?: CommitInfo | null;
  worktrees: Worktree[];
  /** Newest `FETCH_HEAD` mtime (ms) over all worktrees: how current `ahead`/`behind` are. */
  fetchedAt?: number;
  /** Default remote for pushes of branches without upstream: `origin`, else the only remote. Absent when the repo has no (unambiguous) remote. */
  remote?: string;
  /** Present when that default remote's URL points to github.com. */
  github?: GithubInfo;
}

export interface GithubInfo {
  /** `owner/name`. */
  repo: string;
  /** Remote name, e.g. `origin`. */
  remote: string;
  /** `unknown` until the first PR call (`git.prStatus` etc.) on this daemon. */
  gh: 'unknown' | 'ready' | 'missing' | 'loggedOut';
  /** Allowed by the repo; `[]` until known. */
  mergeMethods: MergeMethod[];
  deleteBranchOnMerge: boolean;
}

export type MergeMethod = 'squash' | 'merge' | 'rebase';

export interface PullRequestInfo {
  number: number;
  url: string;
  title: string;
  state: 'open' | 'closed' | 'merged';
  draft: boolean;
  /** Base branch name. */
  base: string;
  checks: PrChecks;
  review?: 'approved' | 'changesRequested' | 'reviewRequired';
  /** GitHub mergeStateStatus verbatim: CLEAN, HAS_HOOKS, UNSTABLE, BLOCKED, BEHIND, DIRTY, DRAFT, UNKNOWN. Mergeable only when CLEAN or HAS_HOOKS. */
  mergeState: string;
  /** The PR's head commit (full sha); absent in older caches. */
  headSha?: string;
  /** Unix ms. */
  fetchedAt: number;
}

export interface PrChecks {
  total: number;
  passed: number;
  failed: number;
  pending: number;
  failing: PrCheck[];
}

export interface PrCheck {
  name: string;
  url?: string;
}

export interface CommitInfo {
  sha: string;
  summary: string;
  author: string;
  ts: number;
}

export interface Worktree {
  path: string;
  branch?: string | null;
  head?: string | null;
  isMain: boolean;
  changed?: number;
  /** Upstream of the checked-out branch, with counts against it. */
  upstream?: string;
  /** The upstream's remote branch was deleted (pruned by a fetch); `ahead`/`behind` are 0 then. */
  upstreamGone?: boolean;
  ahead: number;
  behind: number;
  /** Linked worktrees on a branch: counts against the main worktree's branch. */
  baseAhead?: number;
  baseBehind?: number;
  /** Commits ahead of the base whose changes are all in it already (squash/rebase merged). */
  changesInBase?: boolean;
  /** Unmerged paths. */
  conflicts: number;
  operation?: GitOperation;
  /** The branch's pull request (open one preferred over closed/merged), from the daemon's cache. */
  pullRequest?: PullRequestInfo;
  /** When the PR status of this branch was last fetched (Unix ms); absent = never. Also set when no PR exists. */
  prCheckedAt?: number;
}

export type GitOperation = 'merge' | 'rebase' | 'cherryPick' | 'revert' | 'bisect';

export type DiffFileStatus = 'M' | 'A' | 'D' | 'R' | '?';

export interface DiffFile {
  path: string;
  oldPath?: string;
  status: DiffFileStatus | string;
  additions: number;
  deletions: number;
  binary: boolean;
  patch: string;
}

export interface DiffResult {
  cwd: string;
  base: string;
  files: DiffFile[];
  truncated: boolean;
}

export interface FsEntry {
  name: string;
  path: string;
  isDir: boolean;
  isGit: boolean;
  /** Bytes; files only. */
  size?: number;
  /** Last modification, Unix ms. */
  modified?: number;
}

export interface DiffStat {
  files: number;
  additions: number;
  deletions: number;
}

// ─── Agents ───────────────────────────────────────────────────────────────────────────────────

export type AgentStatus = 'starting' | 'running' | 'idle' | 'waiting' | 'error' | 'hibernated' | 'stopped';

/** `coordinator`: the project's coordinator (`Coordinator.agentId` while it is switched on). */
export type AgentRole = 'coordinator';

export interface WorktreeRef {
  path: string;
  branch: string;
  base: string;
}

export interface TodoSummary {
  done: number;
  total: number;
  current?: string;
}

export interface TaskSummary {
  /** One or two sentences, single line. */
  text: string;
  /** When the user message it belongs to was sent (Unix ms). */
  since?: number;
}

export interface AgentSummary {
  id: string;
  hostId: string;
  projectId?: string;
  title: string;
  cwd: string;
  worktree?: WorktreeRef;
  status: AgentStatus;
  model?: string;
  thinking?: string;
  createdAt: number;
  lastActivityAt: number;
  preview?: string;
  unread: boolean;
  contextPercent?: number;
  /** Tokens in the context of the current omp session, as of its last turn. */
  contextTokens?: number;
  /** Set while the context is large enough that a new task should start in a fresh session: the
   *  time (Unix ms) from which `agents.prompt` with `context: "auto"` does so. */
  freshAfter?: number;
  /** `seq` of the `contextCut` item whose fresh start `agents.keepContext` can still take back. */
  freshUndo?: number;
  /** The fresh start the current omp session began with (`seq` of its `contextCut` item and
   *  when); unset in the agent's first session. */
  sessionCut?: { seq: number; at: number };
  /** All omp sessions of the agent together. */
  costUsd?: number;
  tokens?: number;
  pendingRequests: number;
  parentId?: string;
  error?: string;
  todos?: TodoSummary;
  /** The agent's own summary of its current task (host tool `coocoo_task_summary`). */
  task?: TaskSummary;
  sessionFile?: string;
  diff?: DiffStat;
  subagents: number;
  /** When the user pinned it to the top of the sidebar (Unix ms; `agents.pin`). */
  pinnedAt?: number;
  role?: AgentRole;
  /** It is the Fleet Coordinator (`FleetRole`). */
  fleet?: boolean;
  /** It is the Improver (`ImproverState`). */
  improver?: boolean;
  /** Agents (also of linked hosts) it handed work to (`coocoo_spawn`/`coocoo_send`) and is still owed a report by, in hand-out order. */
  awaiting?: string[];
  /** What it waits for right now in a `wait` or `coocoo_wait` call; its status stays `running`. */
  wait?: ToolWait;
  /** A provider's limit holds it back until `until`; its status stays `running` or `starting`.
   *  `turn`: a turn was interrupted, else only messages wait. */
  /** `reserve`: not at the limit yet; another agent started it while little of the short window was left. */
  paused?: { provider: string; until: number; since: number; turn?: boolean; reserve?: boolean };
  /** Its model refused its latest turn: status `error`, or `running` while another one takes over.
   *  `agents.setModel` with another model has the turn go on. */
  refused?: AgentRefusal;
  /** It works with another model since a refusal, until its next fresh context. */
  standIn?: { insteadOf: string; since: number; auto?: boolean };
}

export interface AgentRefusal {
  model: string;
  /** `cyber`, `bio`…, as the provider calls it. */
  category?: string;
  explanation?: string;
  at: number;
  /** The model that took over refused as well. */
  again?: boolean;
  /** Offered to go on with; follows a moment later. `blind`: it sees no images. */
  next?: { model: string; name: string; blind?: boolean };
  /** Why it did not go on by itself although that is switched on. */
  obstacle?: string;
}

/** What happens after a refusal; without `model` the one its provider names for that. */
export interface RefusalChoice {
  auto: boolean;
  model?: string;
}

export interface RefusalSettings {
  host: RefusalChoice;
  /** Projects with a choice of their own. */
  projects: Record<string, RefusalChoice>;
}

/** An image sent with a card (`boards.cardAdd`/`cardUpdate`): PNG, JPEG, GIF or WebP, ≤ 5 MiB. */
export interface ImageUpload extends ImageInput {
  name?: string;
}

export interface ImageInput {
  mimeType: string;
  /** Base64 without the `data:` prefix. */
  data: string;
}

/** `command`: output of a slash command omp ran itself (plain text). */
/** `contextCut`: from here on the agent works in a fresh omp session; `text` is the handoff note
 *  that session started with. */
export type ItemKind = 'user' | 'assistant' | 'thinking' | 'tool' | 'notice' | 'error' | 'command' | 'contextCut';

/** One entry of omp's slash-command catalog. */
export interface SlashCommand {
  /** Without the leading `/`. */
  name: string;
  source: 'builtin' | 'skill' | 'extension' | 'custom' | 'mcp_prompt' | 'file';
  aliases?: string[];
  description?: string;
  /** Argument hint, e.g. `[on|off|status]`. */
  hint?: string;
  subcommands?: { name: string; description?: string; usage?: string }[];
}

export type ToolStatus = 'running' | 'ok' | 'error';

export interface ToolCall {
  name: string;
  intent?: string;
  /** JSON-encoded arguments, truncated to 4 KiB. */
  args: string;
  status: ToolStatus;
  output?: string;
  durationMs?: number;
  /** Subagents this call (omp's `task` tool) started. */
  subagents?: Subagent[];
  /** What a `wait` or `coocoo_wait` call waits (or waited) for; unset from older daemons. */
  wait?: ToolWait;
}

/** Unlike the status `waiting`, nobody has to do anything. */
export interface ToolWait {
  /** Why, in the agent's own words; unset from older daemons and sessions. */
  reason?: string;
  /** Start of the call, or of the first one when the agent waits for the same thing repeatedly. */
  since: number;
  /** Unset when it is not known. */
  targets?: WaitTarget[];
}

export type WaitKind = 'command' | 'service' | 'subagent' | 'agent' | 'reply' | 'job';

export interface WaitTarget {
  kind: WaitKind;
  id: string;
  /** `agent`: its host when that is another one. */
  host?: string;
  label: string;
  /** What a job is about in plain words, where known: better than `label`. */
  title?: string;
  /** The whole command when `label` is cut short. */
  command?: string;
  startedAt?: number;
  lastOutputAt?: number;
  /** `subagent`: what it is doing right now. */
  activity?: string;
}

export interface Subagent {
  id: string;
  /** Agent type (`task`, `scout`, …). */
  agent: string;
  description?: string;
  status: 'running' | 'completed' | 'failed' | 'aborted';
  startedAt: number;
  endedAt?: number;
  /** Current tool and intent, while running. */
  activity?: string;
  toolCount?: number;
  costUsd?: number;
  model?: string;
  sessionFile?: string;
}

export interface TimelineItem {
  seq: number;
  id: string;
  ts: number;
  kind: ItemKind;
  text?: string;
  tool?: ToolCall;
  partial?: boolean;
  /** Images of a user message or a tool result (screenshots, viewed image files), as the agent
   *  got them (fetch with `agents.image`). */
  images?: TimelineImage[];
  /** On a `user` item that other agents wrote, not the user: what each of them says. Absent when the
   *  daemon is not sure of that, and from daemons up to 0.28. */
  from?: FromAgent[];
  /** On an agent's answer: everything from `seq` `from` (a message with `reports` reports of other
   *  agents, at `since`) up to it needs nothing from the user. Absent from daemons up to 0.26. */
  quiet?: { from: number; since: number; reports: number };
}

/** What another agent says in a message, without the header and notes that `text` has for the model. */
export interface FromAgent {
  /** `message` of `coocoo_send`; else a report: it answered, was stopped or failed, asks the user
   *  something (`waiting`), or that is settled (`closed`). */
  kind: 'message' | 'finished' | 'aborted' | 'error' | 'waiting' | 'closed';
  agentId: string;
  hostId: string;
  title: string;
  /** The sender is the Fleet Coordinator or the Improver, checked by the daemon. */
  lead?: 'fleet' | 'improver';
  /** It still works on this: another report follows. */
  more?: boolean;
  /** Markdown; absent when it says nothing. */
  text?: string;
}

/** One image of a user message or tool result, stored with the agent. */
export interface TimelineImage {
  /** `<seq>-<index>.<ext>` (`<seq>-s<index>.<ext>` for a subagent's), the key for `agents.image`. */
  name: string;
  mime: string;
  size: number;
  /** Pixel size from the image header; absent when it could not be read. */
  width?: number;
  height?: number;
  /** A subagent's image, on the tool item that started it: the subagent's id. */
  subagent?: string;
  /** With `subagent`: the id of its tool call's item in `agents.subagentTimeline`. */
  toolCall?: string;
  /** With `subagent`: that call's intent, else the tool's name. */
  title?: string;
}

export interface TimelineEvent {
  agentId: string;
  item: TimelineItem;
}

export interface TimelineDelta {
  agentId: string;
  itemId: string;
  text: string;
}

export interface TimelinePage {
  items: TimelineItem[];
  hasMore: boolean;
}

export type UiRequestMethod = 'select' | 'confirm' | 'input' | 'editor' | 'ask' | 'form' | 'secret';

export interface UiRequest {
  id: string;
  agentId: string;
  method: UiRequestMethod | string;
  /** The omp `extension_ui_request` frame verbatim. */
  payload: UiRequestPayload;
  createdAt: number;
  /**
   * A copy of another agent's request that this agent (a coordinator or a persona's assistant)
   * passed on to the user: answering it (`agents.respond`/`secrets.provide` with this agent's id
   * and this request's id) answers the original; both close once either is answered.
   */
  relay?: RequestRelay;
}

export interface RequestRelay {
  /** The agent that asked. */
  agentId: string;
  agentTitle: string;
  /** The request in that agent's chat. */
  requestId: string;
  /** Its host, when it is another one than the chat's (Fleet Coordinator). */
  hostId?: string;
  /** Context or a recommendation from the agent that passed it on. */
  note?: string;
}

export interface TodoTask {
  content: string;
  status: 'pending' | 'in_progress' | 'completed' | 'abandoned' | 'blocked' | string;
}

export interface TodoPhase {
  name: string;
  tasks: TodoTask[];
}

/** A project's Kanban board: a column's order is the order of its cards (first = top). */
export interface Board {
  cards: Card[];
  sources: BoardSource[];
  /** What `kanban_done` does beyond committing. */
  doneAction: DoneAction;
}

export type DoneAction = 'commit' | 'push' | 'pullRequest';

export type CardColumn = 'inbox' | 'todo' | 'doing' | 'done';

export interface Card {
  id: string;
  title: string;
  body?: string;
  column: CardColumn;
  url?: string;
  /** `BoardSource.id` it came from. */
  source?: string;
  /** Recurring kind of card: a new inbox card with the same topic replaces it while it is in the inbox. */
  topic?: string;
  createdAt: number;
  updatedAt: number;
  /** When it last entered done (cleared when moved back); absent on cards finished before Coocoo recorded it. */
  doneAt?: number;
  /** The agent's closing note. */
  note?: string;
  commit?: CommitInfo;
  /** Agent the card was handed to, or that finished it. */
  agentId?: string;
  /** That agent's title at the time (it may have been deleted since). */
  agentTitle?: string;
  /** Webhooks POSTed when the card enters doing / done. */
  startUrl?: string;
  doneUrl?: string;
  /** Why the last webhook call failed. */
  hookError?: string;
  /** Its agent is working out a refinement (`boards.cardRefine`). */
  refining?: boolean;
  /** The agent that put the card on the board (`kanban_add`), e.g. a suggestion in the inbox. */
  addedBy?: AgentRef;
  /** What the Fleet Coordinator changed here last, from outside the project. */
  lastChange?: { by: AgentRef; what: string; at: number };
  /** Context images from the user (`boards.cardImage`); the agent gets their paths. */
  images?: Attachment[];
  /** The latest refinement, handed to the agent that implements the card. */
  refinement?: Refinement;
  /** The pull request opened for it when it was done. */
  pullRequest?: { number: number; url: string };
  /** Why push / PR creation after `kanban_done` failed; cleared by a successful `boards.cardPublish`. */
  gitError?: string;
}

/** An agent as remembered on what it made. */
export interface AgentRef {
  id: string;
  title: string;
  /** Its host, when that is a linked one (the Fleet Coordinator). */
  hostId?: string;
}

export interface Refinement {
  /** Markdown. */
  text: string;
  /** UI mocks (images, HTML); fetch with `boards.attachment`. */
  attachments?: Attachment[];
  agentId?: string;
  agentTitle?: string;
  at: number;
}

export interface Attachment {
  name: string;
  mime: string;
  size: number;
}

export type SourceKind = 'feed' | 'command' | 'script';

/** Schedules an importer can run on, in minutes. */
export const IMPORT_INTERVALS = [15, 60, 360, 1440] as const;

export interface BoardSource {
  id: string;
  /** `feed` (RSS/Atom URL), `command` (run in the project, one card per output line) or
   *  `script` (a program an agent wrote, run sandboxed in its own directory). */
  kind: SourceKind;
  /** Feed URL or command; empty for scripts. */
  target: string;
  name?: string;
  script?: string;
  intervalMins: number;
  checkedAt?: number;
  error?: string;
  /** Whether a script's last run was sandboxed. */
  sandboxed?: boolean;
  /** Agent that created or last changed it. */
  agentId?: string;
  agentTitle?: string;
}

/** Result of adding, changing or running a source. */
export interface SourceRun {
  source: BoardSource;
  imported: number;
}

/** Outcome of one run of a `Schedule`. */
export interface ScheduleRun {
  /** When it ran (Unix ms). */
  at: number;
  /** started: the agent got the prompt; skipped: the target agent was busy (or archived);
   *  failed: creating/prompting failed (`message` says why). */
  outcome: 'started' | 'skipped' | 'failed';
  /** The agent that got (or would have got) the prompt. */
  agentId?: string;
  agentTitle?: string;
  /** Skip reason or error. */
  message?: string;
  /** Started with `schedules.run` ("Run now") instead of by the clock. */
  manual?: boolean;
}

/** A scheduled agent run: on a cron schedule or once, a new agent or an existing one gets `prompt`. */
export interface Schedule {
  id: string;
  projectId: string;
  /** Label, also the title of the agents it creates. */
  name: string;
  /** The message the agent gets on every run (Markdown/plain text). */
  prompt: string;
  /** Recurring: 5-field cron `minute hour day-of-month month day-of-week` (lists `,`, ranges `-`,
   *  steps `/`, `*`, month names jan–dec, weekday names sun–sat, 0 and 7 = Sunday; day-of-month and
   *  day-of-week both restricted = either matches, as in Vixie cron) or one of `@hourly`, `@daily`,
   *  `@weekly`, `@monthly`, `@yearly`. Read in `timezone`. Absent for a one-off run. */
  cron?: string;
  /** One-off run time (Unix ms); absent for cron schedules. */
  at?: number;
  /** IANA time zone the cron expression is read in, e.g. "Europe/Berlin". */
  timezone: string;
  /** Prompt this existing agent of the project on every run; absent = create a new agent per run. */
  agentId?: string;
  /** That agent's title when the schedule was saved (for when it is deleted). */
  agentTitle?: string;
  /** New agents get their own git worktree (only without agentId). Omitted when false. */
  worktree?: boolean;
  /** With agentId: every run starts in a fresh omp session with a handoff note instead of
   *  adding to the agent's context. Omitted when false. */
  freshContext?: boolean;
  /** Model (`provider/id`) for new agents; absent = default. */
  model?: string;
  enabled: boolean;
  /** Next time it runs (Unix ms); absent while disabled or when a one-off run is over. */
  nextRunAt?: number;
  lastRun?: ScheduleRun;
  createdAt: number;
  updatedAt: number;
  /** The agent that created it via its `coocoo_schedule_save` tool. */
  addedBy?: AgentRef;
}

/** A project's coordinator (`coordinators.*`). The record stays when it is switched off
 *  (`enabled: false`) so its settings survive. */
export interface Coordinator {
  /** The project's directory; empty for records of older daemons. */
  projectPath?: string;
  projectId: string;
  /** The coordinator agent. With `enabled: false` it is an ordinary agent again (or gone). */
  agentId: string;
  enabled: boolean;
  /** Local time of the daily round, "HH:MM". */
  time: string;
  /** Further rounds of a day (only the Improver has any). */
  moreTimes?: string[];
  /** IANA zone `time` is read in. */
  timezone: string;
  /** It starts no further agent while this many agents of the project are at work. */
  maxAgents: number;
  /** Outcome of the last round. */
  lastRound?: ScheduleRun;
  /** Unix ms; absent while disabled, and for one set up with its project until its first message. */
  nextRoundAt?: number;
  createdAt: number;
  updatedAt: number;
}

/** The Fleet Coordinator as a host knows it (`fleet.*`); every host follows one at most. The
 *  Improver's record has the same form (`improver.*`). */
export interface FleetRole {
  hostId: string;
  hostName: string;
  projectId: string;
  projectName: string;
  agentId: string;
  /** When the user granted the role (Unix ms). */
  since: number;
  /** The Improver's: what the user allows it. */
  mode?: ImproverMode;
  /** The Improver's: of one and the same (`line`), the highest `term` is the one that counts. */
  seat?: { line: string; term: number };
  /** The Improver's: the rule the user accepted, in the instructions of every agent on the host. */
  rule?: string;
}

/** A linked host as the Fleet Coordinator's daemon sees it. */
export interface FleetHost {
  hostId: string;
  name: string;
  state: 'joined' | 'offline' | 'outdated' | 'conflict' | 'error';
  /** With `conflict`: the one it follows. */
  other?: FleetRole;
  /** With `error`. */
  error?: string;
}

export interface FleetState {
  role?: FleetRole;
  /** The linked hosts, on the Fleet Coordinator's own host. */
  hosts?: FleetHost[];
}

/** `suggest`: only cards in the inbox; `arrange`: it may also hand out small, reversible, tested work. */
export type ImproverMode = 'suggest' | 'arrange';

/** When finished work counts as there: merged, in a published release, live, or when its agent says so. */
export type FeedRule = 'merged' | 'released' | 'live' | 'done';

export interface FeedTable {
  head: string[];
  rows: string[][];
}

export interface FeedImage {
  /** The key for `feed.image`. */
  name: string;
  alt: string;
  width: number;
  height: number;
}

/** What the user said about an entry, and what the agents made of it. */
export interface FeedComment {
  id: string;
  at: number;
  text: string;
  /** Who got it: the project's coordinator, without one the agent that wrote the entry. */
  to: AgentRef;
  /** Nobody was there to take it; sent again with its id as `key`, it goes out anew. */
  undelivered?: boolean;
  replies?: { id: string; at: number; text: string; by: AgentRef; seenAt?: number }[];
}

/** Something finished in a project (`feed.*`): a post, or a line in the list of small changes. */
export interface FeedEntry {
  id: string;
  hostId: string;
  projectId: string;
  /** Kept with it: the project may be gone. */
  projectName: string;
  kind: 'feature' | 'small';
  title: string;
  text?: string;
  table?: FeedTable;
  images?: FeedImage[];
  /** Since when it is there (Unix ms). */
  at: number;
  by: FeedRule;
  /** What shows it: `#12`, a version. */
  ref?: string;
  url?: string;
  /** The change itself, the same on every host. */
  change?: string;
  /** The user saw it, on any device. */
  seenAt?: number;
  takenBackAt?: number;
  /** The oldest first. */
  comments?: FeedComment[];
}

export interface FeedPage {
  entries: FeedEntry[];
  /** Entries not among them. */
  older: number;
  /** New in this visit: ids of entries and of replies to comments. */
  new: string[];
  /** Posts (not small changes) the user has not seen. */
  unseen: number;
  /** Replies the user has not seen. */
  replies?: number;
  /** Who gets a comment, by entry; an entry without one has nobody to take it. Missing: the host
   *  takes no comments (up to 0.31). */
  to?: Record<string, AgentRef>;
  /** Its entries can be moved to another project; missing up to 0.33. */
  moves?: boolean;
}

export interface FeedProject {
  projectId: string;
  rule: FeedRule;
  /** What Coocoo would take, and why, from what it finds in the project. */
  suggested: FeedRule;
  why: string;
}

/** Something that runs on a host and can be looked at in a browser (`pages.*`). */
export interface RunningPage {
  id: string;
  hostId: string;
  projectId: string;
  projectName: string;
  /** By its agent, else the title of the page. */
  name: string;
  url: string;
  /** `preview`: an agent put it there to be looked at; `app`: it belongs to a project and is always on. */
  kind: 'preview' | 'app';
  /** From where the address opens: only on its host, in the network of that host, everywhere. */
  reach: 'host' | 'home' | 'anywhere';
  since: number;
  agent?: AgentRef;
  /** Runs for more than a day although its agent is finished. */
  forgotten?: boolean;
  /** When the picture was taken (`pages.image`). */
  picture?: number;
}

/** The Improver as a host knows it (`improver.*`): off without `role`. */
export interface ImproverState {
  role?: FleetRole;
  /** The linked hosts, on its own host. */
  hosts?: FleetHost[];
  /** On the host it runs on or ran on; its rounds, model and rules are its coordinator's. */
  home?: {
    projectId: string;
    mode: ImproverMode;
    agentIds: string[];
    round?: ImproverRound;
    /** `auto` or a host id: where the user wants it. */
    host?: string;
    movedAt?: number;
    next?: { hostId: string; hostName: string; why: string };
  };
  /** On the host it leaves: `waiting` for its work to be done, `paused` until the other host has
   *  started it, or `returning` what it has to a host that took over. */
  moving?: { hostId: string; hostName: string; state: 'waiting' | 'paused' | 'returning'; error?: string };
  /** When this host got its copy of what belongs to the Improver of another one: it can take over. */
  copyAt?: number;
  /** Posts this host has, and those the user has not seen on any device. */
  posts?: number;
  unseen?: number;
}

/** A post of the Improver. All texts are an agent's. */
export interface ImproverPost {
  id: string;
  at: number;
  kind: 'finding' | 'order' | 'result' | 'question';
  title: string;
  text: string;
  metric?: { value: string; before?: string; label: string };
  /** Without `hostId`: about every host. */
  place?: { hostId?: string; hostName?: string; projectId?: string; projectName?: string };
  /** Markdown. */
  details?: string;
  /** Id of the earlier post it goes on with. */
  follows?: string;
  finding?: string;
  /** A rule for all agents it proposes; `text` is word for word what they get once it is accepted. */
  rule?: { text: string; state: 'proposed' | 'accepted' | 'declined' | 'ended'; decidedAt?: number };
  reaction?: 'more' | 'less';
  reactedAt?: number;
  seenAt?: number;
}

/** What the user asked it for in the feed. */
export interface ImproverOrder {
  id: string;
  at: number;
  text: string;
  /** Id of the post it is about. */
  post?: string;
  /** When it reached the Improver. */
  takenAt?: number;
  answer?: string;
  doneAt?: number;
}

export interface ImproverFeed {
  /** The latest first. */
  posts: ImproverPost[];
  /** How many older ones there are. */
  older: number;
  /** Ids of those that are new in this visit. */
  new: string[];
  /** When the user looked last before that, on any device. */
  since?: number;
  /** Posts that some of `posts` go on with and that are not among them. */
  earlier: { id: string; at: number; title: string }[];
  /** The open ones first. */
  orders: ImproverOrder[];
  moreOrders: number;
  /** From this host's copy of what is on another one. */
  copy?: { hostId: string; hostName: string; at: number };
}

/** Failed calls among all. */
export interface Rate {
  errors: number;
  calls: number;
}

/** From the user's own numbers over `days`: a tool that fails (`before`: until an update of omp, with
 *  the same model), or questions that waited for the user (ms). */
export type ImproverExample = { hosts: string[]; days: number } & (
  | { kind: 'tool'; tool: string; before?: Rate; now: Rate }
  | { kind: 'waits'; answered: number; long: number; median: number; longest: number }
);

/** Where the Improver can run (`improver.hosts`). */
export interface ImproverHosts {
  hosts: { hostId: string; name: string; /** Why it cannot run there. */ unavailable?: string; /** The measured values. */ load?: string }[];
  /** What `auto` comes to now, with the reason in one sentence. */
  automatic?: { hostId: string; hostName: string; why: string };
}

export interface ImproverRound {
  at: number;
  /** Absent while it runs. */
  endedAt?: number;
}

/** API-equivalent dollars of the Improver and of the agents it started. */
export interface ImproverCost {
  own: number;
  agents: number;
  agentCount: number;
}

export interface ImproverCosts {
  /** When it was added up; absent: not yet. */
  at?: number;
  /** It is being added up: ask again. */
  refreshing?: boolean;
  /** Of all agents of all hosts; absent: unknown. */
  today?: number;
  all30?: number;
  /** Estimate for 30 days: coordinators at work on its orders (`own`) and the agents they started then. */
  orders: ImproverCost;
  round?: ImproverRound;
  lastRound?: ImproverCost;
  days30: ImproverCost;
  /** Hosts whose part is missing or may be out of date, with the reason. */
  missing?: string[];
}

export type ForumKind = 'finding' | 'question' | 'claim' | 'notice';

/** Who wrote a Forum post, set by the daemon. */
export interface ForumAuthor {
  /** Absent: the user. The post's time (`at`) is its place in that agent's chat. */
  agentId?: string;
  /** The agent's title when it wrote. */
  title: string;
  projectId?: string;
  projectName?: string;
  role?: 'coordinator';
}

export interface ForumPost {
  id: string;
  author: ForumAuthor;
  at: number;
  /** Markdown. */
  text: string;
  /** Command output, `file:line`, a commit (plain text). */
  evidence?: string;
  refs?: string[];
  mentions?: AgentRef[];
}

/** A thread of a host's Forum. */
export interface ForumThread {
  id: string;
  hostId: string;
  /** Absent: the thread is for the whole host. */
  projectId?: string;
  projectName?: string;
  kind: ForumKind;
  title: string;
  /** Claims: `files:<path>`, `port:<n>`, `service:<name>`, `build:<what>` or `other:<what>`; held by the author until `expiresAt`. */
  covers?: string;
  post: ForumPost;
  /** Only in `forum.get`. */
  replies?: ForumPost[];
  replyCount: number;
  createdAt: number;
  updatedAt: number;
  /** It closes by itself then. */
  expiresAt: number;
  ttlMins: number;
  /** Absent while it is open. */
  closed?: { at: number; why: 'closed' | 'expired' | 'holderGone'; by?: ForumAuthor };
}

/** A thread in a list; `excerpt` is where the query was found. */
export type ForumHit = ForumThread & { excerpt?: string };

/** One thing to do, or to look at first; `copy`: a value the user needs there. */
export interface NeedStep {
  text: string;
  link?: string;
  linkLabel?: string;
  copy?: string;
}

/** A picture or draft in an entry; fetch with `needs.picture`. No name is used twice. */
export interface NeedPicture {
  name: string;
  mime: string;
  caption?: string;
}

/** Something an agent of a host needs from the user beyond its open dialogs. Plain text throughout. */
export interface Need {
  id: string;
  hostId: string;
  /** `decision`: one of `options` or the user's own words, sent to the agent. `todo`: ticked off. */
  kind: 'decision' | 'todo';
  /** The project it is about; `projectHost`: its host, when that is another one. */
  projectId?: string;
  projectHost?: string;
  projectName?: string;
  title: string;
  reason: string;
  options?: string[];
  /** What each of `options` leads to; empty for one that says it itself. */
  effects?: string[];
  /** Index into `options`. */
  recommended?: number;
  link?: string;
  /** What the agent says is there: shown with the address's host. */
  linkLabel?: string;
  steps?: NeedStep[];
  pictures?: NeedPicture[];
  /** How the user sees that it worked, what to do if not, and what happens by itself then. */
  worked?: string;
  otherwise?: string;
  after?: string;
  /** `YYYY-MM-DD`; with a time of day also `dueAt` (Unix ms), of which the user is reminded once, at `remindAt`. */
  due?: string;
  dueAt?: number;
  remindAt?: number;
  remindedAt?: number;
  /** A GitHub pull request, or a card of the project's board: settled, it closes the entry. */
  pr?: string;
  /** GitHub cannot merge `pr` as it is; `to`: who was told to have that resolved. */
  conflict?: { at: number; to?: AgentRef };
  cardId?: string;
  /** Why it cannot wait; absent: it can. */
  urgent?: string;
  /** The user made it an ordinary one. */
  calmed?: boolean;
  /** Its agent reports an urgent entry as solved; it stays until the user closes it. */
  solved?: { at: number; note?: string };
  /** The user's last question about a to-do; `reply`: the entry was changed since. */
  asked?: { at: number; what: 'doIt' | 'how' | 'text'; text?: string; to: AgentRef; reply?: { at: number; note?: string } };
  author: AgentRef;
  snoozedUntil?: number;
  createdAt: number;
  updatedAt: number;
  /** Absent while it is open. */
  closed?: { at: number; why: 'answered' | 'done' | 'agent' | 'merged' | 'prClosed' | 'cardDone' | 'cardGone' | 'agentGone'; answer?: string; note?: string };
}

/** What changing a project's folder did (`projects.setPath`). */
export interface FolderChange {
  project: Project;
  /** The project has a coordinator agent, which continues in the new folder. */
  coordinatorMoved: boolean;
  /** The coordinator's rules file: nothing to do, copied to the new folder, or the new folder
   *  has other rules, which count from now on (both files stay). */
  rules: 'none' | 'copied' | 'kept';
}

/** The project's `.coocoo/coordinator.md`. */
export interface CoordinatorRules {
  path: string;
  text: string;
  exists: boolean;
}

/** Whether a prompt starts a new task in a fresh omp session (`agents.prompt`). */
export type PromptContext = 'keep' | 'auto' | 'fresh';

export interface AgentDetail {
  summary: AgentSummary;
  todos: TodoPhase[];
  queuedSteering: string[];
  queuedFollowUp: string[];
  /** Leading `queuedSteering` entries the running model already got: they cannot be removed. */
  queuedLiveSteered: number;
  requests: UiRequest[];
  contextWindow?: number;
}

export interface ModelInfo {
  provider: string;
  id: string;
  name?: string;
  contextWindow?: number;
  reasoning: boolean;
  /** `text`, `image`…; absent: not known. */
  input?: string[];
}

/** `agents.usage`: one provider's subscription quota on a host (normalized `omp usage --json`). */
export interface ProviderUsage {
  provider: string;
  fetchedAt: number;
  /** Quota per window summed over the accounts, shortest window first. */
  windows: UsageCapacity[];
  accounts: UsageAccount[];
}

export interface UsageCapacity {
  /** `5h`, `7d`, …; windows without a duration use the provider's label (`extra`). */
  window: string;
  durationMs?: number;
  /** Separate pool only some models draw from (Anthropic tier, Codex Spark, Antigravity counter such as `Gemini`). */
  name?: string;
  /** omp's ids of the quota counters this pool covers. */
  pools?: string[];
  /** The requested model draws from this window. */
  gating: boolean;
  accounts: number;
  /** Accounts' worth of quota used (0…accounts). */
  used: number;
  resetsAt?: number;
}

export interface UsageAccount {
  label: string;
  org?: string;
  plan?: string;
  limits: UsageLimit[];
}

export interface UsageLimit {
  id: string;
  label: string;
  window?: string;
  resetsAt?: number;
  unit: string;
  used?: number;
  limit?: number;
  /** 0–1; above 1 means overage. */
  usedFraction?: number;
  status?: 'ok' | 'warning' | 'exhausted' | 'unknown';
}

// ─── omp extension_ui_request payloads (crates/omp-rpc/src/wire.rs) ─────────────────────────

export interface SelectOptionDetail {
  description?: string;
  [key: string]: unknown;
}

export interface SelectUiPayload {
  type: 'extension_ui_request';
  method: 'select';
  id: string;
  title: string;
  options: string[];
  optionDetails?: SelectOptionDetail[];
  timeout?: number;
  /** The select asks for a permission (a tool approval), not an answer (omp ≥ 19.5.1). */
  approval?: boolean;
}

export interface ConfirmUiPayload {
  type: 'extension_ui_request';
  method: 'confirm';
  id: string;
  title: string;
  message: string;
  timeout?: number;
  /** Button texts and a destructive yes, set by the daemon's own confirmations. */
  yesLabel?: string;
  noLabel?: string;
  danger?: boolean;
}

export interface InputUiPayload {
  type: 'extension_ui_request';
  method: 'input';
  id: string;
  title: string;
  placeholder?: string;
  timeout?: number;
}

export interface EditorUiPayload {
  type: 'extension_ui_request';
  method: 'editor';
  id: string;
  title: string;
  prefill?: string;
  promptStyle?: boolean;
}

export interface AskOption {
  label: string;
  description?: string;
  preview?: string;
}

export interface AskQuestion {
  id: string;
  question: string;
  options: AskOption[];
  header?: string;
  multi?: boolean;
  /** Index into `options` of the recommended choice. */
  recommended?: number;
}

export interface AskUiPayload {
  type: 'extension_ui_request';
  method: 'ask';
  id: string;
  questions: AskQuestion[];
  timeout?: number;
}

/** The `ask` tool's HTML `<form>` (omp ≥ 19); answered with `{ data }` by control name. */
export interface FormUiPayload {
  type: 'extension_ui_request';
  method: 'form';
  id: string;
  html: string;
  timeout?: number;
}

/** A file Coocoo wrote a secret into. */
export interface SecretFile {
  /** Absolute path on the agent's host. */
  path: string;
  /** Path relative to the directory it was written in (agent's cwd/worktree or the project), shown in lists. */
  relPath: string;
  format: 'dotenv' | 'raw';
  /** Git branch of that directory when written (worktree branch or the project's branch). */
  branch?: string;
}

/** A project's secret without its value (`secrets.*`, `project.secrets`). */
export interface SecretInfo {
  /** Env var name, `^[A-Z_][A-Z0-9_]*$`. Every agent of the project gets `$NAME`. */
  name: string;
  files: SecretFile[];
  /** The agent that asked for it via coocoo_secret_request; absent = added by the user. */
  addedBy?: AgentRef;
  createdAt: number;
  updatedAt: number;
}

/** Payload of a `UiRequest` with `method: 'secret'` (created by Coocoo, not omp). Never contains a value. */
export interface SecretUiPayload {
  method: 'secret';
  name: string;
  /** Why the agent needs it (agent-written text, show as a quote). */
  description: string;
  projectId: string;
  projectName: string;
  /** PEM/JSON etc.: use a (masked) textarea instead of a password input. */
  multiline?: boolean;
  /** A secret with this name exists already; saving replaces it. */
  replace?: boolean;
  /** Also written to this file in the agent's directory. */
  file?: {
    /** Relative to the agent's directory, as the agent gave it. */
    path: string;
    format: 'dotenv' | 'raw';
    /** Already ignored by git. */
    gitIgnored: boolean;
    /** Not ignored: Coocoo adds it to .git/info/exclude so no commit picks it up. */
    exclude: boolean;
  };
  /** Branch of the agent's directory. */
  branch?: string;
  /** The agent works in its own worktree. */
  worktree?: boolean;
}

export type UiRequestPayload =
  | SelectUiPayload
  | ConfirmUiPayload
  | InputUiPayload
  | EditorUiPayload
  | AskUiPayload
  | FormUiPayload
  | SecretUiPayload;

export interface AskAnswer {
  id: string;
  selectedOptions: string[];
  customInput?: string;
}

/** `agents.respond.response` body (omp reply without `type`/`id`). */
export type UiResponse =
  | { value: string }
  | { confirmed: boolean }
  | { answers: AskAnswer[] }
  | { data: Record<string, string | number | string[] | boolean> }
  | { cancelled: true };

// ─── Browser ──────────────────────────────────────────────────────────────────────────────────

export interface BrowserTab {
  targetId: string;
  url: string;
  title: string;
  active: boolean;
}

export interface BrowserProfileInfo {
  id: string;
  running: boolean;
  pid?: number;
  tabs: BrowserTab[];
  /** Loopback CDP discovery URL handed to omp (`browser.cdpUrl`); empty until first requested. */
  cdpUrl: string;
}

export interface BrowserFrame {
  profile: string;
  targetId: string;
  /** Base64 JPEG. */
  data: string;
  width: number;
  height: number;
  seq: number;
}

export interface BrowserConsoleEntry {
  profile: string;
  targetId: string;
  level: 'log' | 'info' | 'warning' | 'error' | 'debug' | 'exception' | 'network' | string;
  text: string;
  ts: number;
}

export type Modifiers = number; // CDP bitmask: Alt=1, Ctrl=2, Meta=4, Shift=8

export type BrowserInputEvent =
  | {
      type: 'mouse';
      action: 'down' | 'up' | 'move' | 'wheel';
      x: number;
      y: number;
      button?: 'left' | 'middle' | 'right' | 'none';
      clickCount?: number;
      deltaX?: number;
      deltaY?: number;
      modifiers?: Modifiers;
    }
  | { type: 'key'; action: 'down' | 'up'; key: string; code: string; text?: string; keyCode?: number; modifiers?: Modifiers }
  | { type: 'text'; text: string };

export interface InspectResult {
  selector: string;
  tag: string;
  html: string;
  text: string;
  styles: Record<string, string>;
  box: { x: number; y: number; width: number; height: number };
  /** Base64 PNG of the element. */
  screenshot: string;
}

// ─── Methods ──────────────────────────────────────────────────────────────────────────────────

type Empty = Record<string, never>;
type Ok = Record<string, never>;

export type CreateWorktree = boolean | { branch?: string; base?: string };

export type AddHostParams =
  | { kind: 'direct'; url: string; token: string; name?: string }
  | { kind: 'ssh'; target: string; sshPort?: number; remotePort?: number; token?: string; install?: boolean; name?: string };

// ─── Insights (usage statistics and workflows) ────────────────────────────────────────────────

export type Device = 'desktop' | 'phone' | 'browser';

// ─── Web Push ─────────────────────────────────────────────────────────────────────────────────

/** Per-device notification preferences (defaults: everything on). */
export interface PushPrefs {
  /** `ask`/`secret` requests ("Agent needs you"). */
  needsYou: boolean;
  /** Turn finished or failed ("Ready for review" / "Agent failed"). */
  finished: boolean;
  /** Include the agent title in the notification (privacy: names on the lock screen). */
  agentNames: boolean;
  /** No morning message: finished turns are announced at once. */
  atOnce: boolean;
  /** When the morning message comes (`HH:MM`). */
  morningAt: string;
  /** IANA zone of the device; without it the host's. */
  timeZone?: string;
}

/** The morning message for a client that shows notifications itself (`push.poll`). */
export interface MorningMessage {
  title: string;
  body: string;
  hash: string;
  tag: string;
}

/** A device registered for push on this daemon (endpoint and keys stay server-side). */
export interface PushDeviceInfo {
  clientId: string;
  device: string;
  prefs: PushPrefs;
  /** It is not pushed to but shows notifications itself while it runs. */
  itself: boolean;
  createdAt: number;
  lastSeen: number;
}

export interface InsightsQuery {
  /** Unix ms, inclusive. */
  from: number;
  /** Unix ms, exclusive. */
  to: number;
  /** `-new Date().getTimezoneOffset()`: days and the heatmap use it. */
  tzOffset: number;
  project?: string;
  /** Model name as omp records it (`claude-opus-5-5`). */
  model?: string;
  /** Host ids; absent = every host. */
  hosts?: string[];
  /** Compare with the equally long period before `from` (default true). */
  compare?: boolean;
}

export interface InsightHostSource {
  hostId: string;
  name: string;
  /** The host answered. */
  ok: boolean;
  /** Why it could not answer (offline, timeout). */
  error?: string;
  statsDb?: string;
  syncedAt?: number;
  schema?: string;
  /** Why token/cost numbers are missing (no database, unknown schema, sync failed). */
  statsError?: string;
  /** Oldest usage-log entry; older workflow data is reconstructed. */
  logSince?: number;
  logEnabled: boolean;
}

export interface InsightCost {
  total: number;
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
}

export interface InsightTokens {
  input: number;
  output: number;
  cacheRead: number;
  cacheWrite: number;
}

export interface InsightTotals {
  cost: InsightCost;
  tokens: InsightTokens;
  requests: number;
  failed: number;
  aborted: number;
  prompts: number;
  commits: number;
  linesAdded: number;
  linesDeleted: number;
  agents: number;
  subagents: number;
  activeMs: number;
  activeDaySet: number[];
  activeDays: number;
  /** Longest run of consecutive active days in the period. */
  streak: number;
  cardsDone: number;
}

export interface InsightDay {
  /** Days since 1970-01-01 in the query's time zone. */
  index: number;
  /** `YYYY-MM-DD`. */
  date: string;
  /** Unix ms of the local midnight starting the day. */
  start: number;
  models: Record<string, { cost: number; tokens: number; requests: number }>;
  commits: number;
  prompts: number;
  /** Of `prompts`: those a person wrote (absent from older hosts). */
  personPrompts?: number;
  /** Of `personPrompts`: those with a frustration signal. */
  flagged: number;
  /** Prompts through the API (person or program), and the flagged ones among them. */
  apiPrompts?: number;
  apiFlagged?: number;
  cardsDone: number;
  cardsDoneApprox: number;
}

export interface InsightModelRow {
  model: string;
  provider: string;
  requests: number;
  failed: number;
  cost: InsightCost;
  tokens: InsightTokens;
  /** `cacheRead / (input + cacheRead + cacheWrite)`. */
  cacheHit: number;
  /** Mean time to first token, ms. */
  ttft?: number;
  /** Mean output tokens per second of generation. */
  tps?: number;
}

export interface InsightProjectRow {
  hostId: string;
  projectId: string;
  name: string;
  agents: number;
  cost: number;
  commits: number;
  linesAdded: number;
  linesDeleted: number;
  cardsDone: number;
}

export type CommitMatch = 'exact' | 'turn' | 'shared';

export interface InsightCommit {
  sha: string;
  ts: number;
  summary: string;
  linesAdded: number;
  linesDeleted: number;
  match: CommitMatch;
}

export interface InsightAgentRow {
  hostId: string;
  id: string;
  title: string;
  projectId?: string;
  parentId?: string;
  createdAt: number;
  deleted?: boolean;
  archived?: boolean;
  /** Most requests first. */
  models: string[];
  prompts: number;
  requests: number;
  failed: number;
  toolCalls: number;
  activeMs: number;
  cost: InsightCost;
  costBy: { main: number; subagents: number; advisor: number };
  /** Requests per omp agent type (`main`, `subagent`, `advisor`). */
  requestsBy: Record<string, number>;
  subagentSessions: number;
  sessionFiles: string[];
  commits: InsightCommit[];
  linesAdded: number;
  linesDeleted: number;
  cardsDone: number;
  /** Cost per day, aligned with `UsageReport.days`. */
  dayCost: number[];
}

export interface FlaggedPrompts {
  prompts: number;
  flagged: number;
  signals: FrustrationSignals;
  examples: FlaggedPrompt[];
}

export interface FlaggedPrompt {
  ts: number;
  hostId: string;
  agentId?: string;
  text: string;
  signals: string[];
}

export interface FrustrationSignals {
  yelling: number;
  profanity: number;
  anguish: number;
  negation: number;
  repetition: number;
  blame: number;
}

export interface UsageReport {
  query?: InsightsQuery;
  hosts: InsightHostSource[];
  totals: InsightTotals;
  /** The equally long period before `from`. */
  prev?: InsightTotals;
  /** Every day of the period, oldest first. */
  days: InsightDay[];
  models: InsightModelRow[];
  projects: InsightProjectRow[];
  agents: InsightAgentRow[];
  tools: { name: string; calls: number; errors: number }[];
  /** Prompts by local weekday (0 = Monday) × hour (0–23). */
  heatmap: number[][];
  /** Prompts a person wrote in Coocoo; `api`: through the API, by a person or a program. */
  frustration: FlaggedPrompts & { api?: FlaggedPrompts };
  /** Models with requests in the period (ignores the model filter). */
  allModels: string[];
}

/** A concrete example behind a number: an agent (and when), or a card. */
export interface ExampleRef {
  hostId: string;
  agentId?: string;
  projectId?: string;
  cardId?: string;
  label?: string;
  ts: number;
}

export interface WorkflowKpi {
  value: number;
  prev?: number;
  extra?: number;
  n: number;
}

export interface FunnelStage {
  id: string;
  label: string;
  count: number;
  medianToNextMs?: number;
  /** Reached this stage but not the next, newest first. */
  stuck: ExampleRef[];
}

export interface WorkflowShape {
  id: string;
  label: string;
  /** The rule, in words. */
  rule: string;
  agents: number;
  promptsMedian: number;
  turnMedianMs: number;
  costAvg: number;
  commitRate?: number;
  examples: ExampleRef[];
}

export interface WorkflowSequence {
  /** Step ids (`card.refine`, `request.answer`, `ui.leave`…). */
  steps: string[];
  count: number;
  medianMs: number;
  commits: number;
  friction: number;
  phone: number;
  examples: ExampleRef[];
}

export interface WorkflowFeature {
  id: string;
  label: string;
  uses: number;
  days: number;
  lastUsed?: number;
  desktop: number;
  phone: number;
  browser: number;
}

export interface WorkflowFriction {
  id: string;
  label: string;
  count: number;
  prev?: number;
  examples: ExampleRef[];
}

export interface WorkflowReport {
  query?: InsightsQuery;
  hosts: InsightHostSource[];
  logSince?: number;
  events: number;
  reconstructed: number;
  kpis: {
    /** `extra` = from Kanban cards. */
    agentsStarted: WorkflowKpi;
    agentsByAgents: number;
    /** Median; `extra` = p90. */
    promptsPerAgent: WorkflowKpi;
    /** Tool calls per prompt. */
    autonomy: WorkflowKpi;
    /** Median ms; `extra` = p90. */
    needsYouWait: WorkflowKpi;
    /** Share of turns; `extra` = aborts followed by a steer. */
    abortRate: WorkflowKpi;
    /** Share of agents with ≥ 1 commit. */
    agentCommit: WorkflowKpi;
  };
  journey: FunnelStage[];
  kanban: {
    stages: FunnelStage[];
    backMoves: number;
    /** [finished in one run, finished]. */
    refinedOneRun: [number, number];
    unrefinedOneRun: [number, number];
  };
  shapes: WorkflowShape[];
  sequences: WorkflowSequence[];
  features: WorkflowFeature[];
  friction: WorkflowFriction[];
  /** Introductions that came by themselves (absent: none, or an older host). */
  introductions?: { name: string; shown: number; accepted: number; dismissed: number; unknown: number; reopened: number; usedWithin14Days?: boolean }[];
  lastAnalyze?: { hostId: string; projectId: string; agentId: string; at: number; cards: number; accepted: number };
}

export interface InsightEvent {
  ts: number;
  kind: string;
  actor: 'user' | 'agent' | 'daemon';
  device?: Device;
  clientId?: string;
  host?: string;
  agentId?: string;
  projectId?: string;
  cardId?: string;
  ok: boolean;
  ms?: number;
  meta?: Record<string, unknown>;
  reconstructed?: boolean;
}

/** Who started an agent; `api`: a program through an interface. */
export type SwarmStarter = 'user' | 'api' | 'agent' | 'schedule' | 'coordinator';

/** `insights.swarm`: what one host counted for the Swarm view, from its usage log. */
export interface SwarmPart {
  /** The period, by the host's clock. */
  from: number;
  to: number;
  logSince?: number;
  logEnabled: boolean;
  /** The host's agents with activity in the period, also deleted ones. */
  agents: { id: string; projectId?: string; turns: number; api?: number; last?: number; startedBy?: SwarmStarter; parentId?: string }[];
  /** Messages its agents received; no `from`: the user's. */
  messages: { from?: string; to: string; count: number }[];
}

/** A client event for `insights.track` (`kind` starts with `ui.`). */
export interface TrackEvent {
  ts: number;
  kind: string;
  agentId?: string;
  projectId?: string;
  cardId?: string;
  meta?: Record<string, string | number | boolean>;
}

/** How a provider's quota stands on a host (`quota.usage`). */
export interface QuotaUsage {
  provider: string;
  fetchedAt: number;
  /** Windows of time that models in use there draw from, the shortest first. */
  windows: UsageCapacity[];
  /** Agents are held back until then; `reserve`: only what starts by itself. */
  held?: { until: number; reserve?: boolean };
}

export interface InsightsSettings {
  enabled: boolean;
  retentionDays: number;
  logSince?: number;
  /** Size of the log files. */
  bytes: number;
}

/** A pairing link for other devices. */
export interface NetworkLink {
  /** IP address or host name. */
  host: string;
  kind: 'lan' | 'tailscale' | 'other';
  interface?: string;
  /** The asking client reached the daemon through this address. */
  proven: boolean;
  /** `http://host:port/#token=…` */
  url: string;
  /** QR code of `url` (SVG markup). */
  qrSvg?: string;
}

/** `system.network` result: where the daemon listens and how other devices reach it. */
export interface NetworkInfo {
  /** Address the daemon listens on now. */
  bound: string;
  /** `listen` in config.toml. */
  configured: string;
  /** Other devices can connect (not loopback-only). */
  allowNetwork: boolean;
  /** `commandLine`: set with `--listen`; `fallback`: the desktop app runs on a temporary loopback port. */
  overridden?: 'commandLine' | 'fallback';
  /** How the asking connection reached the daemon. */
  connection: 'local' | 'network' | 'fleetLink';
  /** Fleet links of other hosts that reach this daemon over the network. */
  networkLinks: number;
  /** Most likely first; empty while loopback-only. */
  links: NetworkLink[];
}

export interface Methods {
  'system.hello': [{ client?: { id: string; device: Device } } | undefined, { protocol: number; host: HostInfo; hosts: HostInfo[] }];
  'system.ping': [Empty | undefined, Ok];
  'system.subscribe': [{ scope: 'all' | 'local' }, Ok];
  'system.network': [{ allowNetwork?: boolean; force?: boolean } | undefined, NetworkInfo];
  'hosts.list': [Empty | undefined, HostInfo[]];
  'hosts.add': [AddHostParams, HostInfo];
  'hosts.remove': [{ id: string }, Ok];
  'hosts.rename': [{ id: string; name: string }, HostInfo];
  'stats.watch': [{ enabled: boolean }, Ok];
  'stats.get': [Empty | undefined, HostStats];
  'push.state': [Empty | undefined, { vapidPublicKey: string }];
  'push.subscribe': [
    { endpoint: string; keys: { p256dh: string; auth: string }; clientId: string; device?: Device; prefs?: PushPrefs; deviceKey?: string },
    Ok,
  ];
  'push.unsubscribe': [{ endpoint: string }, Ok];
  'push.test': [{ endpoint: string }, Ok];
  'push.setPrefs': [{ clientId: string; prefs: Partial<PushPrefs> }, Ok];
  'push.poll': [{ clientId: string; device?: Device; prefs?: PushPrefs; deviceKey?: string; held?: string[] }, { hold: boolean; message: MorningMessage | null }];
  'push.devices': [Empty | undefined, PushDeviceInfo[]];
  'push.ack': [{ clientId: string; visible: boolean }, Ok];


  'insights.usage': [InsightsQuery, UsageReport];
  'insights.workflows': [InsightsQuery, WorkflowReport];
  /** Content-free usage-log events of every host, oldest first. */
  'insights.events': [InsightsQuery & { limit?: number }, { events: InsightEvent[]; truncated: boolean; hosts: InsightHostSource[] }];
  /** The asked host's own part: the client asks each host and puts the parts together. */
  'insights.swarm': [{ days: number }, SwarmPart];
  'insights.track': [{ clientId: string; device: Device; events: TrackEvent[] }, Ok];
  /** The providers in use on that host that have windows of time. */
  'quota.usage': [Empty | undefined, QuotaUsage[]];
  /** Percent of the short window that is kept for the user; 0: nothing. */
  'refusals.settings': [{ projectId?: string; choice?: RefusalChoice; inherit?: boolean } | undefined, RefusalSettings];
  'quota.settings': [{ reservePercent?: number } | undefined, { reservePercent: number }];
  'insights.settings': [{ enabled?: boolean; retentionDays?: number } | undefined, InsightsSettings];
  'insights.clear': [Empty | undefined, InsightsSettings];
  /** Starts the pattern-analysis agent in `projectId` (on that project's host). */
  'insights.analyze': [{ projectId: string; from: number; to: number; tzOffset: number; focus?: string }, AgentSummary];

  'terminal.list': [Empty | undefined, TerminalInfo[]];
  'terminal.open': [{ cwd: string; cols?: number; rows?: number }, TerminalInfo];
  'terminal.attach': [{ id: string; cols?: number; rows?: number }, { data: string }];
  'terminal.detach': [{ id: string }, Ok];
  /** `report`: the viewer's terminal answering a query of the program (only one viewer's pass). */
  'terminal.input': [{ id: string; data: string; report?: boolean }, Ok];
  'terminal.resize': [{ id: string; cols: number; rows: number }, Ok];
  'terminal.kill': [{ id: string }, Ok];
  'terminal.close': [{ id: string }, Ok];

  'actions.run': [{ projectId: string; actionId: string; cwd: string; cols?: number; rows?: number }, TerminalInfo];

  'projects.list': [Empty | undefined, Project[]];
  'projects.get': [{ id: string }, Project];
  /** `create` makes `path` as a new directory; `cloneUrl` is `git clone`d into it (up to 600 s). */
  'projects.add': [{ path: string; name?: string; create?: boolean; cloneUrl?: string }, Project];
  'projects.update': [{ id: string; name?: string; devUrls?: string[] }, Project];
  /** Older daemons answer `unknown_method`. */
  'projects.setPath': [{ id: string; path: string }, FolderChange];
  'projects.remove': [{ id: string }, Ok];
  'projects.refresh': [{ id: string }, Project];
  'projects.icon': [{ id: string }, { mime: string; data: string }];
  'projects.personaAvatar': [{ id: string }, { mime: string; data: string }];
  'git.diff': [{ cwd: string; base?: string }, DiffResult];
  'git.diffStat': [{ cwd: string; base?: string }, DiffStat];
  'git.log': [{ cwd: string; limit?: number }, CommitInfo[]];
  'git.commit': [{ cwd: string; message: string }, CommitInfo];
  /** `path`: the worktree with the branch, to refuse one of another repository. */
  'git.merge': [{ projectId: string; branch: string; path?: string }, { ok: boolean; output: string }];
  'git.fetch': [{ projectId: string }, { ok: boolean; output: string }];
  'git.fastForward': [{ projectId: string; path: string }, { ok: boolean; output: string }];
  /** Linked worktree whose changes are all in the base: `git reset --keep <base>`, unsets a gone upstream. */
  'git.resetToBase': [{ projectId: string; path: string }, { ok: boolean; output: string }];
  /** `rejected`: non-fast-forward. Never forces; without upstream pushes with `-u`. */
  'git.push': [{ projectId: string; path: string }, { ok: boolean; output: string; rejected: boolean }];
  /** Commits a `git.push` would send, newest first (≤ 200). */
  'git.outgoing': [{ projectId: string; path: string }, CommitInfo[]];
  'git.prCreate': [{ projectId: string; path: string; title: string; body: string; draft?: boolean; base?: string }, PullRequestInfo];
  'git.prStatus': [{ projectId: string; path: string }, PullRequestInfo | null];
  'git.prMerge': [{ projectId: string; path: string; method: MergeMethod; deleteBranch: boolean }, { ok: boolean; output: string }];
  'git.worktreeCreate': [{ projectId: string; branch?: string; base?: string }, WorktreeRef];
  'git.worktreeRemove': [{ projectId: string; path: string; deleteBranch?: boolean }, Ok];
  /** `hidden`: include dot entries. */
  'fs.list': [{ path?: string; hidden?: boolean }, { path: string; parent?: string; entries: FsEntry[] }];
  /** Up to `length` (≤ 4 MiB, the default) bytes from `offset`, base64; `size` = the whole file now. */
  'fs.read': [{ path: string; offset?: number; length?: number }, { data: string; size: number }];
  /** One chunk (≤ 4 MiB decoded) into a partial file; `done` puts it at `path`. `conflict` when it exists without `overwrite`, or a chunk is missing. */
  'fs.upload': [{ path: string; root?: string; offset: number; data: string; done?: boolean; overwrite?: boolean }, { size: number }];
  /** Removes the partial file of an upload that is given up. */
  'fs.uploadCancel': [{ path: string; root?: string }, Ok];

  'agents.list': [{ projectId?: string } | undefined, AgentSummary[]];
  'agents.get': [{ id: string }, AgentDetail];
  'agents.create': [
    {
      projectId?: string;
      cwd?: string;
      title?: string;
      prompt?: string;
      /** What the first prompt will say when it follows with `agents.prompt`: names the agent and its branch. */
      task?: string;
      /** Attached to the first prompt. */
      images?: ImageInput[];
      worktree?: CreateWorktree;
      model?: string;
      thinking?: string;
      parentId?: string;
    },
    AgentSummary,
  ];
  /** `context`: `fresh` starts a new task in a fresh omp session with a handoff note (refused
   *  while the agent is in a turn), `auto` does so once `AgentSummary.freshAfter` has passed,
   *  `keep` (default) goes on in the agent's session. */
  'agents.prompt': [
    { id: string; message: string; mode?: 'auto' | 'steer' | 'aside' | 'followUp'; images?: ImageInput[]; context?: PromptContext; handoff?: 'auto' | 'none' },
    /** `queued`: a follow-up of the turn the agent is in, which it reads once that ends. */
    { queued?: boolean },
  ];
  /** Takes the latest fresh start back (`AgentSummary.freshUndo`): the earlier session continues
   *  and gets the prompt the fresh one started with. */
  'agents.keepContext': [{ id: string }, AgentSummary];
  'agents.abort': [{ id: string }, Ok];
  /** A paused agent goes on now, whatever is known of the limit. */
  'agents.resume': [{ id: string }, AgentSummary];
  /** `removed: false` when the message was delivered meanwhile. */
  'agents.removeQueued': [{ id: string; queue: 'steering' | 'followUp'; message: string }, { removed: boolean }];
  'agents.respond': [{ id: string; requestId: string; response: UiResponse }, Ok];
  'agents.timeline': [{ id: string; before?: number; limit?: number }, TimelinePage];
  'agents.output': [{ id: string }, { status: AgentStatus; text?: string }];
  'agents.markRead': [{ id: string }, Ok];
  'agents.rename': [{ id: string; title: string }, AgentSummary];
  'agents.pin': [{ id: string; pinned: boolean }, AgentSummary];
  'agents.setModel': [{ id: string; model: string }, AgentSummary];
  'agents.setThinking': [{ id: string; level: string }, AgentSummary];
  'agents.models': [Empty | undefined, ModelInfo[]];
  'agents.commands': [{ id: string }, SlashCommand[]];
  'agents.usage': [{ provider: string; model?: string }, ProviderUsage];
  /** Tool items are keyed by their call id (`TimelineImage.toolCall`). */
  'agents.subagentTimeline': [{ id: string; sessionFile: string; live?: boolean }, TimelinePage];
  'agents.image': [{ id: string; name: string }, { mime: string; data: string }];
  /** A new, empty file (or folder) in the agent's `files/` directory, named after `name`: upload an
   *  attachment there with `fs.upload`. Without `folder` in the answer the host knows only files. */
  'agents.attachmentPath': [{ id: string; name: string; folder?: boolean }, { path: string; folder?: boolean }];
  /** Every item with `images`, oldest first; tool items without `args`/`output`/`subagents`. */
  'agents.images': [{ id: string }, TimelineItem[]];
  /** Every tool item that started subagents, oldest first, without `args`/`output`. */
  'agents.subagents': [{ id: string }, TimelineItem[]];
  'boards.get': [{ projectId: string }, Board];
  'boards.cardAdd': [{ projectId: string; title: string; body?: string; column?: CardColumn; top?: boolean; startUrl?: string; doneUrl?: string; images?: ImageUpload[]; topic?: string }, Card];
  'boards.cardUpdate': [{ projectId: string; cardId: string; title?: string; body?: string; column?: CardColumn; index?: number; startUrl?: string; doneUrl?: string; addImages?: ImageUpload[]; removeImages?: string[] }, Card];
  'boards.cardDelete': [{ projectId: string; cardId: string }, Ok];
  /** Starts a new agent that tidies up the inbox (deletes done, superseded and duplicate cards, orders the rest). */
  'boards.triage': [{ projectId: string; model?: string }, AgentSummary];
  /** Without `agentId` a new agent is created for the card (optionally in a worktree). */
  'boards.cardStart': [{ projectId: string; cardId: string; agentId?: string; worktree?: boolean; model?: string }, Card];
  'boards.cardRefine': [{ projectId: string; cardId: string; agentId?: string; worktree?: boolean; model?: string }, Card];
  'boards.attachment': [{ projectId: string; cardId: string; name: string }, { mime: string; data: string }];
  'boards.cardImage': [{ projectId: string; cardId: string; name: string }, { mime: string; data: string }];
  'boards.cardDone': [
    { projectId: string; cardId: string; agentId?: string; commitMessage?: string; note?: string; prTitle?: string; prBody?: string },
    { card: Card; commit?: CommitInfo; commitSkipped?: string; pushed?: boolean; pullRequest?: { number: number; url: string }; gitError?: string },
  ];
  'boards.update': [{ projectId: string; doneAction: DoneAction }, Board];
  /** Retries push (+ PR) for a done card. */
  'boards.cardPublish': [{ projectId: string; cardId: string }, { card: Card; pushed: boolean; pullRequest?: { number: number; url: string }; error?: string }];
  'boards.sourceAdd': [
    { projectId: string; kind: SourceKind; target?: string; name?: string; script?: string; intervalMins?: number; agentId?: string },
    SourceRun,
  ];
  'boards.sourceUpdate': [
    { projectId: string; sourceId: string; name?: string; target?: string; script?: string; intervalMins?: number; agentId?: string },
    SourceRun,
  ];
  'boards.sourceRemove': [{ projectId: string; sourceId: string }, Board];
  'boards.sourceRefresh': [{ projectId: string; sourceId: string }, SourceRun];
  /** Without `projectId` all schedules of the host, oldest first. */
  'schedules.list': [{ projectId?: string }, Schedule[]];
  /** Exactly one of `cron`/`at`; `at` must lie in the future; `timezone` defaults to the host's zone. */
  'schedules.add': [
    { projectId: string; name: string; prompt: string; cron?: string; at?: number; timezone?: string; agentId?: string; freshContext?: boolean; worktree?: boolean; model?: string; enabled?: boolean },
    Schedule,
  ];
  /** Giving `cron` drops `at` and vice versa; `agentId: ""` = new agent per run, `model: ""` = default. */
  'schedules.update': [
    { projectId: string; scheduleId: string; name?: string; prompt?: string; cron?: string; at?: number; timezone?: string; agentId?: string; freshContext?: boolean; worktree?: boolean; model?: string; enabled?: boolean },
    Schedule,
  ];
  'schedules.remove': [{ projectId: string; scheduleId: string }, Ok];
  /** Runs it now (also when disabled); `nextRunAt` stays. */
  'schedules.run': [{ projectId: string; scheduleId: string }, Schedule];
  /** Next run times (Unix ms) of a cron expression; `invalid_params` with the parse error. */
  'schedules.preview': [{ cron: string; timezone?: string; count?: number }, { next: number[] }];
  /** Without `projectId` all coordinators of the host. */
  'coordinators.list': [{ projectId?: string }, Coordinator[]];
  /** The first call for a project (or `enabled: true` after off) creates/reactivates the
   *  coordinator agent; `model`/`thinking` are applied to that agent. */
  'coordinators.set': [
    { projectId: string; enabled?: boolean; time?: string; timezone?: string; model?: string; thinking?: string; maxAgents?: number },
    Coordinator,
  ];
  /** Starts a round now. */
  'coordinators.run': [{ projectId: string }, Coordinator];
  'coordinators.rules': [{ projectId: string }, CoordinatorRules];
  'coordinators.rulesSave': [{ projectId: string; text: string }, CoordinatorRules];
  /** The Fleet Coordinator this host follows. */
  'fleet.get': [Empty | undefined, FleetState];
  /** The user makes the project's coordinator the Fleet Coordinator or takes that away;
   *  `conflict` while another one has the role. */
  'fleet.set': [{ projectId: string; enabled: boolean }, FleetState];
  /** This host stops following a Fleet Coordinator of another host (one that is gone). */
  'fleet.release': [Empty | undefined, FleetState];
  /** The Improver this host follows, and its settings on its own host. */
  'feed.list': [{ limit?: number } | undefined, FeedPage];
  'feed.image': [{ id: string; name: string }, { mime: string; data: string }];
  /** Goes to `FeedPage.to`. Sent twice with one `key`, it is one comment. */
  'feed.comment': [{ id: string; text: string; key?: string }, FeedEntry];
  'feed.move': [{ id: string; projectId: string }, FeedEntry];
  'feed.seen': [{ ids: string[] }, Empty];
  'feed.check': [Empty | undefined, Empty];
  'feed.projects': [Empty | undefined, FeedProject[]];
  'feed.setRule': [{ projectId: string; rule: FeedRule }, FeedProject];
  /** Looks first when nobody did for a while. */
  'pages.list': [Empty | undefined, RunningPage[]];
  'pages.image': [{ id: string }, { mime: string; data: string }];
  /** The user still needs it: no question about it for a week. */
  'pages.keep': [{ id: string }, Empty];
  'improver.get': [Empty | undefined, ImproverState];
  /** The user switches the Improver on or off or changes it; what is left out stays.
   *  `conflict` while another host has one. `host`: `auto` or a host id, where it moves once its
   *  work is done. */
  'improver.set': [
    { enabled?: boolean; mode?: ImproverMode; times?: string[]; timezone?: string; model?: string; thinking?: string; host?: string },
    ImproverState,
  ];
  'improver.hosts': [{ model?: string } | undefined, ImproverHosts];
  /** This host has it go on, from its copy; refused while its present host can be reached. */
  'improver.take': [Empty | undefined, ImproverState];
  'improver.release': [Empty | undefined, ImproverState];
  /** An example from the numbers of all hosts, counted once when first asked (`pending`). */
  'improver.example': [Empty | undefined, { example?: ImproverExample; pending?: true }];
  /** Introductions by name. `wait`: ask again, a linked host may still come. */
  'intro.due': [{ name: string }, { due: boolean; wait?: true }];
  /** The first of `names` that is due, and the project it is about. */
  'intro.next': [{ names: string[] }, { name?: string; about?: { hostId: string; projectId: string }; wait?: true }];
  /** Whether none comes by itself, on all linked hosts; `off` changes it. */
  'intro.settings': [{ off?: boolean } | undefined, { off: boolean }];
  /** This client shows it now, unless it or another one was shown meanwhile (`first`). */
  'intro.show': [{ name: string }, { first: boolean }];
  /** What is known, at once; `today` is the caller's last midnight. */
  'improver.costs': [{ today?: number } | undefined, ImproverCosts];
  /** What the user reads: the latest `limit` posts (20), and back to the post `until`. */
  'improver.feed': [{ limit?: number; until?: string } | undefined, ImproverFeed];
  /** The user looks at the feed and sees these posts. */
  'improver.seen': [{ ids: string[] }, Empty];
  'improver.react': [{ postId: string; reaction: 'more' | 'less' | null }, ImproverPost];
  /** Accepts the rule of a post, or declines or ends it; without `postId` the one in force. */
  'improver.rule': [{ postId?: string; accept: boolean }, ImproverPost];
  'improver.orderAdd': [{ text: string; postId?: string }, ImproverOrder];
  'improver.orders': [{ offset?: number; limit?: number }, { orders: ImproverOrder[]; more: number }];
  /** Open entries and those closed since `closedSince`. `later`: until when dialogs (`request:<id>`)
   *  and stopped agents (`agent:<id>`) are put off. `asks`: the host knows `needs.ask`. */
  'needs.list': [{ closedSince?: number }, { needs: Need[]; later: Record<string, number>; asks?: boolean }];
  /** The first answer counts; it goes to the agent, or its project's coordinator. */
  'needs.answer': [{ id: string; answer: string }, Need];
  /** A question about a to-do, to the agent or its project's coordinator; `text` with `what: 'text'`. */
  'needs.ask': [{ id: string; what: 'doIt' | 'how' | 'text'; text?: string }, Need];
  'needs.picture': [{ id: string; name: string }, { mime: string; data: string }];
  /** Ticks a to-do off, or puts a decision away without an answer. */
  'needs.close': [{ id: string }, Need];
  'needs.reopen': [{ id: string }, Need];
  /** By the user: `urgent: ''` makes it an ordinary one; without a field it is still relevant. */
  'needs.update': [{ id: string; urgent?: '' }, Need];
  /** One of the ids; without `until` it is back at once. An entry is back in time for its `due`. */
  'needs.snooze': [{ id?: string; requestId?: string; agentId?: string; until?: number }, Ok];
  /** Looks the pull requests of open entries up now (at most once a minute). */
  'needs.check': [Empty, Ok];
  /** Threads, latest first (with `query`: best match first). `scope`: `all` (default for the user),
   *  `host` or a project id, whose host-wide threads `hostWide: false` leaves out. `state` is
   *  `open` by default, with a `query` `all`. `partial`: no thread has every word. */
  'forum.list': [
    { scope?: string; hostWide?: boolean; kind?: ForumKind; state?: 'open' | 'closed' | 'all'; query?: string; offset?: number; limit?: number },
    { threads: ForumHit[]; total: number; partial: boolean },
  ];
  /** The thread with a page of its replies from `offset` on; `more` follow. */
  'forum.get': [{ threadId: string; offset?: number }, { thread: ForumThread; more: number }];
  /** Without `projectId` for the whole host. The agents a user's post mentions are woken. */
  'forum.post': [
    { projectId?: string; kind: Exclude<ForumKind, 'claim'>; title: string; text: string; evidence?: string; refs?: string[]; mentions?: string[]; minutes?: number },
    ForumThread,
  ];
  /** `conflict` while somebody else holds it; claiming one's own again renews it. */
  'forum.claim': [{ projectId?: string; covers: string; title?: string; text: string; refs?: string[]; minutes?: number }, ForumThread & { renewed: boolean }];
  'forum.reply': [{ threadId: string; text: string; evidence?: string; refs?: string[]; mentions?: string[] }, ForumThread];
  /** Releases a claim. */
  'forum.close': [{ threadId: string }, ForumThread];
  'forum.delete': [{ threadId: string }, Ok];
  /** Whether a project's agents use the Forum; with `enabled` it is switched. */
  'forum.settings': [{ projectId: string; enabled?: boolean }, { enabled: boolean }];
  /** Sorted by name; values are never returned. */
  'secrets.list': [{ projectId: string }, SecretInfo[]];
  /** Create or replace; replacing rewrites every listed file; `file` (relative to the project) is written too. */
  'secrets.set': [{ projectId: string; name: string; value: string; file?: { path: string; format: 'dotenv' | 'raw' } }, SecretInfo];
  /** Removes it from the store and the `NAME=` line / raw file Coocoo wrote. */
  'secrets.remove': [{ projectId: string; name: string }, Ok];
  /** Answers a `secret` UiRequest of agent `id`; decline with `agents.respond` `{ cancelled: true }`. */
  'secrets.provide': [{ id: string; requestId: string; value: string }, Ok];
  'agents.hibernate': [{ id: string }, AgentSummary];
  'agents.archive': [{ id: string }, AgentSummary];
  'agents.delete': [{ id: string; removeWorktree?: boolean; deleteBranch?: boolean }, Ok];

  'browser.profiles': [Empty | undefined, BrowserProfileInfo[]];
  'browser.start': [{ profile: string }, BrowserProfileInfo];
  'browser.stop': [{ profile: string }, BrowserProfileInfo];
  'browser.open': [{ profile: string; url: string }, BrowserTab];
  'browser.navigate': [{ profile: string; targetId: string; url?: string; action?: 'back' | 'forward' | 'reload' }, Ok];
  'browser.activate': [{ profile: string; targetId: string }, Ok];
  'browser.closeTab': [{ profile: string; targetId: string }, Ok];
  'browser.watch': [{ profile: string; targetId: string; maxWidth?: number; maxHeight?: number; quality?: number }, Ok];
  'browser.unwatch': [{ profile: string; targetId: string }, Ok];
  'browser.resize': [{ profile: string; targetId: string; width: number; height: number }, Ok];
  'browser.input': [{ profile: string; targetId: string; event: BrowserInputEvent }, Ok];
  'browser.console': [{ profile: string; targetId: string }, BrowserConsoleEntry[]];
  'browser.screenshot': [{ profile: string; targetId: string }, { data: string }];
  'browser.inspect': [{ profile: string; targetId: string; x: number; y: number }, InspectResult];
  'browser.highlight': [{ profile: string; targetId: string; x?: number; y?: number }, Ok];
  'browser.cdpEndpoint': [{ profile: string }, { url: string }];
}

export type Method = keyof Methods;
export type ParamsOf<M extends Method> = Methods[M][0];
export type ResultOf<M extends Method> = Methods[M][1];

// ─── Events ───────────────────────────────────────────────────────────────────────────────────

export interface Events {
  'host.updated': HostInfo;
  'host.removed': { id: string };
  'host.stats': HostStats;
  'project.updated': Project;
  'project.removed': { id: string };
  'agent.updated': AgentSummary;
  'agent.removed': { id: string };
  'agent.timeline': TimelineEvent;
  'agent.delta': TimelineDelta;
  'agent.request': UiRequest;
  'agent.requestResolved': { agentId: string; requestId: string };
  'project.board': { projectId: string; board: Board };
  'project.schedules': { projectId: string; schedules: Schedule[] };
  'project.coordinator': Coordinator;
  'fleet.updated': FleetState;
  'feed.changed': { unseen: number; replies?: number };
  'pages.changed': Empty;
  'improver.updated': ImproverState;
  'improver.post': ImproverPost;
  'improver.order': ImproverOrder;
  /** A provider's limit pauses these agents (titles) until then, or (`over`) they go on; `low`: little is left of a window of days. */
  'quota.updated': QuotaEvent;
  /** What the host knows about limits changed. */
  'quota.changed': Empty;
  /** `alert`: it just became urgent. `later`: all of it, when it changed. */
  'needs.updated': { need?: Need; alert?: boolean; remind?: boolean; later?: Record<string, number> };
  /** Without its replies. */
  'forum.thread': ForumThread;
  'forum.removed': { id: string };
  'forum.settings': { projectId: string; enabled: boolean };
  'project.secrets': { projectId: string; secrets: SecretInfo[] };
  'agent.commands': { agentId: string; commands: SlashCommand[] };
  'browser.updated': BrowserProfileInfo;
  'browser.frame': BrowserFrame;
  'browser.console': BrowserConsoleEntry;
  'terminal.output': { id: string; data: string };
  'terminal.exit': { id: string; code?: number | null };
  'terminal.updated': TerminalInfo;
  'terminal.removed': { id: string };
  'system.resync': Empty;
}

export type EventName = keyof Events;

export const PROTOCOL_VERSION = 1;
