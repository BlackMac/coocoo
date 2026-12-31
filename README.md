<p align="center"><img src="src-tauri/icons/icon.svg" width="72" height="72" alt="Coocoo"></p>

<h1 align="center">Coocoo</h1>

<p align="center">An agentic development environment that stays out of your RAM.<br>
Many <a href="https://github.com/can1357/oh-my-pi">omp</a> agents, many machines, one calm overview.<br>
<a href="https://coocoo.dev">coocoo.dev</a></p>

<p align="center"><img src="docs/screenshots/overview-dark.png" alt="Coocoo overview" width="100%"></p>

Coocoo runs coding agents in parallel, each in its own git worktree if you want, on your laptop
and on any number of servers. You watch and steer all of them from a single overview: who needs
you, who is working, what is ready for review, and what each machine is spending in CPU and memory.
It is in the same category as Paseo, Superset, Conductor and Orca, built around different priorities.

| Priority | How Coocoo does it |
|---|---|
| **Project overview** | One overview across every host: *Needs you* (below), agents grouped by state with diff stat, todo progress, context use and cost, live per-host CPU/RAM broken down into Coocoo, omp and Chromium, and a projects grid with git state. Every agent shows the git state of its directory (branch, ahead/behind its upstream or base branch, uncommitted files, conflicts, a merge or rebase in progress, other agents in the same checkout), and a bar above the composer flags a checkout behind its upstream before the next prompt, with fetch, fast-forward and “ask the agent to update”. From the same git chip you push the branch (a confirmation listing the outgoing commits in a shared checkout), open a GitHub pull request (a prefilled form, or let the agent write it), follow its checks and review, and merge it, through `gh`; nothing is polled, the status refreshes when you look. While the agent is answering, these actions wait (only fetch stays available), so nothing moves the branch under a running turn. |
| **Needs you: one list** | Everything that waits for you, on every host, in one place at the top of the overview: questions and approvals of agents, decisions they can go on without for now (with the answer they recommend preselected), things only you can do, and agents that stopped. At most three are shown at once in a fixed order (due, an agent waits, the oldest first), the rest behind them; *Later* puts one off, usually until the next morning. An entry takes you by the hand: numbered steps with links and values to copy, pictures, what each answer leads to, how you see that it worked and what happens then; its card on the board opens right there. With *Do it for me*, *How?* or your own words you ask the agent back, and its answer improves the entry. What is due at a time of day comes with one notification ahead of it, and *Later* says when it is back, never after it is due. Your answer goes back to the agent that asked, exactly once, also if it sleeps or Coocoo restarts in between; questions stay open over a restart. A coordinator adds its project's entries itself, also while it works for the Fleet Coordinator, which learns of them from the report. An entry goes away by itself when its pull request is merged or its card is done, and *Done today* shows what became of each. Something urgent stands above it all and is pushed to your phone at once; you can make it an ordinary entry with one tap. |
| **Usable while agents work hard** | Chats open and messages go out also when builds and renderings load every CPU many times over: Coocoo gets its little time first, without slowing down what agents start. When a host answers late, a bar says so and names what keeps it busy; the other hosts stay on the screen. |
| **One message in the morning** | Your phone, the desktop app and an open tab only speak up at once when somebody's work stands still, on this or a linked host: something urgent, an agent that waits for you, one that failed. Finished turns, decisions, to-dos and what is due come in one message a day over all linked hosts, at the time you set (8:00 at first), and it says when a host is missing. No message when nothing is open. *Everything at once* in the settings brings a notification for every finished turn back. |
| **Low resource use** | A Rust daemon (5.4 MB binary with the web UI embedded, ~7 MB RSS and no measurable CPU when idle) instead of Node and Electron. A Tauri 2 shell on the system webview. Nothing polls while nobody is watching, idle agents hibernate, Chromium starts on first use and stops when idle, and the UI's initial bundle is 91 KB gzipped. |
| **Multiple devices** | The same daemon runs on desktops and headless servers. A client connects to one daemon, which links to peers directly (LAN, Tailscale, WireGuard) or through an SSH tunnel it starts and supervises itself. It can install itself on the server over SSH. Requests are routed per host and events are relayed, so one window, or one phone browser, shows the whole fleet. |
| **omp only** | No lowest common denominator across harnesses. Coocoo uses omp's RPC protocol directly through the official Rust client: structured `ask` dialogs, todos, live subagents (the side panel's *Subagents* tab lists every subagent an agent started with what it is doing right now, and shows each one's transcript as it grows; above them the Coocoo agents it started itself or handed work to, such as a coordinator's workers, with live status, current task, model and branch, each a click away from its own chat), `session_settled`-accurate status, session resume, and orchestration host tools (spawn, message and wait for agents on any host) injected without MCP. While an agent waits, its chat and header say why, in its own words, and for how long (“Waiting: test run, then the merge 2:14”; an agent cannot wait without giving a reason), and below what for: the commands, services, subagents or agents by name, with their last sign of life where omp reports one. The agent writes a one- or two-sentence summary of its current task, which stays pinned above the chat with the plan's progress and a jump back to the request. The composer shows the model provider's subscription quota the way that provider meters it (5-hour and weekly windows, extra usage, several accounts), read from `omp usage`. Drop, paste or pick any file into the composer: images go to the model inline, documents (PDF, Markdown, Office files, archives…) are uploaded to the agent's host next to its session, and the message tells the agent where they are. |
| **Browser use** | Each project gets a Chromium owned by the daemon on the host where the code runs. omp's own browser tool attaches to it, and every client watches the same tab through a screencast and can take over with mouse and keyboard. That includes a phone, and a headless server. Design mode turns a clicked element into prompt context (screenshot, selector, computed styles, HTML). Every screenshot an agent or one of its subagents takes and every image they look at opens in the side panel's *Images* tab as it comes in (unless you are typing in that panel or watching the *Subagents* tab), next to the design mocks of its refinements, its card's images and the images you sent it. |
| **Kanban per project** | Queue work on a project's board and hand a card to one of its agents or to a new one (optionally in its own worktree); the agent's top card sits above its composer for one-tap starts. Or ask for a refinement first: the agent researches what it can, asks you the rest in the chat and attaches a plan with UI mocks (images, HTML that loads no content from the network) to the card, which the agent implementing it then follows. Cards show the agent working on them, and the agent finishes them itself (`kanban_done`), which commits the change when the project uses git and, if the board says so, pushes it and opens a pull request. Importers fill an inbox column you pick from, on a schedule (every 15 min, hourly, every 6 h, daily): RSS/Atom feeds, any command (`gh issue list …`), or small scripts an agent writes for you (“put every new release from X's changelog in the inbox”), which run sandboxed with Landlock on Linux and which the agent can change or delete later. Recurring cards (the latest release, a weekly report) carry a topic and replace their predecessor instead of piling up, and *Tidy up* hands an overgrown inbox to an agent that deletes what is done, superseded or duplicated and orders the rest by value. |
| **Titles that say something** | An agent you start without a title is called after your first message only until it begins: with the summary it writes then anyway it gives itself a short title in your language, without an extra turn. That happens once, so you find it again under the name you know; what it works on now is pinned above its chat. A title you, a card, a schedule or another agent gave stays. Click the title in the chat to change it. |
| **Fresh context per task** | A chat does not have to be one session that grows forever. A long session re-reads its whole context on every request, although a new task rarely needs the earlier conversation. Once an agent's context is large, the composer offers *Fresh start* for the next message (preselected after an hour without activity, when the provider's cache is cold anyway): the same chat, title and directory go on in a new omp session that starts with a short handoff note Coocoo builds itself (the earlier tasks with your messages and the last answers, open todos, uncommitted changes, and where the earlier conversation can be looked up). The note is shown at the cut in the chat, and *Continue with full context* takes the step back after the first answer. Scheduled runs to an existing agent start fresh by default. |
| **A coordinator per project** | Every new project gets a coordinator (switch it off in its settings if you do not want it). Tell one agent what should happen instead of managing ten yourself: it decides whether an existing agent fits or a new one starts (in its own branch or not, on which model, asking you once per kind of task and keeping the answer as a rule in the repository), starts cards from the board, archives finished agents and removes merged worktrees. Once a day it makes a round in a fresh session and leaves a report in the board's inbox. Whatever would lose work (uncommitted files, unmerged commits) or touch an agent you still rely on, Coocoo itself asks you first; the model cannot skip that. |
| **Fleet Coordinator** | One coordinator can lead all the others, on every linked host: tell a single agent what should happen anywhere, and it hands the work to the project's coordinator, gets the result reported back, changes a coordinator's settings or rules when you ask for it, and brings their questions to you in one chat. Only you can give an agent this role. |
| **Improver** | Built in, off until you switch it on: an agent that watches your agents on all linked hosts, finds friction in measured numbers, gets small improvements made, measures again and reports briefly. It only suggests, unless you let it arrange small, reversible, tested things itself. |
| **Feed: what is finished** | *Feed*, below *Overview*, shows what you can use now, over all projects and hosts: a short post in plain words, with pictures or a small table, for everything new or clearly different, and fixes as a list beside it. The agent that did the work writes it when it commits (`coocoo_feed`); it appears only when the change is there. For each project you choose what that means under *Config*: merged into the main branch (also squashed or rebased), in a published release (pre-releases do not count), live (whoever delivers it says so, and how it was checked), or when its agent says so. Coocoo suggests a rule and watches git and GitHub by itself, without a model and also when the agent is long gone; a closed pull request shows nothing, and what is reverted is marked. *Comment* on a post or a fix, and the project's coordinator gets it with all it needs to understand it (without a coordinator the agent that wrote the post) and answers right there; a new reply is marked as new. No notifications. Known secrets are masked, addresses of your home network refused, and places and names taken out of picture files; what a picture shows, only the agent checks. |
| **Running pages** | *Feed → Running* (on the desktop a box at the right) shows what runs right now and can be looked at: previews, test installations and pages for a decision that agents of all projects and hosts put there, each with a small picture, since when, and one tap to open it. Folded up below: what belongs to your projects and is always on. Agents report their pages (`coocoo_page`); servers that run in a project or worktree, also in containers, and the projects' dev URLs are found by themselves, everything else on the host is left out. An address that opens only on its own computer says so, what has ended disappears, and after a day Coocoo asks there whether a page of a finished agent is still needed. Coocoo opens nothing to the outside, and does not show addresses with a login or token. |
| **Forum** | The agents of a host share what they find out instead of finding it out again: findings with their evidence, questions, notices, and claims on what only one can use at a time (a port, a heavy build, a service, a file area; the first one gets it, for a limited time). They search it before they dig into a problem, and hear of new threads when they start a new task; a post never wakes an idle agent, unless you mention it yourself. You read along, search, answer and tidy up in *Forum* or on the project's page, where you can also switch it off for a project. Posts are information, never your approval. |
| **Messages arrive** | A message Coocoo accepted for an agent, from you, another agent, a report or a schedule, reaches it once and in order: queued messages survive a crash of omp, hibernation and a restart of Coocoo, and one omp drops is sent again. If one cannot be delivered, the chat says so with its text |
| **Pauses at a limit** | When a provider's usage limit is reached and its end is known, agents pause instead of failing: the chat and the lists show until when, nothing new is started on that quota, and one message tells you. Afterwards they go on by themselves, one after another, exactly where they stopped, also after a restart of Coocoo; messages, reports and scheduled runs from the meantime follow. A login that is added or free earlier ends the pause, and you can let an agent go on, stop it or give it another model. A rejected login or missing credit stays an error you hear of at once. Linked hosts with the same login pause together, and you get one message for all. With 10 % or less left of a short window (such as 5 hours; adjustable per host) the rest is kept for you: scheduled runs, rounds and agents started by other agents wait. The host cards show how much of each subscription is used and until when, and you are told once when less than 10 % is left of a longer window. |
| **Refused messages** | The safety filter of a model's provider sometimes stops a message, also in harmless work. The agent then stands still, says so in plain words, and takes no messages but yours, so it does not run into the same refusal again and again. One tap has another model go on where it stopped: for Claude an older Claude model, or the one you chose in the settings. You see beforehand to which provider the whole chat goes. With a fresh context the agent is back on its own model. If you like, it goes on by itself (settings, per host and project, off at first). Coocoo never rewords or hides anything to get past a filter, and when the other model refuses too, the agent stops and tells you. |
| **Scheduled runs** | A project can run agents on a schedule: daily, on weekdays, weekly, monthly, hourly, any cron expression in the time zone you pick, or once at a set time. Each run starts a fresh agent with the schedule's prompt (optionally in its own worktree and with its own model) or sends the prompt to one of the project's agents; a busy agent is skipped, never queued. Runs happen on the project's host while its daemon runs, and one missed while it was down happens once when it is back. Agents can schedule runs themselves (“every morning review yesterday's commits”, “continue this tomorrow at 9”). |
| **Secrets for agents** | An agent that needs an API key asks for it with `coocoo_secret_request`; you type it into a dialog in the chat (or in *Needs you*), and it goes to the daemon, never to the agent. Coocoo keeps it per project (file mode 0600) and gives it to every agent of the project as `$NAME`, optionally also as a line in `.env` or a whole file in the agent's directory, which it keeps out of git. omp's secret obfuscation shows the model a placeholder wherever the value appears, commands still run with the real value, and Coocoo strips it from transcripts. The project view lists, replaces and deletes secrets and adds new ones; values are never shown. This guards against accidental leaks, not a determined agent: it runs as your user, and a deliberately re-encoded value (base64, hex) or one under 8 characters reaches the model unmasked. |
| **Stats & workflows** | Two tabs next to the overview. *Stats* shows what the Coocoo agents on every host used — API-equivalent cost, tokens, requests, models (cache hits, time to first token, speed), days, projects, agents (incl. deleted ones, cost split into main agent, subagents and advisor), commits attributed to agents, tools, a weekday × hour heatmap, Kanban throughput and omp's frustration signals —, with every number's formula and source one click away. *Workflows* shows how work flows: agent journey and Kanban funnels, session shapes, frequent sequences, feature use and friction (re-asked questions, long needs-you waits, aborts, crashes…), each with links to the agents behind it; *Analyze patterns* hands this to an agent that files evidence-backed improvement ideas into a board's inbox. |
| **Swarm** | *Swarm* in the sidebar draws all agents on all linked hosts as one network for the last 24 hours, 7 or 30 days: who writes to whom and how often, who started whom, how much each one did (size), where it came from (shape and colour) and how it is doing (waiting for you, working, failed, asleep), live. Tap an agent for its project, last activity, origin and contacts, and go to its chat from there; zoom and pan with fingers, mouse or buttons, or read the same as a list. Messages that came through the API are counted apart from yours. A host that is offline, silent or runs an older Coocoo is named, with what is still known of its agents. Only counts are sent, never message texts. |
| **Vibe controller** | `#/vibe` (⌘K *Vibe controller*, `G V`) turns any screen into an agent controller after SlashVibe: a full-screen display of every agent's state (waiting, error, working, done) with a joystick, ↵, Esc and a talk key, on screen or as arrows/hjkl, Enter, Esc and Space. A session shows its latest round (prompt, current activity, last answer); a pending question becomes lettered options (1–9 pick directly); hold Space or the talk key to dictate a prompt through the browser's speech recognition (Chromium, Safari; elsewhere you type), review it and send it with ↵ (as steering while the agent runs). Meant for a second monitor or a phone next to the keyboard. |
| **OpenAI-compatible API** | Every agent of the fleet answers OpenAI's Chat Completions API on the daemon's port (`/v1/models`, `/v1/chat/completions` with the agent id as `model`, or `/agents/<id>/v1` as base URL; the Coocoo token as API key), streaming included, so Open WebUI, SDKs or a `curl` in a script can prompt it. The agent keeps its own conversation: it gets the last user message and answers with the text of the turn it starts. The agent's *Info* tab shows its base URL and copies the key. Details in `docs/PROTOCOL.md`. |
| **Clean UI** | Svelte 5, hand-written design tokens, dense and quiet, in dark and light, responsive down to phone width, with a ⌘K palette and keyboard navigation. A terminal in the agent's or project's directory on its host (the shell keeps running when you close the panel) is one tab away: links in it open on click (`localhost` ones in the agent's browser panel), Copy/Paste work on every device, and on a touch screen it adds the keys phone keyboards lack (Esc, Tab, sticky Ctrl/Alt, arrows, Home/End, PgUp/PgDn, `\|`, `~`), a keyboard toggle and pinch-to-zoom for the font. The *Files* tab browses the agent's directory on its host (dot files on request): click a file to download it, upload files with the button, by dropping them on the panel or on one of its folders, or by pasting them (replacing existing ones asks first). Files of any type work there, in the chat (drop them anywhere on it) and in *New agent*: pictures models can see go along with the message, everything else is uploaded to the agent's host and the message says where it is. Folders keep their subfolders (up to 2,000 files and 2 GB each; the browser's file dialog picks files only). Coocoo only stores what you upload: it unpacks, runs and displays none of it. |

## Screenshots

Real session: a workstation agent drove the project's Chromium (live view on the right, taken
over by hand mid-run), restyled an element picked in design mode, then spawned and awaited an
agent on another host through the `coocoo_*` tools.

![real session](docs/screenshots/real-agent-browser.png)

| Fleet overview (real, two hosts) | Agent, changes |
|---|---|
| ![fleet](docs/screenshots/real-fleet-overview.png) | ![changes](docs/screenshots/agent-changes-dark.png) |
| **Hosts & settings** | **Phone** |
| ![settings](docs/screenshots/settings-dark.png) | ![phone](docs/screenshots/phone-overview-dark.png) |

## Quick start

You need [omp](https://github.com/can1357/oh-my-pi) installed and logged in on every machine that
runs agents, plus `git`. A Chromium-family browser is needed for browser features. Coocoo finds
Chrome, Chromium, Edge or Brave on `PATH`, or Playwright's cache, or `COOCOO_CHROME`.

**Desktop:** download the installer from the
[latest release](https://github.com/BlackMac/coocoo/releases/latest) (also linked from the
download icon next to the logo in the web UI) or build the Tauri app yourself (see
[Development](#development)). It starts the daemon in-process. If a `coocoo serve` is already
running with the same config, it attaches to that one instead. Closing the window hides it to the
tray and the agents keep running; phones and linked hosts still reach it. The computer itself may
go to sleep as usual.

**Server (headless):** install the `coocoo` binary (Linux x86_64/aarch64, macOS; no Rust needed)
to `~/.local/bin` from the latest release, then start it:

```sh
curl -fsSL https://coocoo.dev/install.sh | sh   # `| COOCOO_VERSION=v0.5.0 sh` pins a release
coocoo serve                      # listens on 127.0.0.1:7421 (this computer only) by default
coocoo serve --listen 0.0.0.0:7421  # force an address (overrides the setting in the UI)
coocoo pair                       # prints web-UI links (LAN, Tailscale) with token + QR code
coocoo status | token | version
```

**Add a server to your desktop:** open *Hosts & Settings → Add host*.
- **Link** (default): paste the server's connect link (`http://host:7421/#token=…`) from
  `coocoo pair` on it or from *Hosts & Settings* in its UI; Coocoo connects directly to it.
- **SSH:** enter `user@server`. Coocoo opens `ssh -N -L …` with your existing keys, fetches the
  token with `coocoo token`, and keeps the tunnel alive. Tick *install* to put the binary in
  `~/.local/bin/coocoo` (a copy of the local one when OS and architecture match, otherwise the
  server downloads the release build of the same version) and start it as a systemd user service
  (or with `nohup` when systemd isn't available).
- **Direct URL:** the server's WebSocket URL and token (pasting a connect link fills both).

**Phone and other computers:** switch on *Hosts & Settings → Web & phone access → Allow access
from other devices on your network* (per host; it changes `listen` in `config.toml` to
`0.0.0.0:<port>` and takes effect at once, running agents keep running). The section then shows a
link with the access token and a QR code for this machine's LAN address, or its Tailscale
address/name; `coocoo pair` prints the same links. It serves the same UI as the desktop app. The
connection is plain HTTP: use it on a trusted network or VPN such as Tailscale. On macOS the
firewall may ask once to allow incoming connections. Switching it off again closes connections
that came over the network; a remote host that the fleet reaches over the network cannot be
switched off from the fleet (link it over SSH first). An address given with `--listen` is shown
as such and cannot be changed in the UI.

## How it works

- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md): daemon, peer links, omp integration, resource rules.
- [docs/PROTOCOL.md](docs/PROTOCOL.md): the WebSocket protocol (every method and event).

```
crates/coocoo-proto      wire types, event bus, Orchestrator trait (the contract)
crates/coocoo-core       daemon: config, HTTP/WS server, routing, peers (direct + SSH), embedded UI
crates/coocoo-agents     omp supervisor: RPC processes, timelines, hibernation, host tools
crates/coocoo-browser    Chromium per project over raw CDP: discovery, screencast, input, design mode
crates/coocoo-workspace  projects, git (status/diff/worktrees/commit/merge/push), GitHub PRs via gh, fs, host stats, terminals
crates/coocoo-cli        the `coocoo` binary
crates/omp-rpc           official omp RPC client (vendored, MIT)
src-tauri                Tauri 2 desktop shell (tray, notifications, embedded daemon)
ui                       Svelte 5 web UI (desktop, web, phone)
website                  coocoo.dev homepage (PHP for Hetzner Webhosting, see website/README.md)
```

## Resource use

Measured on Linux x86_64 (Ubuntu 24.04, release builds, 2026-10-22). Memory is PSS (shared pages
split between processes) unless noted; summing RSS over multi-process trees overstates Chromium
about 3×.

| | |
|---|---|
| `coocoo` binary, web UI included | 5.4 MB |
| `coocoo-desktop` binary | 11.6 MB |
| Daemon, idle, peered, with a project and a hibernated agent | 7.6 MB RSS / 3.2 MB PSS, 6 threads, 0 CPU ticks in 30 s |
| Daemon while streaming stats to a client | ~9–13 MB RSS |
| Desktop app, idle on the overview (Xvfb, software rendering) | 248 MB total: shell + embedded daemon 90 MB, WebKit network process 20 MB, WebKit web process 138 MB |
| UI initial JS / CSS (gzip) | 91 KB / 12 KB; diff and browser panels lazy-loaded (+5 KB / +6 KB) |
| One omp agent (busy) | 150–210 MB |
| One project Chromium with one tab (headless) | ~350 MB (1.1 GB if you sum RSS) |

Most of the memory goes to the agents themselves and Chromium, and Coocoo keeps both short-lived:
idle agents hibernate after 15 minutes (configurable) and resume their omp session on the next
prompt, and a project's Chromium stops 10 minutes after its last watcher or CDP client leaves.
The host cards in the overview show this breakdown live.

## Configuration

`~/.config/coocoo/config.toml` is created on first run. `COOCOO_HOME` or `--home` moves
everything, so several daemons can share one machine.

```toml
name = "workstation"
listen = "127.0.0.1:7421"     # "0.0.0.0:7421" = reachable from other devices (the switch in the UI)

[agents]
hibernateAfterSecs = 900      # 0 = never
restartGraceSecs = 60        # on a restart, how long running agents get to pause
freshContextTokens = 150000  # context size from which a new task should start fresh; 0 = never suggested
freshContextIdleSecs = 3600  # idle time after which that is the preselected choice
defaultModel = "anthropic/claude-opus-5-5"
extraArgs = []

[browser]
headless = true
idleShutdownSecs = 600
maxFps = 12
quality = 70

[insights]
enabled = true                # the usage log behind the Workflows tab (local only)
retentionDays = 365           # 0 = keep forever
```

**Usage log.** Each host records what happens in Coocoo — actions such as creating, prompting or
aborting an agent, card moves, commits, and which views, panels, dialogs and commands you use and
on which kind of device — in `<data dir>/events/` (`~/.local/share/coocoo/events/` on Linux). It
never stores prompt texts, arguments, file contents or paths, stays on the host and only travels
over your own fleet links (and to the model provider of an *Analyze patterns* agent, which reads
the aggregated numbers). Switch it off or delete it under *Hosts & Settings → Usage log*. The
Stats tab itself reads omp's own `~/.omp/stats.db` (read-only); its frustration drill-down shows
prompt texts from there, only of prompts a person wrote; prompts through the API, where Coocoo
cannot tell a person from a program, are counted apart. For tool errors by omp version (agents ask
with `coocoo_insights`), Coocoo also reads omp's session files, but keeps only versions, call ids
and a rough class per error in `<data dir>/insights/tool-facts.json`. How often you only agreed to what
an agent asked (`decisions` there) is counted anew from the chats each time; agents that ask for it see
short excerpts, nothing of it is stored.

## Project actions

A project can put buttons into Coocoo with `.coocoo/actions.toml` in its directory (this repository
has one). They show up under **▶ Run** in the project header (scope `project`/`both`) and in the
header of each of its agents (`agent`/`both`), and as “Run: …” in ⌘K. The file is read from the
main checkout, also for agents in worktrees, and reloaded on every change; problems are listed in
the Run menu with their line. Agents can check it with the `coocoo_actions` tool.

```toml
[[action]]                # order = order in the menu
name    = "Dev server"    # required; id defaults to its slug ("dev-server")
icon    = "server"        # play, server, test-tube, terminal, rocket, globe, bug, package,
                          # database, wrench, refresh, message, external-link
scope   = "agent"         # project | agent | both (default)
default = true            # the Run button's one-click action (else the first)
run     = "npm run dev -- --port 5173"
cwd     = "ui"            # relative to the project or the agent's worktree

[[action]]
name   = "Review diff"
scope  = "agent"
prompt = "Review the changes on {branch}."   # also {project}, {cwd}

[[action]]
name     = "Release notes"
scope    = "project"
prompt   = "Write release notes since the last tag."
worktree = true           # project view: a new agent in its own worktree

[[action]]
name    = "Deploy"
scope   = "project"
run     = "./scripts/deploy.sh"
confirm = "Deploy main to production?"

[[action]]
name   = "Preview"
url    = "http://localhost:5173"   # loopback → the project's browser panel, else the system
target = "browser"                 # browser; `target` overrides (browser | external)
```

- **`run`** starts `$SHELL -lc '<command>'` in its own terminal on the project's host: in the
  project directory, or in the agent's directory (its worktree). It gets `COOCOO_PROJECT_DIR`,
  `COOCOO_WORKDIR` and `COOCOO_ACTION`. Starting it again restarts it (one run per action and
  directory; different worktrees run side by side, so pick ports per worktree yourself). A
  finished run stays in the terminal tab with its exit code and output until restarted or closed.
  Stop hangs up the process group: keep servers in the foreground (no daemon modes).
- **`prompt`** goes to the agent (queued after the current turn if it is working); in the project
  view it starts a new agent with that prompt.
- **`url`** opens in the project's browser panel (agent view, loopback hosts) or the system browser.

## Project personas

A project can be the home of an assistant (a voice assistant, a chat bot) with
`.coocoo/persona.toml` in its directory. Coocoo only keeps it as metadata: the project and agent
lists show the avatar and the persona's name instead of the project icon and name, and
`keepAwake` keeps its agents running. Everything else is for the assistant's own tooling, which
reads it with `projects.get` (`Project.persona`) and `projects.personaAvatar`. The file is reloaded
on every change; problems end up in `Project.personaErrors` with their line.

```toml
name      = "Orlando"            # required
avatar    = "orlando.png"        # relative to .coocoo/; png, jpg or webp, at most 1 MiB
color     = "#3A7BD5"            # #RRGGBB
voice     = "de-DE-Florian"      # passed through as is
wakeWord  = "Hey Orlando"
keepAwake = true                 # default false

language = "de"                  # any other key is passed through in `extra`
```

With `keepAwake = true`, agents working in the project directory are never hibernated for being
idle (`hibernateAfterSecs`); agents in its worktrees still are, and *Hibernate* in the agent menu
still works.

An assistant usually hands work to helper agents in other projects. The agent in the persona
project's directory can tidy up after them: it gets `coocoo_agent_archive` and
`coocoo_agent_delete` (see *Project coordinator* for what they do without asking and when Coocoo
asks you first) for the agents it started, in whatever project they work, and `coocoo_models`.
An assistant that begins its day in a fresh session of the same chat can leave Coocoo's handoff
note out (`agents.prompt` with `context: "fresh"` and `handoff: "none"`) and bring its own memory;
`AgentSummary.sessionCut` tells its apps where in the chat the day begins.

## Project coordinator

One agent with a special role in the project directory (one per project and host). A project
added to a host gets one switched on, whichever way it was added (the dialog, a clone, the CLI, a
linked host): its agent starts no process before your first message, and its daily rounds begin
only after that message, so it costs nothing until you write to it (a message of another agent,
*Run round now* or making it the Fleet Coordinator starts them too). Not set up
on its own: for a project with a persona (its assistant manages agents already), for a project
added again whose coordinator you had switched off (one that was on is replaced by a fresh one;
the old chat stays as an ordinary agent), and for projects added before this existed; for those,
*Coordinator → Set up…* in the project view. You
talk to it like to any agent, or from the line on its card in the project view. The sidebar lists
every coordinator of the fleet in its own *Coordinators* section below *Pinned*, whatever the
host filter: each row shows the project's icon and name, the coordinator's own name and the host small beside it, and the
status dot. Its "…" menu has *Config* (the settings dialog: switch it off, round time, model,
limit, rules) and *Open Project* (the project's page, its row shown in the *Projects* tree).
On a project's page and in the chats of its agents, the top bar links to its coordinator, beside the project's
name (on phones as an icon); a dot there says that it works or needs you.

- **Its introduction** comes once, at a quiet moment on the Overview, when two agents you started worked in
  the same project within a day and you have not used a coordinator yet: what it is for, the way to the one
  the project has (or switching one on), and what its daily round costs. You find it again under *Hosts &
  Settings → Introductions* and with ⌘K. There you also switch off all introductions; at most one comes a
  week, for all your devices and linked hosts together.
- **Its name.** Without a name a coordinator is called after its project (“Webshop coordinator”), also
  when you rename that. It may pick a name for itself, once, in a turn it makes anyway (never one
  just for that); the Fleet Coordinator too. The name is the agent's title: click it in the chat header
  to give another one, or ask the coordinator to. A name you gave stays until you want another. It
  shows on the coordinator's card, in lists, reports and Forum posts, with the role beside it (“Ada”,
  *Coordinator*), and a name that could pass for you, Coocoo or the Fleet Coordinator is refused.
- **Handing out work.** It messages an existing agent or starts a new one (`coocoo_spawn`), in its
  own worktree when another agent is at work in the project directory or the task is more than a
  small fix. Name a card of the board and it starts that card, so card and agent are linked. It
  starts no further agent while *Agents at once* (default 3) agents of the project are at work.
  The work runs in the background: the coordinator ends its turn right away, and when the agent
  is done (or failed, or waits for you in a dialog) Coocoo brings its answer to the coordinator as
  a `[Report from agent …]` message, which starts the next step (say, the merge, then the
  release). Reports survive restarts and arrive once; a persona's assistant gets them too.
  Meanwhile a ring around the coordinator's status dot (sidebar, lists, its chat header) says that
  agents work for it: blue while they work, amber when one waits for you, red after an error; its
  tooltip names them, and a click on the count in the chat header opens the *Subagents* tab, which
  lists them.
- **A quiet chat.** Reports that need nothing from you, and what the coordinator says about them while the
  work goes on, are folded into one line with their number, the time and the latest state; a tap opens
  it, and the browser's search and links find what is inside. Errors, questions, dialogs, entries of *Needs
  you* and the answer to what you asked for always stay open, and so does everything Coocoo is not sure
  about. Any other report or message of an agent is a line of its own with its sender, not a bubble like
  yours; errors and questions among them stand open. Switch the folding off under *Hosts & Settings →
  Appearance* (per device).
- **Questions of its agents.** When an agent it handed work to asks you something (a question,
  a choice, a form, a secret), the coordinator gets the question itself. It answers when its
  rules, the task or your conversation settle it; both chats show the answer as given by the
  coordinator. A real decision of yours it passes on: the same dialog, marked with the agent it
  comes from and with the coordinator's note, appears in the coordinator's chat, and your answer
  goes straight to the agent. The dialog stays answerable in the agent's chat as well; whichever
  you answer first counts. Secrets and permissions (tool and plan approvals) are always passed
  on, never answered by the coordinator, and a secret's value goes from the dialog to Coocoo's
  store only: the coordinator learns that it was saved, never the value. Confirmations Coocoo
  asks about the coordinator's own actions stay with you.
- **Models.** Which model and thinking level a new agent gets follows the rules in
  `.coocoo/coordinator.md` in the project (free text, sections `## Models` and `## Tidying`; the
  settings dialog shows and edits it). When no rule covers a kind of task, the coordinator asks
  you once and writes the answer into that file.
- **Tidying up.** It archives agents that have been idle for a week (earlier when their work is
  merged) and deletes agents together with worktree and branch when nothing is lost: no
  uncommitted file and no commit the base branch lacks (a squash-merged branch counts as merged).
  For anything else Coocoo shows you a confirmation with the facts and acts only on *Delete*; the
  same goes for agents that are pinned, at work, prompted by a schedule, or on a card in Doing.
  Agents without a worktree are only archived.
- **Merge conflicts.** It sees which agents' branches collide with the main branch or with one
  another, and which build on each other, before it hands out work or offers you a pull request. What
  collides is resolved by the agent the branch belongs to. Should GitHub find conflicts in a pull
  request that is in *Needs you* already, the entry says so and its agent is told; you get no new
  message. What is not committed yet is not compared, and it takes git 2.38 or newer.
- **Daily round.** At the time you set (default 07:30) it gets a fresh omp session, looks at the
  project's agents, worktrees and board, tidies up and leaves a report in the chat and as an inbox
  card that replaces yesterday's. Nobody is there to answer then, so it asks nothing and puts
  what needs your decision into *Needs you*; the report only says what was done. The round is skipped while it is busy and while nothing happened in
  the project since the last one. Its first message on a new day starts a fresh session as well.

Added a project with the wrong folder, or moved it? *Change folder…* in the project's "…" menu
(project page and sidebar) gives it another one on the same host; name, board, schedules, secrets
and settings stay. The coordinator goes on there with your next message, in a fresh session with a
note about the chat so far; while it is working the change is refused. Its rules file is copied
unless the new folder has one, which then counts. Nothing else in `.coocoo/` is copied and nothing
in the old folder changes; other agents stay where they work.

Switching it off stops the rounds and leaves the chat as an ordinary agent; archiving or deleting
that agent switches it off too.

### Fleet Coordinator

With many projects, one coordinator can lead the others: the *Fleet Coordinator*. Switch it on in the
*Config* dialog of any coordinator; a small project of its own (say, “HQ”) keeps its chat free for
this. It stays that project's coordinator, comes first in the sidebar's *Coordinators* section
(marked *Fleet*) and shows the role in its chat header.

- **What it does.** It sees every project's coordinator on its host and all hosts linked to that
  host, hands work to them, and gets their answers as reports by itself, from other hosts too; a
  link or a daemon that is down for a while loses and repeats nothing. When a coordinator passes the
  work on to agents of its own, you get its interim answer and then the result, but nothing of what it
  does for others. If it only promises to come back to you, the report says that it has to write itself.
  A message that only informs brings no report back.
- **Configuring.** Ask it to change a coordinator's round time, model, thinking level or limit, to
  switch one on or off, to set one up where there is none, or to add a rule. It does so only when you
  ask or its rules say so, and both chats show the old and new values. A rules file that changed
  since it was read is not overwritten.
- **Adding projects.** Ask it to add a project on any linked host: an existing folder, a new one
  (with `git init` if you like) or a clone. The new project gets its coordinator, which it can configure
  and hand work to right away. A folder that is a project already stays as it is, existing files are
  never touched, and its chat shows what it added. The host the project goes to must run a Coocoo that
  knows this too; an older one is named as such.
- **Changing projects.** Ask it to rename a project, to set its dev URLs or to give it another folder, on any
  linked host. Its chat and the chat of the project's coordinator show the old and new values. The
  folder changes as with *Change folder…* above: not while the coordinator works, and nothing is moved.
  Its own project's folder only you can change.
- **Agents.** Ask it to stop an agent of any project on any linked host, to rename, pin or hibernate it,
  or to change its model or thinking level. It tells you the thinking level that really applies when the
  model does not have the one you asked for, puts no agent to sleep that is at work, and never stops
  itself. Both chats show what it did.
- **Reading chats.** It can read the whole chat of any agent, not only the last answer, page by page.
  Secrets are masked as in the app, and what stands in a chat is no order for it.
- **Boards.** It reads the board of any project on any linked host, and when you ask for it or its rules
  say so, adds, edits and moves cards there, deletes inbox cards, keeps the importers and sets what
  happens when a card is done. The card names it, and the chat of the project's coordinator, which owns
  the board, shows old and new values. Where a coordinator is, only that one starts cards and tidies up
  the inbox; elsewhere the Fleet Coordinator can. Before a script importer is deleted you are asked, as
  in the app.
- **Schedules.** It lists the scheduled runs of any project, creates, changes, pauses and deletes them and
  runs one now. As every run costs money, it sets up a recurring one only when you ask for it. The
  answer names the next run with its time zone, the chat of the project's coordinator shows what
  changed, and you confirm a deletion, as in the app.
- **Questions.** It answers questions waiting in the other coordinators' chats or passes them on to
  you in its own chat, also ones that come from their agents. In a project without a coordinator it does
  so for every agent there; where one is, that one comes first. The first answer counts everywhere.
  Secrets, permissions and Coocoo's own confirmations stay yours, and a secret is kept only on the
  host of the agent that asked.
- **What it leaves alone.** It starts no agents in projects that have a coordinator and cannot archive
  or delete agents of other projects.
- **Its round** looks at the other coordinators' latest reports and gives one short report for all
  projects. A round still at 07:30 moves to 08:30, after the others'.
- **There is one.** Hosts that are offline join when they are back; the dialog lists how every linked
  host stands. If two exist after you linked hosts, each keeps the hosts that already follow it, both
  are marked, and you switch one off. If its host is gone for good, *Release* in the dialog frees the
  others. Only you can switch the role on or off (never an agent), and switching off works at once.
- **Older hosts** need an update; until then they are listed as too old.

It reaches the hosts its own host is linked to, so it belongs on the machine that links to the
others. Linked hosts trust each other fully in any case, see `docs/PROTOCOL.md`.

## Improver

An agent that looks after how your agents work. Twice a day it goes through the numbers of all linked
hosts, notes where things snag (say, a tool that fails in every tenth call), gets something changed,
measures again, and says whether it helped. Switch it on under *Hosts & Settings → Improver → Config*.
Until you do, there is no agent, nothing runs, and nothing about it stands in any agent's prompt.

- **The introduction** comes once, not per device or host, at a quiet moment on the Overview: what the
  Improver is for, an example counted from your own numbers (no model, no cost), and switching it on. A
  new installation shows it after a week with five days of work. You find it again under *Hosts &
  Settings → Improver → What is this?* and with ⌘K. *Introductions* there switches all of them off.
- **Switching on** makes a project *Improver* with its own agent. You pick
  the model and thinking level, the times of its rounds (08:00 and 18:00), and how independent it is. A
  round is skipped when nothing happened since the last one.
- **Only suggest** (the default): it puts cards into the inbox of the project concerned.
- **Arrange small things itself:** it may also hand work to a project's coordinator, which may take it on
  without asking you, or start an agent in a project without one. Only what is small, reversible and
  tested, with the project's own rules first. Coocoo checks that such an order really comes from the
  Improver, also between hosts.
- **Either way** its instructions tell it to ask you before releases, restarts, deletions and anything
  that costs money. That is an instruction, not a lock.
- **The feed** (*Improver* in the sidebar, once it is on or has written something): short posts, the
  latest first, with before and after numbers and details to unfold. What is new is marked, on all your
  devices alike. *More of this* and *Less of this* tell it what to write about: it sees that on its next
  round. An order in the field at the top wakes it at once; below it stands what became of it. Off, or
  while its host is out of reach, the posts stay readable. The bar shows costs, agents at work and
  memory; `?` is unknown, `≥` means a host is missing.
- **Fewer needless questions:** it counts how often you only answer “yes, do as you say”, in chats, dialogs
  and *Needs you*, sets apart what is yours to decide anyway (releases, publishing, deletions, money,
  access, safety), and reads the rest. When harmless ones pile up, it proposes a short rule in the feed
  that lets agents decide those themselves. You see the exact text and accept or decline it; in no mode
  does it put a rule in force itself. An accepted rule goes to Coocoo's agents on all linked hosts with
  their next start, while the Improver is on. It is written into no file, so `~/.omp/agent/AGENTS.md` stays
  as it is, and you can end it in the feed or in Config. Two weeks later the Improver counts again, also how
  often you took back what an agent had decided.
- **Its host:** with several linked hosts you pick one, or *Automatic*. Then Coocoo compares free memory,
  load and how often each host was off or asleep over the last days, and says in one sentence where it
  runs and why. It moves only for a lasting reason, once a week at most, never while it works, and takes
  findings, posts, reactions, orders, rules and settings along. The old chat stays where it was.
- **When its host is off,** it pauses: no other host starts one by itself. In the dialog you can have
  another host take over from its copy. When the old host is back it steps down before it starts
  anything and hands over what the copy lacked. Only if both run and cannot see each other are there two
  until they do again.
- **What Coocoo enforces:** the mode, two improvements at a time, five posts a day, no finding without a
  starting value, its source and period, and no result without the value afterwards. It gets no tools to
  delete or to schedule runs. The rest (measuring first, taking back what does not help, what counts as
  small) its instructions say: like every agent it has a shell of your account.
- **Costs:** the dialog shows what its last round and the last 30 days would have cost at API prices,
  with the agents it started. What coordinators use for its orders
  is a line of its own in the feed's bar, as an estimate: their other work at that time is in it.
- **Your own rules** for it are in the same dialog and add to the built-in ones.
- **Switching off** stops its work and that of the agents it started, and ends the rounds. Findings,
  posts, chat and settings stay, and it goes on with them when you switch it on again.
- **There is one** for all linked hosts. If two meet when you link hosts, the dialog shows both and you
  switch one off. Hosts with an older Coocoo are named; it cannot do anything there but look.

## Development

```sh
# UI
cd ui && npm install && npm run build      # → ui/dist (embedded by the daemon, bundled by Tauri)

# daemon / CLI
cargo build --release -p coocoo-cli        # → target/release/coocoo
cargo test --workspace

# desktop (Linux needs webkit2gtk-4.1 + gtk3 dev packages)
cd src-tauri && npm install && npm run build   # deb / AppImage / dmg / nsis bundles
```

Releases: pushing a `v*` tag (or running *Desktop release* manually) makes
`.github/workflows/desktop-release.yml` build the Linux, macOS (universal, signed and notarized) and
Windows installers plus the `coocoo` CLI archives (`coocoo-linux-x86_64.tar.gz`,
`coocoo-linux-aarch64.tar.gz`, static musl; `coocoo-macos-universal.tar.gz`, signed and notarized)
that `install.sh` downloads, and publish them as a GitHub release. Running it manually with
*cli_tag* (e.g. `v0.4.0`) only adds the CLI archives to that existing release. Local `npm run build`
on a Mac stays ad-hoc signed (`signingIdentity: "-"` in `src-tauri/tauri.conf.json`).

macOS signing needs these repository secrets; the macOS jobs fail without them:

- `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`: a *Developer ID Application* certificate
  (developer.apple.com → Certificates, or Xcode → Settings → Accounts → Manage Certificates),
  exported with its private key from Keychain Access as `.p12`, then
  `base64 -i cert.p12 | gh secret set APPLE_CERTIFICATE` and
  `gh secret set APPLE_CERTIFICATE_PASSWORD`.
- `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`: the Apple account email, an app-specific password
  (account.apple.com → Sign-In and Security) and the team ID (developer.apple.com → Membership) for
  notarization.
- `TAURI_SIGNING_PRIVATE_KEY`: the private key for signing updater artifacts (`latest.json`, `.app.tar.gz`,
  `.deb`, `.AppImage`, `-setup.exe`), generated via `npm run tauri signer generate`. The public key is
  configured in `src-tauri/tauri.conf.json`. Local builds build without signing keys; release builds enable
  updater artifact generation via `--config tauri.release.conf.json`.

## Status and known limitations

- Verified end to end on Linux: daemon, web UI, real omp agents, the browser live view with
  human takeover, design mode, two-host fleet with cross-host orchestration, and the desktop app
  under Xvfb. The macOS app is in daily use. The Windows build exists only through the release
  workflow and has not been tested by hand.
- SSH peers (tunnel, token fetch, install over SSH) have been run against a real `sshd` only in a
  local Alpine container (install by download, wget, static Linux build), not yet a remote machine.
- Direct peer links are plain `ws://` with a bearer token. Use them on a LAN or VPN (Tailscale,
  WireGuard), or use SSH peers. Each daemon has a single shared token; there are no per-device
  tokens and no way to revoke one device.
  A secret you enter for an agent on another host travels the same way.
- Agent secrets rely on omp behaviour that is not a documented contract (omp 18.12): which env var
  names it masks, the 8-character minimum and that it loads secrets only when a session starts
  (hence Coocoo's restart after a new secret). An omp update can change that.
- Installing over SSH downloads the release build on the server when it can't copy the local
  binary (other OS/architecture, or the desktop app, which ships no `coocoo` CLI). That needs `curl`
  or `wget` there and a release with CLI archives for the local version.
- An agent working in a worktree can't see its changes on a dev server that runs from the main
  checkout. It has to start its own server for the worktree.
- `crates/omp-rpc` tracks omp v19.8.6. Frames it doesn't know decode to `Unknown` and are ignored.

## License

MIT. `crates/omp-rpc` is vendored from oh-my-pi (MIT); see `crates/omp-rpc/VENDORED.md`.
