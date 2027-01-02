# Architecture

```
            ┌──────────── desktop (Tauri 2) ────────────┐        ┌──── server (headless) ────┐
 phone/web ─┤  system webview  ◀─ws─▶  coocoo-core       │◀─ws──▶│  coocoo serve             │
   (any     │  (ui/, Svelte 5)        (in-process daemon)│ direct │  (same daemon, no GUI)    │
  browser)  │                          │   │   │         │ or SSH │   │    │    │             │
            └──────────────────────────┼───┼───┼─────────┘ tunnel └───┼────┼────┼─────────────┘
                                       ▼   ▼   ▼                      ▼    ▼    ▼
                           omp --mode rpc-ui Chromium  git          omp   Chromium  git
                           (per agent)     (per project, CDP)
```

- **One daemon per machine** (`crates/coocoo-core`). The desktop app embeds it; servers run the
  `coocoo` binary. Every daemon serves the same WebSocket protocol (`docs/PROTOCOL.md`) and the
  same web UI, so a phone can open any daemon in a browser.
- **Home daemon + peer links.** A client connects to one daemon. That daemon keeps a link to
  each peer (direct `ws://` over LAN/Tailscale/WireGuard, or an `ssh -L` tunnel it spawns and
  supervises) and forwards requests carrying a `host` field. Events carry their origin host id
  and are relayed unchanged; peer links subscribe to local-origin events only, so there are no
  relay loops. Screencast frames are routed only to the client connections watching that tab.
- **Subsystems never depend on each other.** `coocoo-workspace` (projects, git, worktrees, fs,
  host stats, terminals), `coocoo-agents` (omp), and `coocoo-browser` (Chromium/CDP) depend only on
  `coocoo-proto`. Cross-cutting calls (an agent creating a worktree, an agent spawning another
  agent on a different host) go through the `Orchestrator` trait, which is the same routed call
  path a client uses.
- **Usage log and insights.** `crates/coocoo-insights` (used only by `coocoo-core`) records a
  content-free event log per host and answers the Stats/Workflows queries. Actions are recorded at
  the one routing point (`App::call`) by the host that executes them, with the actor carried along
  (`Origin`: a client's user and device, an agent's host tool, or forwarded by a peer link); the
  agents subsystem reports domain events (turns, dialogs, card moves, crashes) through the narrow
  `InsightsSink` trait in `coocoo-proto`, and they inherit the actor of the request that caused
  them via a task-local. Queries fan out to every online host and are merged once on the home
  daemon, so the UI and the `coocoo_insights` agent tool see the same numbers.
- **Web Push.** `crates/coocoo-core/src/push.rs` subscribes a device on the daemon it talks to
  (`push.*`, `docs/PROTOCOL.md`) and pushes that daemon's own agent events (`agent.request`,
  unread `agent.updated`) — encrypted (RFC 8188) and VAPID-authorized — over rustls with
  webpki roots; no OpenSSL: `vendor/ece` drops ece's openssl default backend, and
  `crates/coocoo-core/src/ece_backend.rs` installs a pure-Rust `Cryptographer` (p256,
  aes-gcm, hkdf, sha2). Payloads carry only the notification title, agent title (per the
  device's privacy preference) and deep link — never transcript text. Keys and subscriptions
  live in `<data_dir>/push/` (`vapid.key` 0600, `subscriptions.json` atomic). The UI registers
  `/sw.js` (root scope, so pushes arrive while the app is closed; iOS needs the Home Screen
  install) and acks visibility (`push.ack`) so a visible tab suppresses pushes.
  Finished turns wait for the device's morning message (`push/morning.rs`), which the daemon that
  holds them back puts together from its own and the linked hosts' `push.open` and sends itself.

## omp integration (the only harness)

Each agent is one `omp --mode rpc-ui` process (the RPC protocol with omp's tool dialogs enabled)
driven by the official Rust client (vendored in `crates/omp-rpc`):

- **Browser:** a per-agent `--config` overlay sets `browser.cdpUrl` to the project's loopback
  CDP discovery root (`browser.cdpEndpoint`, a dedicated `http://127.0.0.1:<port>` per profile,
  since puppeteer drops any path from `cdpUrl`). omp keeps its full browser tool (aria snapshots with
  delta refs, screenshots with change detection, console, network, emulation…) and drives the
  daemon-owned Chromium for that project — the same tabs every client live-views and can take
  over.
- **Orchestration:** host tools (`coocoo_spawn`, `coocoo_send`, `coocoo_wait`, `coocoo_agents`,
  `coocoo_projects`, `coocoo_hosts`, `coocoo_output`) are registered over RPC — no MCP server, no
  extra process — and route through the Orchestrator, so an agent on a laptop can start and
  supervise agents on any server in the fleet. `coocoo_schedules`, `coocoo_schedule_save` and
  `coocoo_schedule_delete` let an agent schedule runs in its project (`schedules.*`).
- **Fleet Coordinator:** one project coordinator may lead all others (`coocoo-agents/src/fleet.rs`).
  Its rights are checked by the daemon that owns the target against that daemon's own record, from
  the origin the forwarding daemon attaches, not from what the agent says. Reports and passed-on
  requests cross hosts through a mailbox on the working agent's host that the owner's daemon
  fetches and acknowledges (`mailbox.rs`), since links go one way. What linked hosts trust each other
  with is described in `PROTOCOL.md` (“Trust between linked hosts”).
- **Attention:** omp `ask` (an HTML form since omp 19)/`confirm`/`select`/`input` dialogs become `UiRequest`s, surfaced in the
  overview's needs-you queue and answerable from any client.
- **Secrets:** `coocoo_secret_request` opens a `secret` `UiRequest`; the value goes from the client
  to the daemon of the agent's host only (`secrets.provide`), never through omp. It is stored per
  project (`<data_dir>/secrets/`, 0600) and given to every process of the project as an env var
  (optionally also written into a `.env`/raw file in the agent's directory, kept out of git via
  `.git/info/exclude`), with omp's secret obfuscation on, so the model sees placeholders and
  commands still run with the value. omp collects secrets only at session start, so the agent is
  restarted (hibernate + resume + "continue" prompt) once its turn ends. omp masks only what goes
  to the provider, so Coocoo redacts the values (`••••NAME`) from every timeline item, delta,
  dialog and output before storing or sending them. Not a sandbox: the agent runs as the same
  user and could read the store; a deliberately re-encoded value (base64, hex, substrings) or one
  under 8 characters reaches the model unmasked.
- **Lifecycle:** status follows `prompt_result`/`session_settled`, not just `agent_end`. Idle
  agents hibernate (process exits, session kept) and resume with `--resume <sessionFile>` on the
  next prompt. A crashing omp process only marks its own agent as errored.
- **Fresh context:** a chat is not tied to one omp session. For a new task (`agents.prompt` with
  `context: "fresh"`; the composer offers it once the context is large) the daemon stops the
  process, sets the session aside and starts a new one with a handoff note it builds itself from
  the timeline (earlier tasks with the last answers), the open todos and the uncommitted changes:
  no model call, since on a large context with a cold prompt cache that call is the expensive
  request the fresh session avoids. Agent, timeline, title and directory stay; the earlier
  session stays on disk for lookups and for the way back (`agents.keepContext`). Details in
  `PROTOCOL.md` (“Fresh context”).
- **Restarts:** SIGTERM/Ctrl+C to `coocoo serve` (a redeploy, e.g. from an agent working on
  Coocoo itself) first drains: agents in a turn are steered to pause and end their turn, new
  prompts and agents are refused, and the daemon waits until those turns ended (at most
  `agents.restartGraceSecs`, default 60 s; agents waiting for a user answer are not waited for; a
  second signal stops at once). Agents that paused or were cut off are marked in `meta.json`, and
  the next start prompts them that the restart is done so they continue. Under systemd this needs
  `KillMode=mixed` (the unit Coocoo installs over SSH sets it); with the default, systemd sends
  SIGTERM to the omp processes too. The desktop app's Quit stops without draining.
- **Daemon crashes:** a SIGKILLed daemon (e.g. systemd-oomd, see `OOM-KILLS.md`) takes its omp
  processes along without draining. On the next start, an agent whose `meta.json` still says
  `running`/`waiting`/`starting` comes back as `error` with a timeline note instead of
  `hibernated`, so it does not look finished; it is not resumed automatically (that could
  re-run the workload that caused the kill). Items the dead process left streaming (text, tool
  calls, async subagents) are persisted as finished, so a resumed session does not show them
  running.
- **Workload cgroups (Linux, systemd):** when the unit delegates its cgroup (`Delegate=yes`; the
  unit Coocoo installs over SSH sets it), the daemon moves itself into `<unit>/daemon` at start,
  marked `user.oomd_omit` so systemd-oomd skips it, and starts every omp process
  (`agent-<id>`), terminal (`terminal-<id>`) and Chromium (`browser-<profile>`) in its own leaf
  (`coocoo_proto::cgroup`). Under memory pressure oomd then kills the workload that eats the
  memory, and its agent shows as crashed, instead of the daemon with every agent. The leaves stay
  inside the unit, so stopping the unit still stops everything. `git`, `gh` and board commands
  stay with the daemon. Without delegation (no systemd, macOS, the desktop app) all processes
  share the daemon's cgroup as before.
- **Overloaded machine:** agents may load every CPU many times over; the daemon needs little time,
  but at once. It is raised, agents are not lowered: a lower priority is inherited by everything an
  agent starts, services too, and cannot be taken back without rights.
  - macOS: the daemon's threads run at quality of service "user initiated" (`coocoo_core::runtime`),
    which child processes do not inherit. The desktop app opts out of App Nap while it holds the
    daemon (`src-tauri/src/awake.rs`): with its window hidden, macOS gave the whole process the
    lowest priority, and beside busy agents every wake-up of a thread then took over a second.
  - Linux with a delegated cgroup: the daemon's leaf has ten times the CPU weight of a workload's,
    and the workloads share evenly among each other.
  - git: what Coocoo looks up by itself (`git::read`) runs with a few processes at a time and at a
    lower priority; refreshes of a project asked for meanwhile become one; how a branch stands to its
    base is asked once per pair of commits. Processes are started on threads that may block, never on
    those that answer requests.
  - The UI shows each host's answers as they come and keeps asking a host that gave none. When a
    request takes long it asks for a sign of life (`system.ping`); if that is late too, a bar says so.
    It blames a host only when that is busy, with its load and the busiest programs, else the
    connection. Pictures come over HTTP beside the WebSocket (`GET /api/picture`), so that they hold
    up nothing, small and only what is about to be seen (`ui/src/lib/files.svelte.ts`).

## Resource discipline

| Concern | Approach |
|---|---|
| Desktop shell | Tauri 2 + system webview; the daemon runs in the same process |
| Idle cost | Little happens while nobody watches: live stats sample only during `stats.watch`, git refresh is driven by a `.git` watcher, turn ends and opening the git popover (working trees are not watched, so uncommitted edits show up only then; the project actions and persona reload by a name-filtered watch on the project directory and `.coocoo/`), Chromium starts on first use and stops when idle; the scheduler sleeps until the next scheduled run (re-reading the wall clock at least once a minute) and has no timer without an enabled schedule. Slow timers stay: pull requests of open entries in “Needs you” and waiting Feed entries every 15 min, due importers every minute, the load history every 5 min, reminders and the morning message every 15–20 s |
| Agents | omp processes hibernate after inactivity; timelines live on disk (JSONL), memory holds summaries |
| Event fan-out | Each event is serialized once into `Arc<str>` and shared by all connections; bounded queues; slow clients get `system.resync` instead of unbounded buffers |
| Browser | One Chromium per project, headless; screencast only while a client watches, fps-capped, JPEG passed through without re-encoding; lossy queue for frames |
| git | `git` CLI with `GIT_OPTIONAL_LOCKS=0`; no libgit2; diffs size-capped. GitHub pull requests through the `gh` CLI; their status is network, so it is looked up only after a push/PR action or fetch and when a client opens the git popover (cached, ≥ 60 s apart), never on watcher refreshes |
| UI | Svelte 5, no UI framework, lazy-loaded heavy views (Stats, Workflows), tail-rendered transcripts; charts are hand-built SVG |
| Usage log | Append-only JSONL per UTC month, buffered and written ≤ 2 s after the first event of a batch (no timer while nothing happens); clients batch their events (10 s, on hide). omp's `stats.db` is synced (`omp stats --summary`) only when a query asks, at most once a minute, and read-only; nothing polls |
