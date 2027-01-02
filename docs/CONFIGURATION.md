# Setup and configuration

- [Installing](#installing) · [Linking hosts](#linking-hosts) · [Phone and other computers](#phone-and-other-computers) ·
  [Command line](#command-line)
- [`config.toml`](#configtoml) · [Usage log](#usage-log)
- [Project actions](#project-actions): your own buttons · [Project personas](#project-personas): home of an assistant
- [Known limitations](#known-limitations)

## Installing

Every host that runs agents needs `git` and [omp](https://github.com/can1357/oh-my-pi), installed and logged in (start
`omp`, then `/login`). Pull requests need the GitHub CLI `gh`, logged in. For browser features Coocoo uses the first of
these it finds: `chromePath` in `config.toml`, `COOCOO_CHROME`, Chrome, Chromium, Edge or Brave on `PATH`, Playwright's
Chromium (Linux), or an installed app (macOS, Windows). The first two count alone when they are set.

**Desktop app.** Installers for macOS (universal, signed and notarized), Linux (`.deb`, `.AppImage`) and Windows are in the
[latest release](https://github.com/BlackMac/coocoo/releases/latest). The app contains the daemon. If a `coocoo serve` with the
same configuration runs already, it uses that one. Closing the window hides it to the tray and the agents keep running,
phones and linked hosts still reach it, and the computer may go to sleep as usual. *Quit Coocoo* in the tray stops the
agents. The app looks for updates and offers to install them; a `coocoo` you installed on the command line is not updated by
it. If the configured port is taken by another program, the app uses a temporary one that only this computer can reach.

**Server, or without the app.** The `coocoo` binary exists for Linux (x86_64, aarch64) and macOS:

```sh
curl -fsSL https://coocoo.dev/install.sh | sh
```

The script downloads the binary of the latest release to `~/.local/bin` and does nothing else. Run it again to update.
`| COOCOO_VERSION=v0.33.0 sh` takes a certain release, `COOCOO_INSTALL_DIR` another directory. `coocoo serve` then runs in
the foreground. To keep it running after you log out, install it from the app over SSH (next section), which sets up a
service, or write your own. A systemd unit should have `KillMode=mixed` and `Delegate=yes`;
[ARCHITECTURE.md](ARCHITECTURE.md#omp-integration-the-only-harness) says why.

## Linking hosts

A client connects to one daemon, and that daemon links to the others, so one window or one phone shows them all. In *Hosts &
Settings → Add host*:

- **Link:** paste the server's connect link (`http://host:7421/#token=…`), from `coocoo pair` on it or from *Hosts &
  Settings* in its own interface.
- **SSH:** enter `user@server`. Coocoo opens a tunnel with your existing keys, fetches the token with `coocoo token` and
  keeps the tunnel alive. With *Install or update Coocoo on the remote host if needed* it installs `~/.local/bin/coocoo` when
  the server has none, and starts it as a systemd user service, or with `nohup` where that is not possible. The binary is a
  copy of the local one when system and architecture match, else the server downloads the release of the same version. An
  older version that is there already is not updated.
- **Direct URL:** the server's WebSocket address and token.

Linked hosts trust each other fully.

## Phone and other computers

Switch on *Hosts & Settings → Web & phone access → Allow access from other devices on your network*. It applies to one host,
changes `listen` in `config.toml` to `0.0.0.0:<port>` and takes effect at once; running agents keep running. Then it offers a
link with the access token and, with *QR code*, a code to scan, for the address in your network or that of Tailscale. It is the
same interface as in the app. On macOS the firewall may ask once to allow incoming connections.

Switching it off closes connections that came over the network. A host that your other hosts reach over the network cannot be
switched off from there; link it over SSH first. An address given with `--listen` cannot be changed in the interface.

The connection is plain HTTP: use it in a network you trust or over a VPN such as Tailscale. Browsers allow push notifications
only on pages loaded over HTTPS, so on a phone they need something in front of Coocoo that provides it.

## Command line

| Command | |
|---|---|
| `coocoo serve` | run the daemon in the foreground; `--listen <address>` overrides `config.toml` |
| `coocoo pair` | print links for other devices with token and QR code; `--address <host>` sets the host in the link |
| `coocoo token` | print the access token |
| `coocoo status` | say whether the daemon runs; exit status 1 when it does not |
| `coocoo version` | print the version |

`--home <dir>`, or the variable `COOCOO_HOME`, keeps configuration, data and cache under one directory, so several daemons can
share a computer. While the daemon listens only on `127.0.0.1`, `pair` says how to open it to other devices instead of
printing links. `COOCOO_LOG` sets the log level of `coocoo serve`.

## `config.toml`

Created on first run: `~/.config/coocoo/config.toml` on Linux, `~/Library/Application Support/coocoo/config.toml` on macOS,
`<dir>/config/config.toml` with `COOCOO_HOME`. Coocoo reads it when it starts and writes the whole file when you change a
setting, a host or the name in the interface: comments are lost then, so edit it while Coocoo is stopped.

```toml
name = "workstation"          # shown in the interface; at first the host's name
listen = "127.0.0.1:7421"     # "0.0.0.0:7421": reachable from other devices (the switch in the interface)
# hostId and token are generated on first run

[agents]
# ompPath = "/opt/omp/bin/omp"  # at first: omp on PATH, then ~/.local/bin and ~/.bun/bin
# defaultModel = "anthropic/claude-opus-5-6"  # for new agents; at first omp's own default
# defaultThinking = "high"    # likewise
extraArgs = []                # more arguments for omp
hibernateAfterSecs = 900      # 0 = never
restartGraceSecs = 60         # on a restart, how long running agents get to pause
freshContextTokens = 150000   # context size from which a new task should start fresh; 0 = never suggested
freshContextIdleSecs = 3600   # idle time after which that is the preselected choice

[browser]
# chromePath = "/usr/bin/chromium"
headless = true
idleShutdownSecs = 600        # 0 = never
maxFps = 12                   # of the live view; 0 = no limit
quality = 70                  # JPEG, for clients that do not ask for one (the interface always asks for 70)

[insights]
enabled = true                # the usage log behind Stats and Workflows
retentionDays = 365           # 0 = keep forever
```

Linked hosts stand in `[[peers]]` and are written by *Add host*.

## Usage log

Each host records what happens in Coocoo, in `<data dir>/events/` (`~/.local/share/coocoo/events/` on Linux): actions such as
creating, prompting or aborting an agent, card moves, commits, and which views, panels, dialogs and commands you use on which
kind of device. It never holds the text of prompts, arguments, file contents or paths. Switch it off or delete it under *Hosts
& Settings → Usage log*.

- **Where it goes.** It stays on the host and travels only over your own links. Agents can ask for the numbers with
  `coocoo_insights`, and what an agent reads goes to its model provider. That includes the Improver and the agent of *Analyze
  patterns*.
- **Stats** reads omp's own `~/.omp/stats.db`, after having omp bring it up to date. The details of the frustration signals
  show the text of prompts from there; those that came through the API are marked and counted apart.
- **Tool errors** by omp version come from omp's session files. Coocoo keeps only the files' paths and sizes, versions, call
  ids and a rough class per error, in `<data dir>/insights/tool-facts.json`.
- **How often you only agreed** to what an agent asked is counted anew from the chats each time. Agents that ask for it see
  short excerpts; nothing of it is stored.

## Project actions

A project can put its own buttons into Coocoo with `.coocoo/actions.toml` in its directory
([this repository has one](../.coocoo/actions.toml)). They appear as a button with a menu in the project's header (scope
`project` or `both`) and in the header of each of its agents (`agent` or `both`), and as “Run: …” in `⌘K`. The file is read
from the main checkout, also for agents in worktrees, and again on every change. Problems are listed in the menu with their
line. Agents can check the file with `coocoo_actions`.

```toml
[[action]]                # order = order in the menu
name    = "Dev server"    # required; id defaults to its slug ("dev-server")
icon    = "server"        # play, server, test-tube, terminal, rocket, globe, bug, package,
                          # database, wrench, refresh, message, external-link
scope   = "agent"         # project | agent | both (default)
default = true            # the button's one-click action (else the first)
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
scope  = "agent"
url    = "http://localhost:5173"   # loopback: the agent's browser panel, else the system browser
target = "browser"                 # optional: browser | external
```

- **`run`** starts `$SHELL -lc '<command>'` in a terminal of its own on the project's host: in the project's directory or in
  the agent's (its worktree). It gets `COOCOO_PROJECT_DIR`, `COOCOO_WORKDIR` and `COOCOO_ACTION`. There is one run per action
  and directory; different worktrees run side by side, so pick ports per worktree yourself. While it runs, the button shows its
  terminal. Afterwards exit code and output stay there until you restart or close it. Stop hangs up the process group, so keep
  servers in the foreground. It needs a Linux or macOS host.
- **`prompt`** goes to the agent, after its current turn if it is working. In the project's header it starts a new agent with
  that prompt.
- **`url`** opens in the agent's browser panel when it points to this computer, else in the system browser; from the project's
  header always in the system browser.

## Project personas

A project can be the home of an assistant (a voice assistant, a chat bot) with `.coocoo/persona.toml` in its directory. Coocoo
shows the avatar and the persona's name instead of the project's icon and name, and `keepAwake` keeps its agents running.
Everything else is for the assistant's own software, which reads it with `projects.get` (`Project.persona`) and
`projects.personaAvatar`. The file is read again on every change; problems are in `Project.personaErrors` with their line.

```toml
name      = "Orlando"            # required
avatar    = "orlando.png"        # relative to .coocoo/; png, jpg or webp, at most 1 MiB
color     = "#3A7BD5"            # #RRGGBB
voice     = "de-DE-Florian"      # passed through as is
wakeWord  = "Hey Orlando"
keepAwake = true                 # default false

language = "de"                  # any other key is passed through in `extra`
```

With `keepAwake = true`, agents in the project's directory are not hibernated for being idle; those in its worktrees still are,
and *Hibernate* in an agent's menu still works.

The agent in the project's directory can manage the helpers it started on the same host, in whatever project they work: it gets
`coocoo_agent_archive` and `coocoo_agent_delete` (when Coocoo asks you first is under
[Tidying up](COORDINATORS.md#tidying-up)), `coocoo_models`, and the tools to answer their questions or pass them on to you. Such
a project gets no coordinator by itself.

An assistant that begins its day in a fresh session of the same chat can leave out Coocoo's handoff note (`agents.prompt` with
`context: "fresh"` and `handoff: "none"`) and bring its own memory. `AgentSummary.sessionCut` tells its apps where in the chat
the day begins.

## Known limitations

- **Access.** Each daemon has one shared token. There are no tokens per device, and no way to lock out a single device.
- **Encryption.** Direct links between hosts and the web interface are plain `ws://` and `http://`, and a secret you enter for
  an agent on another host travels the same way. Use a LAN you trust, a VPN (Tailscale, WireGuard), or link over SSH. Coocoo
  cannot link to a host over `wss://` or `https://`.
- **Push notifications** on a phone need HTTPS, which Coocoo does not provide itself.
- **Agents are not sandboxed.** They run as your user.
- **Secrets** rely on behaviour of omp that is not a documented contract: which variables it masks, the minimum of 8 characters,
  and that it loads secrets only when a session starts, which is why Coocoo restarts an agent after a new secret. An update of
  omp can change that.
- **Linux and macOS** are in daily use. **Windows:** the app is built with every release, but nobody has tried it by hand.
  Terminals and `run` actions do not work on a Windows host, board commands need `sh`, and there is no `coocoo` binary for the
  command line.
- **Linking over SSH** has been tried against an `sshd` in a container; the computers in daily use are linked directly.
  Installing that way needs `curl` or `wget` on the server when the local binary does not fit there, and always from the desktop
  app, which contains no `coocoo` binary.
- **Worktrees and dev servers.** A dev server that runs from the main checkout does not show what an agent changed in its
  worktree. The agent has to start its own.
- **omp versions.** The client follows omp 19.8.6. What it does not know of newer versions it ignores.
