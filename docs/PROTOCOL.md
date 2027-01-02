# Coocoo wire protocol (v1)

One WebSocket per client at `ws://<host>:<port>/ws?token=<token>`. Text frames, one JSON object each.
A bad token is refused with HTTP 401 before the upgrade. `&scope=local` starts the connection in
`system.subscribe {scope:"local"}` mode (used by peer links, so no relayed event can loop back).
Envelope types live in `crates/coocoo-proto/src/wire.rs`; payload types in `types.rs`; the UI
mirrors both in `ui/src/lib/protocol.ts`. All JSON is camelCase.

```text
client → daemon   {"id": 7, "method": "agents.create", "params": {...}, "host": "<hostId>"?}
daemon → client   {"id": 7, "result": ...}
                  {"id": 7, "error": {"code": "not_found", "message": "agent abc not found"}}
daemon → client   {"event": "agent.updated", "host": "<origin hostId>", "data": {...}}
```

- `host` omitted (or equal to the home daemon id) → handled by the daemon the client is connected to.
  Any other known host id → forwarded over that peer link (one hop; peers never forward further).
  Unknown host → `not_found`; known but offline → `unavailable`.
- Requests of one connection are answered as they are done, in any order (only `agents.prompt` to the
  same agent keeps its order). At most 16 of those that wait for git (`git.*`, `projects.refresh`)
  run at a time; further ones wait in line without holding up other requests.
- Every event carries its origin `host`; the home daemon relays peer events unchanged, so a client
  connected to one daemon sees the whole fleet. `host.updated`/`host.removed` describe the home
  daemon's view of its fleet and are never relayed further. A `system.resync` with a peer's `host`
  means the link to that peer lagged: refetch that host's state.
- `browser.watch`/`browser.unwatch`/`stats.watch` addressed to a peer are reference-counted by the
  home daemon: several clients share one remote stream, which stops when the last one leaves or
  disconnects, and is re-established after a reconnect. `terminal.attach`/`terminal.detach` are
  counted the same way per terminal; after a reconnect clients re-attach themselves (output sent
  while the link was down is only in the scrollback).
- Error codes: `invalid_params`, `not_found`, `unknown_method`, `conflict`, `nothing_to_commit`
  (`git.commit` only), `unauthorized`, `unavailable`, `forbidden`, `internal`. `conflict` covers many
  causes (every failed git command among them), so never read one particular cause into it.
- HTTP (same port): `GET /api/health` (no auth, CORS `*`) → `{ok, hostId, name, version}`; `GET /api/picture`
  (next point); static UI at `/` (web/phone access, SPA fallback to `index.html`); the
  OpenAI-compatible agent API (below).
- `GET /api/picture?host=&method=&params=&width=&version=` with `Authorization: Bearer <token>` → the bytes of a picture.
  `method` is one of `feed.image`, `pages.image`, `needs.picture`, `agents.image`, `boards.cardImage`,
  `boards.attachment` (pictures only), `params` its parameters as JSON, `host` as on the WebSocket: the daemon asks that
  host with the same method, so an older one works too. `width`: a copy at most so many pixels wide, as JPEG (PNG when it
  is see-through), made by the daemon asked; the picture as it is when that is smaller, moves or is a drawing. `version`
  only tells apart what has the same name one after the other: answers may be kept for good (`private, immutable`).
  Errors are shaped as those of the OpenAI-compatible API: 400, 401, 404, 503 (host offline). No CORS: a client of another
  origin (the desktop app) uses the methods. Why not the WebSocket: there one large answer holds up all after it.
- CDP discovery: each browser profile gets its own loopback listener (`browser.cdpEndpoint`), whose
  root serves `GET /json/version`, `/json/list`, `/json`, `/json/protocol` (loopback `Host` header
  only, else 403; no token) → Chrome's discovery JSON unchanged, launching that profile's Chromium
  on demand; errors are `{code, message}` with 404/503/500. A dedicated root is required because
  puppeteer resolves discovery as `new URL('/json/version', cdpUrl)`, dropping any path.

## Methods

Params marked `?` are optional. Return types refer to `types.rs`.

### system / hosts / stats — `coocoo-core`
| Method | Params | Result |
|---|---|---|
| `system.hello` | `{ client?: { id, device: "desktop" \| "phone" \| "browser" } }` | `{ protocol: u32, host: HostInfo, hosts: HostInfo[] }` (`hosts` = local + peers). `client` names the client installation (random id) and device kind for the usage log's actor of this connection's requests |
| `system.subscribe` | `{ scope: "all" \| "local", host? }` | `{}` — peer links use `local` (only events originating on this daemon) and name their own daemon's id in `host`: whatever the link asks for counts as coming from that host (see `fleet`). `invalid_params` when it is this daemon's own id |
| `system.network` | `{ allowNetwork?: bool, force?: bool }` (per host) | `NetworkInfo`: `{ bound, configured, allowNetwork, overridden?: "commandLine" \| "fallback", connection: "local" \| "network" \| "fleetLink", networkLinks, links: { host, kind: "lan" \| "tailscale" \| "other", interface?, proven, url, qrSvg? }[] }`. Without params it only reports. `allowNetwork` moves the listener to `0.0.0.0:<port>` (`[::]` for IPv6) or back to loopback at once, same port, keeping open connections that the new address still accepts (others are closed), and stores `listen` in `config.toml`. `conflict` when `--listen` set the address (`overridden: "commandLine"`), the port is taken, or switching off would cut the asking client's connection or `networkLinks` fleet links of other daemons that came over the network (repeat with `force: true`); `forbidden` when the request arrives over a fleet link that came over the network (switching off would cut it). In the desktop app's fallback (configured port busy, temporary loopback port) only `listen` is stored. `links`: pairing links for other devices, empty while loopback-only; the address the asking client used first (`proven`), then private LAN IPv4 (default route first), Tailscale (MagicDNS name, then addresses), other; bridges and link-local addresses only when nothing else exists. `qrSvg` is a QR code of `url` |
| `system.ping` | – | `{}` — a sign of life that takes no work. A client whose request waits long asks it to tell slow answers from a slow request (older daemons: `unknown_method`, which is an answer too), and whether a connection on which nothing comes is still there |
| `hosts.list` | – | `HostInfo[]` |
| `hosts.add` | `{ kind: "direct", url, token?, name? }` or `{ kind: "ssh", target: "user@host", sshPort?, remotePort? (7421), token?, install?: bool, name? }` | `HostInfo` — connects first and fails (`unavailable`, with the reason) if the host cannot be reached; `conflict` if already in the fleet. `url`: `ws://host:port`, `host[:port]`, or a pairing link `http://host:port/#token=…` (then `token` may be omitted). SSH without `token` runs `coocoo token` remotely; `install` copies this `coocoo` binary to `~/.local/bin` when missing (same OS/arch) and starts it (lingering systemd user unit, else `nohup`) |
| `hosts.remove` | `{ id }` | `{}` |
| `hosts.rename` | `{ id, name }` | `HostInfo` (`id` = local renames this daemon) |
| `stats.watch` | `{ enabled: bool }` | `{}` — while ≥1 connection watches, `host.stats` every 2 s |
| `stats.get` | – | `HostStats` — `top`: the programs that use the CPUs most, at most five: `{ name, count (processes), cpu (percent of one core), key? }[]`; `key`: under which entry of `procs` they run, when Coocoo started them |
| `stats.history` | – | `LoadHistory` = `{ cpuCount, memTotal, hours: { hour (since the Unix epoch), samples, load (5-minute average), memFree }[] }`, oldest first — the averages of up to 14 days, always recorded: a sample every 5 minutes of the load average and the memory, no list of processes; `<data_dir>/load.json` (≤ about 25 KB) is written once an hour. An hour without an entry: the daemon was off or the machine asleep |

### push — `coocoo-core` (Web Push)
| Method | Params | Result |
|---|---|---|
| `push.state` | – | `{ vapidPublicKey: String }` — this daemon's VAPID public key (uncompressed point, base64url) for `PushManager.subscribe` |
| `push.subscribe` | `{ endpoint, keys: { p256dh, auth }, clientId, device?, prefs?, deviceKey? }` | `{}` — registers this device's push subscription (re-registering refreshes `lastSeen` and replaces the same endpoint). `deviceKey` (≤ 64 characters): the same id on every daemon the device registers with, where its browser can tell (the web UI keeps it in a cookie of the widest domain the browser accepts). `invalid_params` when `endpoint` is not an https push-service URL |
| `push.unsubscribe` | `{ endpoint }` | `{}` |
| `push.test` | `{ endpoint }` | `{}` once the push service has taken it — a test message to this registered device alone, also while it is visible and whatever its `prefs`. Errors say why in words for the user: `not_found` (not registered), `unavailable` (the push service refused it, forgot the device or cannot be reached) |
| `push.setPrefs` | `{ clientId, prefs: { needsYou?, finished?, agentNames?, atOnce?, morningAt?, timeZone? } }` | `{}` — what the device wants pushed; a field that is missing stays (at first: the three switches on, `atOnce` false, `morningAt` `"08:00"`, the host's time zone). `needsYou`: `ask`/`secret` requests and entries of “Needs you”; `finished`: turn finished/failed; `agentNames`: whether agent titles may appear on the lock screen (privacy mode omits them); `atOnce`: no morning message (see below), and neither with a `morningAt` that is not `HH:MM`; `timeZone`: IANA name |
| `push.poll` | `{ clientId, device?, prefs?, deviceKey?, held?: host id[] }` | `{ hold: bool, message: { title, body, hash, tag, always } \| null }` — a running client asks about every minute. `hold`: finished turns wait for the morning message; `held`: hosts whose finished turns the client held back since it last asked. A client without a push subscription shows its notifications itself: it is registered by this call and gets its morning message here, once. The desktop app's shell asks as `desktop-app` |
| `push.open` | `{ today: "YYYY-MM-DD", until }` | `{ kind: "urgent" \| "waiting" \| "due" \| "decision" \| "todo" \| "finished", agent, ts, same? }[]` — what is open for the user on this host on that day, which ends at `until` (Unix ms), for a linked host's morning message. `agent`: title; items with the same `same` are one thing |
| `push.covered` | `{ deviceKey, day, hosts, needsYou, finished }` | `{}` — a linked host's morning message of that day, with everything of `hosts`, reached the device: this host sends it none, unless it is linked to further hosts or the device wants more from it |
| `push.reminded` | `{ since }` | `Need[]` — open entries the user was reminded of since then, for a linked host that was not there |
| `push.pushes` | `{ deviceKey, kind: "needs_you" \| "urgent" \| "due" \| "failed" \| "finished" \| "paused" \| "resumed" }` | `bool` — whether this host itself pushes that at once to the device: a linked host then does not |
| `push.devices` | – | `{ clientId, device, prefs, itself, createdAt, lastSeen }[]` — registered devices, `itself`: without a push subscription (`push.poll`) (endpoints and keys never leave the daemon) |
| `push.ack` | `{ clientId, visible: bool }` | `{}` — presence: while a client of `clientId` is visible, this daemon pushes nothing to its subscriptions (the tab already shows it), except the morning message. Clients repeat `visible: true` every 30 s; after 90 s without it they count as gone |

Push delivery: each daemon pushes the events of its own agents and of the hosts it is linked to, as a subscription takes only messages signed with the key of the daemon it was made with (`agent.request` → "Agent needs you"; `agent.updated` with `unread` and no open request → "Agent failed", or "Ready for review" for devices without a morning message; `needs.updated` with `remind` → "Due at 18:00"; `needs.updated` with `alert` → "Urgent: needs you now" with the project's name, for devices with `needsYou`; `quota.updated` → one message about a provider's limit, its end in the device's time and who is paused, for devices with `finished`, replaced silently when work goes on). An ended turn is pushed once until it is read. A device registered with several linked daemons gets every event once if they share its `deviceKey` (`push.pushes`), else, or when a host does not know `push.pushes`, once per daemon. A dialog passed on to another chat is pushed once, with the original, unless the asking host is not linked. What happens while a link is down is not pushed later; it is in the morning message. Payloads carry only the notification title, the agent title (per `agentNames`) and the deep link — never transcript text. A push service answering `404`/`410` prunes the subscription; devices unseen for 90 days are swept every 6 h. The client needs HTTPS and a service worker (`/sw.js`); iOS additionally requires the Home Screen install (the settings view explains this case).

Morning message: once a day, from `morningAt` in the device's `timeZone`, one notification says what is open on the daemon's own and the linked hosts (`push.open`): how many of what, with `agentNames` the titles of the first two agents, and which hosts are missing. Hosts that are away are named; of hosts that do not know `push.open` only the agents count (`agents.list`), and they are named, too. It opens the overview. Nothing open: no message.
- The daemon that holds finished turns back for a device sends the message to it, so nothing depends on another host. What was held back before the user chose `atOnce` still comes with one last message.
- A device registered with several linked daemons gets one: whoever sent it tells the hosts it covers (`push.covered`). A daemon another one is linked to gives way to it (linked both ways: to the smaller host id) for 2 minutes, then it sends its own. Without a common `deviceKey` each daemon sends one.
- While a linked host is not connected, the message waits up to 2 minutes for it (after a start the links are only being made).
- The day is stored as settled once the push service has taken the message (else it is tried again every 5 minutes). So it comes late rather than never after a restart, and not again when the clock is set back. A `morningAt` later on the same day makes it come that day.

### projects / git / fs — `coocoo-workspace`
| Method | Params | Result |
|---|---|---|
| `projects.list` | – | `Project[]` |
| `projects.get` | `{ id }` | `Project` |
| `projects.add` | `{ path, name?, create?: bool, cloneUrl? }` | `Project` (directory must exist; git optional). `create`: make `path` as a new directory first (`conflict` if it exists). `cloneUrl`: `git clone` it into `path` first (`path` must not exist or be empty; up to 600 s). Both create missing parents. A project new to the host gets a coordinator (see `coordinators`) |
| `projects.update` | `{ id, name?, devUrls? }` | `Project` |
| `projects.setPath` | `{ id, path }` | `FolderChange` = `{ project, coordinatorMoved: bool, rules: "none" \| "copied" \| "kept" }` — gives the project another existing folder, see below. `not_found`/`invalid_params` as for `projects.add`; `conflict` when another project has the folder or the coordinator is in a turn. The folder it has already: no change. Older daemons answer `unknown_method` (which is why it is not a field of `projects.update`) |
| `projects.remove` | `{ id }` | `{}` (never touches files) |
| `projects.refresh` | `{ id }` | `Project` (recomputes `git`, `icon`, `actions` and `persona`; it waits for git, unlike `projects.list`/`projects.get`, which answer with what is known. Calls that come while one is under way share the next one. When git cannot run, what was known stays) |
| `projects.icon` | `{ id }` | `{ mime, data: base64 }` — the file named by `Project.icon` (`not_found` without one). `icon` is picked from the project's favicon/app icon/logo at the usual places (root, `public/`, `public/icons/`, `static/`, `static/icons/`, `app/`, `src/app/`, `assets/`, `assets/icons/`, `src/assets/`, `src/assets/icons/`, `src/`, `web/`, `web/icons/`, `src-tauri/icons/`, Android `[app/]src/main/res/mipmap-xxxhdpi/` (`ic_launcher`), `resources/`, `Resources/`, `Bundle/`, `build/`, `.github/`, `docs/`), below the root and, ranked after it, below each top-level directory (monorepos; hidden ones, `node_modules`, `target`, `vendor`, `dist`, `build`, `Pods`, `DerivedData` and git repositories of their own, i.e. with a `.git` directory, skipped; submodules are searched): icons before logos, SVG before PNG before WebP before ICO before macOS `.icns`, ≤ 512 KiB. `.icns` files (≤ 32 MiB) count with any name, ranked after `logo`, and only when they hold a PNG (old bitmap and JPEG 2000 entries are ignored). Without any of these, the `AppIcon.appiconset` (else another `*.appiconset`) of the shallowest Xcode asset catalog `*.xcassets` up to four directories below the root is used (breadth first, at most 128 directories read; hidden ones, those skipped above and bundles such as `*.xcodeproj` not entered): of the PNGs its `Contents.json` names without `appearances` (no dark/tinted variants), the smallest of at least 128 px, else the largest. For `.icns` files and asset catalog icons `mime` is `image/png`: the embedded or catalog PNG (≤ 4 MiB, ≤ 2048 px), scaled down to 128 px when it is larger than 256 px or 512 KiB. Re-detected on every git refresh |
| `projects.personaAvatar` | `{ id }` | `{ mime, data: base64 }` — the image named by the persona's `avatar` (`image/png`, `image/jpeg` or `image/webp`, ≤ 1 MiB); `not_found` without `Project.persona.hasAvatar` |

**Changing a project's folder** (`projects.setPath`) keeps the project with everything stored under its
id: name, dev URLs, board, schedules, secrets, agents, coordinator settings. `git`, `icon`,
`actions`, `persona` and the file watches are those of the new folder when the call returns.
- The coordinator's agent moves along (also a switched-off one, unless archived): `projectPath` and
  the agent's `cwd` change, its chat stays. omp resumes a session in the directory it was started in
  whatever `--cwd` says, so the agent continues with its next prompt in a fresh session with a
  handoff note (usage-log `context.fresh` with trigger `folder`), which `agents.keepContext` cannot
  take back. While it is `starting`, `running` or `waiting`, or its subagents run, the call is
  refused with `conflict` and changes nothing.
- `.coocoo/coordinator.md` is copied when the new folder has none (`copied`); different rules there
  are kept and count (`kept`; `none`: nothing to copy, or the same text). Nothing is deleted or
  changed in the old folder, and nothing else is copied: `actions.toml`, `persona.toml` and files
  secrets were written into belong to the old folder.
- Other agents keep their `cwd` and worktrees. A worktree of the old folder's repository can still
  be removed (`git.worktreeRemove`, `agents.delete`); the other methods with `projectId` and `path`
  refuse it with `conflict`.

`Project.git` (`GitInfo`) describes the main checkout (`branch`, `head`, `upstream`, `ahead`/`behind`
against it, `changed`, `lastCommit`) plus `fetchedAt` (newest `FETCH_HEAD` mtime over all
worktrees, Unix ms; absent when never fetched: the upstream counts are as old as that) and
`worktrees: Worktree[]`. Each `Worktree` has `path`, `branch` (absent on a detached HEAD), short
`head`, `isMain`, `changed`, `upstream`/`ahead`/`behind` of its branch, `upstreamGone` (the upstream
is configured but its remote branch was deleted and pruned by a fetch; `ahead`/`behind` are 0 then),
`conflicts` (unmerged paths), `operation` (`merge` \| `rebase` \| `cherryPick` \| `revert` \|
`bisect` in progress) and, for linked worktrees on a branch, `baseAhead`/`baseBehind` against the
main worktree's branch (the target of `git.merge`) plus `changesInBase`: the branch has commits
ahead, but all their changes are in the base already (same tree, or `git merge-tree --write-tree`
of base and HEAD yields the base's tree, git ≥ 2.38), as after a squash or rebase merge. It is
recomputed when a watched git file changes (HEAD, index, refs, `FETCH_HEAD` of every worktree),
after each agent turn and on `projects.refresh`, which the UI calls when the git popover opens:
edits in a working tree touch no git file, so `changed` is otherwise only as new as the last of
these. Coocoo itself never fetches.

`GitInfo.remote` is the default remote for pushing a branch without upstream (`origin`, else the
only remote; absent when there is none or it is ambiguous). When its URL points to github.com,
`GitInfo.github` is `{ repo: "owner/name", remote, gh: "unknown" \| "ready" \| "missing" \| "loggedOut", mergeMethods: ("squash" \| "merge" \| "rebase")[], deleteBranchOnMerge }`.
Pull requests go through the `gh` CLI (`GH_PROMPT_DISABLED=1`, always with `--repo`); `gh`'s state
is checked on the first pull request call of the daemon and again after a failed `gh` call, the
repository settings (`gh repo view`) once per repository. A linked worktree's branch carries its
pull request as `Worktree.pullRequest` (`PullRequestInfo`: `number`, `url`, `title`, `state`
open/closed/merged — an open one before older ones, PRs from forks ignored —, `draft`, `base`, `headSha` (the PR's head commit),
`checks: { total, passed, failed, pending, failing: [{ name, url? }] }`, `review?` approved /
changesRequested / reviewRequired, `mergeState` = GitHub's `mergeStateStatus`, `fetchedAt`) and
`Worktree.prCheckedAt` (last lookup, also when there is none). The daemon caches it and looks it up
only after `git.push`, `git.prCreate`, `git.prMerge`, `git.fetch` (all linked worktrees with an
upstream, ≤ 8 in parallel) and `git.prStatus` — never on watcher or turn refreshes. The UI calls
`git.prStatus` when the git popover opens and the status is older than 60 s.

| Method | Params | Result |
|---|---|---|
| `git.diff` | `{ cwd, base? }` | `DiffResult` — working tree (incl. untracked) vs `HEAD`, or vs `merge-base(base, HEAD)` when `base` is given |
| `git.diffStat` | `{ cwd, base? }` | `DiffStat` — same comparison as `git.diff`, counts only |
| `git.log` | `{ cwd, limit? (20) }` | `CommitInfo[]` |
| `git.commit` | `{ cwd, message }` | `CommitInfo` — stages everything (`git add -A`) then commits. `nothing_to_commit` when there is no change (up to 0.25 `conflict`); `conflict` with git's message when git fails (a hook refuses, the index is locked, a repository git cannot read); `invalid_params` outside a repository |
| `git.merge` | `{ projectId, branch, path? }` | `{ ok: bool, output: String }` — merges `branch` into the project's checked-out branch (no fast-forward commit message prompt; aborts and reports on conflict). `path`: the worktree that has the branch; `conflict` when it belongs to another repository |
| `git.fetch` | `{ projectId }` | `{ ok: bool, output: String }` — `git fetch --all --prune --no-auto-gc` in the project's checkout, at most 60 s; never prompts (ssh runs with `BatchMode=yes` unless `GIT_SSH`/`GIT_SSH_COMMAND`/`core.sshCommand` is set), so missing credentials fail with git's message |
| `git.fastForward` | `{ projectId, path }` | `{ ok: bool, output: String }` — `git merge --ff-only @{upstream}` in the project's worktree at `path`, using the last fetch; `conflict` when the branch has no upstream (or it is gone), has commits of its own, or the tree has uncommitted files |
| `git.resetToBase` | `{ projectId, path }` | `{ ok: bool, output: String }` — `git reset --keep <base>` in the linked worktree at `path` (base = the main worktree's branch), then `git branch --unset-upstream` when the upstream is gone. `conflict` on a detached HEAD, with uncommitted files, conflicts or an operation in progress, or when the branch has changes not in the base (`baseAhead` > 0 without `changesInBase`) |
| `git.push` | `{ projectId, path }` | `{ ok: bool, output: String, rejected: bool }` — pushes the branch checked out in the worktree containing `path`: to its upstream, or without one with `-u` to `<remote>/<branch>` (`GitInfo.remote`). Never forces; `rejected` = refused as non-fast-forward. Same environment and 60 s limit as `git.fetch`. `conflict` on a detached HEAD or without a remote |
| `git.outgoing` | `{ projectId, path }` | `CommitInfo[]` (newest first, ≤ 200) — what `git.push` would send: `@{upstream}..HEAD`, else the commits no branch of the remote has |
| `git.change` | `{ projectId, cwd, commit? }` | `{ commit, branch?, main, dirty }` — what a worktree of the project has checked out (or `commit`), whether that is the main branch, and whether anything is not committed |
| `git.pin` | `{ projectId, id, commit? }` | `{}` — keeps a commit by a ref `refs/coocoo/feed/<id>`; without `commit` lets go of it |
| `git.landed` | `{ projectId, changes: { id, commit, branch?, pr?, since, landed? }[], target?, releases? }` | `Landing[]` = `{ id, commit? (what brought it into the main branch, or into the commit `target`), reverted, mergedAt?, pr?, dropped (its pull request was closed), release?: { version, url } }` — fetches the main branch first; see `feed` |
| `git.releases` | `{ projectId }` | `{ git, remote?, github?, latest?: { version, at } }` — the latest release on GitHub that is no pre-release; an error when GitHub cannot be asked |
| `git.prCreate` | `{ projectId, path, title, body?, draft?: bool, base? }` | `PullRequestInfo` — pushes first when the branch has no upstream (or it is gone) or unpushed commits, then `gh pr create --base <base> --head <branch>` (body via stdin); `base` defaults to the main worktree's branch. `unavailable` without a usable `gh`, `conflict` when the remote is not on GitHub, the push fails or `gh` refuses (e.g. a PR exists already) |
| `git.prStatus` | `{ projectId, path }` | `PullRequestInfo \| null` — looks the branch's pull request up now (`gh pr list --head <branch> --state all`) and emits `project.updated` with it |
| `git.prState` | `{ url }` | `{ state: "open" \| "closed" \| "merged", mergeable: "mergeable" \| "conflicting" \| "unknown", head }` — of any GitHub pull request `gh` can read; `unknown`: GitHub is still working it out, `head`: the commit its branch is at; `unavailable` without `gh` or its login. Up to 0.32 only `state` |
| `git.conflicts` | `{ projectId, paths? }` | `{ base, branches: { path, inBase?, uncommitted?, withBase: file[], with: { path, files }[], shares: path[], incomplete? }[] }` — how the branches of the linked worktrees (at `paths`, default all) collide when merged, replayed with `git merge-tree --write-tree`. `base` is the branch of the project's folder, or its upstream when that is only further on. `withBase`: files that conflict with it; `with`: other branches it conflicts with, without what one of them has to settle with the base; `shares`: worktrees whose branches have commits of this one that the base lacks (after a squash merge of one the other conflicts); `inBase`: everything is in there already; `uncommitted`: files with changes that are not committed and so not compared; `incomplete`: git could not compare all pairs. Two branches are compared when they change a common file. A branch git can tell nothing about is missing, with git < 2.38 all of them: that never means “no conflicts”. Computed on request only and kept by commits; `unavailable` after 25 s, the next request goes on from there. `unknown_method` up to 0.32 |
| `git.prMerge` | `{ projectId, path, method: "squash" \| "merge" \| "rebase", deleteBranch?: bool }` | `{ ok: bool, output: String }` — `gh pr merge <n> --<method>` for the branch's open pull request (never `--admin`, `--auto` or `-d`, which would switch branches in the worktree); then optionally `git push <remote> --delete <branch>`, then `git.fetch`. A merged PR makes the worktree removable in the UI even when a squash merge left it "ahead" |
| `git.worktreeCreate` | `{ projectId, branch?, base? }` | `WorktreeRef` — new branch (default `coocoo/<id>`) from `base` (default current branch) under `<data_dir>/worktrees/<project-name>-<project-id>/<branch-slug>` |
| `git.worktreeRemove` | `{ projectId, path, deleteBranch?: bool }` | `{}` |
| `fs.list` | `{ path?, hidden?: bool }` (default home) | `{ path, parent?, entries: FsEntry[] }` — directories first; dot entries only with `hidden`. `FsEntry`: `name`, `path`, `isDir`, `isGit`, `size?` (files), `modified?` (Unix ms) |
| `fs.read` | `{ path, offset? (0), length? (4 MiB, at most) }` | `{ data: base64, size }` — up to `length` bytes from `offset` (empty at or past the end); `size` is the whole file now, so a client reading in chunks sees a file that changed meanwhile. `invalid_params` for a directory |
| `fs.upload` | `{ path, root?, offset, data: base64 (≤ 4 MiB decoded), done?: bool, overwrite?: bool }` | `{ size }` (bytes so far) — chunks go to the hidden partial file `.<name>.coocoo-upload` next to `path` (offset 0 starts it anew); `done` renames it to `path`, keeping the permissions of a file it replaces. `conflict` when `path` is a directory, exists without `overwrite` (checked at offset 0 and again with `done`), or `offset` is not the partial file's length (a chunk got lost). With `root` (an absolute directory), `path` is `<root>/<name>` or, for the files of a folder, `<root>/<folder>/…/<name>`, always with `/` between the names: folders missing below `root` are created, `invalid_params` for anything that is not a plain name (`..`, empty), `conflict` for a folder that is a file or a link. A link in place of the partial file or of `path` is replaced, never followed. Daemons up to 0.30 ignore `root`: a file in a folder that is missing fails with `not_found` |
| `fs.uploadCancel` | `{ path, root? }` | `{}` — removes the partial file of an upload that is given up |

Files move over the WebSocket in chunks rather than over HTTP, so a peer's files transfer through the home daemon like every other call. The UI's *Files* tab (agent side panel) uses 2 MiB chunks, one call at a time, and stays below the agent's directory. The UI takes files of any type; it announces how many files a folder has and how big they are, and refuses one with more than 2,000 files or 2 GB. Nothing uploaded is unpacked, run or displayed.

### terminal — `coocoo-workspace` (Linux/macOS hosts)
A terminal is a login shell (`$SHELL -l`, else `/bin/sh`, with `TERM=xterm-256color`) on a pty, or
the run of a project action (`actions.run`: `$SHELL -lc <command>`). A shell keeps running while
nobody is attached and ends when it exits or on `terminal.kill`. An action run carries
`TerminalInfo.action` (`{ projectId, actionId, name, base }`) and stays listed after its process
ended, with `exitedAt` and `exitCode` (absent after a signal) and its scrollback, until it is
restarted or closed. Opening and ending are broadcast (`terminal.updated` / `terminal.removed`).

| Method | Params | Result |
|---|---|---|
| `terminal.list` | – | `TerminalInfo[]` (oldest first) |
| `terminal.open` | `{ cwd, cols? (80), rows? (24) }` | `TerminalInfo` — `cwd` must be a directory; does not attach |
| `terminal.attach` | `{ id, cols?, rows? }` | `{ data: String }` — the recent output (≤ 256 KiB); this connection then receives `terminal.output`/`terminal.exit` until `terminal.detach` or disconnect. Output may arrive before this reply: apply it after `data` |
| `terminal.detach` | `{ id }` | `{}` — the process keeps running |
| `terminal.input` | `{ id, data, report? }` | `{}` — keystrokes/paste as UTF-8 text (≤ 256 KiB); `conflict` once the process ended. A connection's requests run concurrently, so a client keeps its input in order by sending the next `terminal.input` only after the reply (the UI sends what piled up meanwhile as one). `report: true` marks the viewer's terminal answering a query of the program (cursor position, colours, device attributes): every attached viewer answers, so only one viewer's replies pass — the connection that last sent input without `report`, or while it is not attached, the attached one with the lowest connection id; a daemon forwarding to a peer applies the same rule among its own connections. The others are dropped with `{}`. Clients send no replies to queries in replayed scrollback |
| `terminal.resize` | `{ id, cols, rows }` | `{}` — last resize wins when several clients are attached |
| `terminal.kill` | `{ id }` | `{}` — SIGHUP to the process group (no-op once it ended) |
| `terminal.close` | `{ id }` | `{}` — removes an ended action run; a running one is hung up and removed when it ends |

### actions — `coocoo-workspace`
A project declares actions in `.coocoo/actions.toml` in its directory (the main checkout, also for
agents in worktrees; format in `CONFIGURATION.md`). The daemon parses the file when the project is added or
refreshed and when the file changes (watched non-recursively: the project directory filtered to
`.coocoo`, and `.coocoo/` filtered to `actions.toml`, ~0.4 s debounce), and publishes the result as
`Project.actions: ProjectAction[]` (file order) and `Project.actionErrors: String[]`
(`actions.toml:LINE:COL – …`; invalid entries are skipped, a syntax error leaves no actions). Both
are runtime state, not stored in `projects.json`. A `ProjectAction` has `id`, `name`, `icon?`,
`scope` (`project` \| `agent` \| `both`), `default?`, `confirm?` and `kind`: `run` (`command`,
`cwd?`), `prompt` (`prompt`, `worktree?`) or `url` (`url`, `target?`: `browser` \| `external`).
Clients carry out `prompt` and `url` actions themselves (`agents.prompt`/`agents.create`,
`browser.open`); only `run` goes to the daemon.

| Method | Params | Result |
|---|---|---|
| `actions.run` | `{ projectId, actionId, cwd, cols?, rows? }` | `TerminalInfo` — starts the `run` action's command in a new terminal in `cwd` (the project directory, or an agent's directory inside it or one of its worktrees; else `invalid_params`) joined with the action's `cwd` (must exist there and stay inside). Env: `COOCOO_PROJECT_DIR` (main checkout), `COOCOO_WORKDIR` (`cwd`), `COOCOO_ACTION` (id). An earlier run of the same action for the same `cwd` is stopped first (SIGHUP, SIGKILL after 5 s) and removed; other directories run alongside. `TerminalInfo.action.base` is `cwd` as given |

### personas — `coocoo-workspace`
A project can be the home of an assistant: `.coocoo/persona.toml` in its directory (format in
`CONFIGURATION.md`) names it. Coocoo treats it as metadata — it shows the persona in the project and agent
lists and honors `keepAwake`, nothing else. The file is read and watched exactly like
`actions.toml` (same name-filtered watch on `.coocoo/`) and published as runtime state, not stored
in `projects.json`:

- `Project.persona?: Persona` — `{ name, color?, voice?, wakeWord?, keepAwake, hasAvatar, extra? }`.
  `name` is required (trimmed, ≤ 80 characters; without a valid one there is no persona). `color`
  is `#RRGGBB`; `voice` is passed through verbatim; `wakeWord` is trimmed; `keepAwake` defaults to
  `false`. `hasAvatar` is `true` when `avatar` (a `.png`, `.jpg`/`.jpeg` or `.webp` path relative to
  `.coocoo/`, never leaving it, symlinks included) names a non-empty file of at most 1 MiB; fetch
  it with `projects.personaAvatar`. Every other top-level key lands in `extra` as JSON (tables
  become objects, dates strings).
- `Project.personaErrors: String[]` (absent when empty) — `persona.toml:LINE:COL – …`. A key
  with a wrong type or value is dropped and reported, the rest stays; a syntax error or missing
  `name` leaves no persona.

`keepAwake = true`: the idle sweep (`agents.hibernateAfterSecs`) never hibernates agents of the
project that work in its directory (`AgentSummary.projectId` is the project and the agent has no
`worktree`); agents in its worktrees hibernate as usual. `agents.hibernate` still works. While some
agent is due for hibernation, the sweep reads the projects (`projects.list`) every 30 s; if that
fails, nothing hibernates in that round.

### agents — `coocoo-agents` (omp only)
| Method | Params | Result |
|---|---|---|
| `agents.list` | `{ projectId? }` | `AgentSummary[]` |
| `agents.get` | `{ id }` | `AgentDetail` |
| `agents.create` | `{ projectId?, cwd?, title?, prompt?, task?, images?: ImageInput[], worktree?: bool \| { branch?, base? }, model?, thinking?, parentId? }` | `AgentSummary` — one of `projectId`/`cwd` required; `images` go with the first prompt (alone when there is no `prompt`); `task` instead of `prompt` is what the first `agents.prompt` will say once its files are uploaded: it is not sent, but names agent and branch as `prompt` does; `unavailable` while the daemon drains for a restart. Without `branch` the worktree's branch is `coocoo/<words>-<first 4 chars of the agent id>`, the words picked by omp's `smol` model from the given title and the prompt (`omp -p --model @smol`, up to 20 s), e.g. `coocoo/fix-login-timeout-1a2b`; when that fails or answers no name, the words come from the title (given, else the prompt's first line; card agents: the card title), e.g. `coocoo/git-status-push-pr-1a2b`. Either way lowercase ASCII words (ä/ö/ü/ß transliterated), at most 40 chars; `coocoo/<agent id>` without a usable title |
| `agents.prompt` | `{ id, message, mode?: "auto" \| "steer" \| "aside" \| "followUp", images?: ImageInput[], context?: "keep" \| "auto" \| "fresh", handoff?: "auto" \| "none" }` | `{ queued? }` — `queued: true`: a follow-up of the turn the agent is in, which it reads once that ends; what happens to an accepted message is under “Delivery of messages” below. `context`: whether the prompt starts a new task in a fresh omp session, see “Fresh context” below (default `keep`); `handoff: "none"` starts that session without Coocoo's handoff note. `auto`: prompt when idle, follow-up when running; `steer` interrupts a running turn after its running tool call (the step's remaining tool calls are skipped); `aside` reaches it at the next step without interrupting or skipping anything (no queue chip); idle agents start a turn in every mode; wakes hibernated agents; `unavailable` while the daemon drains for a restart (running agents are asked to pause, see ARCHITECTURE.md). A message over 200 kB (any prompt the daemon sends, also the first one of `agents.create`) is saved in full to `<agent dir>/messages/<ms>.txt`; the agent gets the path with the first and last 4 kB, and a `notice` item says where it went |
| `agents.abort` | `{ id }` | `{}` — a paused agent (“Exhausted quota” below) stays where it is |
| `agents.resume` | `{ id }` | `AgentSummary` — lets a paused agent go on now, whatever is known of the limit; `conflict` when it is not paused |
| `agents.removeQueued` | `{ id, queue: "steering" \| "followUp", message }` | `{ removed }` — withdraws a queued steer or follow-up before the agent gets it; `message` is the entry's text as `AgentDetail.queuedSteering`/`queuedFollowUp` lists it. The first `AgentDetail.queuedLiveSteered` steering entries already reached the running model and cannot be removed. `removed: false` once it was delivered. Without a process it withdraws a message waiting for the next one |
| `agents.respond` | `{ id, requestId, response }` | `{}` — see `UiRequest` docs for `response` shapes; for a `secret` request only `{ cancelled: true }` (decline) is accepted, the value goes through `secrets.provide`; a copy passed on (`UiRequest.relay`, see `coordinators`) answers the original, also on a linked host (`relay.hostId`; `unavailable` while that is offline), first answer wins (an error once it was answered elsewhere). `forbidden` for agents, as is `secrets.provide` |
| `agents.timeline` | `{ id, before?: seq, limit? (200) }` | `TimelinePage` — a `user` item's `images` (`TimelineImage[]`: `name`, `mime`, `size`, `width?`, `height?`) are the message's images as the agent got them (omp scales them to at most 1568 px and usually re-encodes them as WebP); a `tool` item's `images` are the images of its result (browser screenshots, image files the agent read), likewise as the agent got them. A tool item that started subagents also carries the images their tool calls returned (`subagent`: its id, `toolCall`: the call's item id in `agents.subagentTimeline`, `title`: the call's intent or tool name), read from their session files (omp's blob store for `blob:sha256:` data) on each update of the item, so they arrive while the subagents run. Fetch each with `agents.image`. Items from before images were stored end in `[N image(s)]` (tool output: `[image]`) instead. An `assistant` item with `quiet` ends a stretch that needs nothing from the user, see “Quiet reports” |
| `agents.output` | `{ id }` | `{ status: AgentStatus, text: String?, requests: UiRequest[], paused? }` — full last assistant text, the agent's open dialogs and `AgentSummary.paused` |
| `agents.markRead` | `{ id }` | `{}` |
| `agents.rename` | `{ id, title }` | `AgentSummary`; the agent no longer titles itself (“Titles” below); a coordinator then keeps the title until the user wants another (see `coordinators`, “Its name”), and learns it at once in a turn, else in front of its next prompt (not shown in the chat) |
| `agents.pin` | `{ id, pinned: bool }` | `AgentSummary` — `pinnedAt` (Unix ms) set when pinned, cleared when unpinned; pinning a pinned agent keeps its `pinnedAt`. Clients list pinned agents first, oldest pin on top |
| `agents.setModel` | `{ id, model: "provider/id" }` | `AgentSummary` — an agent whose model refused its latest turn goes on with it (“Refusals” below); `conflict` when the chat is too long for that model then |
| `agents.setThinking` | `{ id, level }` | `AgentSummary` — `thinking` is the level omp really uses: one the model lacks becomes another (also after `agents.setModel`). Without a process it is taken as given until the next start |
| `agents.models` | – | `ModelInfo[]` — omp's model catalog, cached 10 min per host; after the omp binary changed (resolved path, mtime, size) the cache is dropped and only processes started from the new binary are asked. Clients fetch it again when a picker opens and when the host (re)connects |
| `agents.commands` | `{ id }` | `SlashCommand[]` — the agent's slash-command catalog from omp (`name`, `source` builtin/skill/extension/custom/mcp_prompt/file, `aliases`, `description`, `hint`, `subcommands`), as reported by its process; an agent that never ran one gets it from a throwaway omp in its directory. Builtins that make no sense through Coocoo are left out (`/move` alias `/cd`, `/wt`, `/pin`, `/unpin`, `/trace`, `/stats`, `/browser`, `/export`, `/dump`, `/share`) along with the subcommands `/session delete`, `/todo edit|copy|expand|collapse` and `/advisor configure|dump`; a list-style hint is rebuilt from the remaining subcommands. Sending `/name args` with `agents.prompt` runs the command (one of the left-out builtins is not sent to omp: the agent stays as it is and the timeline gets the `user` item plus an `error` item saying why; `/rename` also sets the agent's title): omp-local ones answer with a `command` timeline item (plain text) after an echoed `user` item; skills and custom commands start a turn |
| `agents.usage` | `{ provider, model? }` | `ProviderUsage` — the provider's subscription quota on this host from `omp usage --json --provider <provider>`: `windows` (one per window and quota pool, summed over all logged-in accounts: `used` in accounts' worth, earliest `resetsAt`; `name` labels a pool only some models draw from, such as an Anthropic tier, Codex Spark or an Antigravity counter like `Gemini`; `gating` marks the windows `model`, the model id within the provider, draws from) and per-account `limits` (`unit` percent/usd/tokens/…, `usedFraction`, `status`, `resetsAt`; a quota omp reports once per routing family is listed once). Empty for pay-per-token providers. Cached 60 s per provider; `unavailable` if omp fails or takes over 20 s |
| `agents.subagentTimeline` | `{ id, sessionFile, live? }` | `TimelinePage` — read-only transcript of one of the agent's subagents, read from its omp session file (`Subagent.sessionFile`; only files below the agent's own session directory, else `forbidden`); newest 500 items. Tool items are keyed by their call `id` (`TimelineImage.toolCall`). `live`: the subagent still runs, so unanswered tool calls show as running instead of interrupted. omp writes the file message by message, so a client reads it again on each progress update of the subagent (the side panel's Subagents tab) |
| `agents.image` | `{ id, name }` | `{ mime, data }` (base64) — one image of a user message or tool result (`TimelineImage.name`, `<seq>-<index>.<png\|jpg\|gif\|webp>` or `<seq>-s<index>.…` for a subagent's; any other name is `invalid_params`), stored in the agent's data directory and deleted with the agent |
| `agents.attachmentPath` | `{ id, name, folder?: bool }` | `{ path, folder }` — creates a new, empty file (with `folder` a directory; without `folder` in the answer the daemon is older and made a file) in the agent's data directory (`<agent dir>/files/<ms>-<name>`, the name reduced to letters, digits, `.`, `-` and `_` and to 160 characters, a counter added if taken) for a file the user attaches to a message. The client uploads it there with `fs.upload` (`overwrite: true`; the files of a folder with it as `root`) and puts the path into the message; the agent reads it with its own tools. Outside the working tree, deleted with the agent. The UI does this for every dropped, pasted or picked file but PNG, JPEG, GIF and WebP images (these go inline as `images`, up to 10 MiB per message), one after another before the message is sent, and appends `[Attached files, saved on this host; read them from these paths:]` with one `- <path> (<name>, <size>)` line each (`- <path>/ (<name>/, <n> files, <size>)` for a folder) |
| `agents.images` | `{ id }` | `TimelineItem[]` — every item of the agent's timeline that has `images` (user messages and tool calls, incl. the subagent images of `task` calls), oldest first, independent of timeline paging; tool items come without `args`, `output` and `subagents`. The side panel's Images tab |
| `agents.subagents` | `{ id }` | `TimelineItem[]` — every tool item of the agent's timeline that started subagents, oldest first, independent of timeline paging, without `args` and `output` (with `images`); subagents left running by a process that is gone show as `aborted`. The side panel's Subagents tab, kept current by `agent.timeline` |
| `agents.hibernate` | `{ id }` | `AgentSummary` — also for agents a persona keeps awake |
| `agents.keepContext` | `{ id }` | `AgentSummary` — takes the latest fresh start back (`AgentSummary.freshUndo`), see “Fresh context”; `conflict` when there is none |
| `agents.archive` | `{ id }` | `AgentSummary` (status `stopped`, process gone, read-only) |
| `agents.delete` | `{ id, removeWorktree?: bool, deleteBranch?: bool }` | `{}` — `deleteBranch` (with `removeWorktree`) also deletes the worktree's branch |

**Titles.** `AgentSummary.title` is one line. Coocoo remembers where it comes from (`titleFrom` in
`meta.json`, not on the wire):

- `provisional`: nobody chose it. Without a `title`, `agents.create` takes the first line of the prompt
  (at most 60 characters), or `Agent <id>` until the first message; a coordinator without a name is
  called after its project (see `coordinators`, “Its name”).
- `given`: by `agents.create` (user, agent, card, schedule; at most 120 characters), `agents.rename` or
  omp's `/rename`.
- `own`: by the agent itself, with `title` in `coocoo_task_summary`. Only a provisional title is
  replaced, so it does that once; later tasks change `task`, not the title. The tool refuses more than
  60 characters and a title that could pass for the user, Coocoo or a coordinator, and says so in its
  result; the summary counts all the same. Coordinators do not have the parameter.

Titles that are too long are shortened after a whole word with “…” (also schedules, 100 characters);
only a single longer word is cut. Cards refuse them, see `boards`. For agents from 0.25 or earlier `titleFrom` is absent:
their title counts as provisional only if it is exactly what their first message made it.

**Delivery of messages.** `agents.prompt` returns once omp has acknowledged the message, or once it
waits behind another one whose turn omp still prepares (it may compact the context first). From
then on Coocoo answers for it: it stays in the agent's `outbox.json` until it shows up in the
session, whoever sent it (the user, an agent, a report, a schedule, a card).

- **Order**: messages to an agent go to omp one after another in the order they came in; those of
  one connection, and `coocoo_send` calls of one agent, keep the order they were sent in. `steer`
  and `aside` still overtake a waiting follow-up, that is what they are for.
- **Dropped by omp**: a message whose `prompt_result` arrives although the agent never read it (not
  in the event stream, not in the session file) is sent once more. If that fails too, if omp gives
  an error, or if the user stopped the agent before it read the message, the chat gets an `error`
  item “Message not delivered: …” with the text (one over 8 KB also as a file, whose path it names), and an agent that is owed a report on it gets the
  error; except after a stop the agent also shows it in `AgentSummary.error`.
- **End of the process**: unread messages survive it. After a crash, or a restart or crash of the
  daemon, the agent is started again for them. Messages left when the agent was stopped or
  hibernated do not wake it: they go out in front of its next message and are listed in
  `AgentDetail.queuedSteering`/`queuedFollowUp` until then.
- **Failed start**: when a new agent cannot start, its first prompt ends as “not delivered” in the
  chat; `agents.prompt` returns the error instead.
- **Slash commands** are followed only until omp acknowledges them: they leave no message in the
  session that could be checked.

**Exhausted quota.** A model provider's limit whose end is known pauses agents instead of failing them:

1. A turn that ends at a limit is *paused* when the provider's error says when the limit ends
   (`retry-after-ms`, “try again in …”, a date with a time in UTC). A rejected login, missing credit
   and a limit without a known end stay errors and are reported at once.
2. omp gives up only when no login it has for the model is free. So the limit counts for all agents of
   the host on that model, and for every model that draws from the same quota once `omp usage` shows
   that the whole provider or a tier of it is used up. Other models and providers go on.
3. A paused turn is not over: nobody gets a report, what it owes stays owed, a card stays where it is.
4. While the limit lasts nothing is started that would run into it: messages, reports and the prompts of
   new agents wait in the agent's outbox, scheduled runs and rounds stay due and happen once afterwards.
5. The pause ends at the provider's time, or earlier when `omp usage` shows a login that was not there
   before or one that was used up and is free again (asked every 5 minutes).
6. Then the agents go on one after another, the one paused longest first. If it runs into the limit
   again, that is a new pause with the new end for all, of at least one minute, doubled each time up to half an hour, however soon the provider's time is.
7. An interrupted turn goes on with omp's `/retry`: the failed request is sent again with everything that
   was done before it, so no tool call runs twice. What waited follows.
8. The pause is kept on disk (`quota.json`, `AgentSummary.paused`), not in a process: it outlives
   hibernation, the end of omp and restarts of the daemon.
9. The user may let one agent go on at once (`agents.resume`), stop it (`agents.abort`: its turn then
   ended as aborted) or give it another model, with which it goes on if that one is free.
10. The user is told once per limit, with its end and the agents concerned, and once, silently and in place
   of that message, when work goes on (`quota.updated`); not about limits shorter than 5 minutes. Hosts
   that share a login each say so. Whoever turns that into notifications (push, the UI, the desktop app)
   makes one message of it: ends less than 5 minutes apart are the same limit, a further host only
   changes the message silently, and work goes on once it does on all of them.
   Known limitation: a device registered directly with two linked hosts can ring twice for the same limit,
   as the second one does not know what the first one sent.
11. A limit also counts on linked hosts with the same login: a host holds a model back when *every* login
   it has itself is blocked for it, by whichever hosts, until the first of them is free; with one more
   login it goes on. When the host that ran into the limit goes on, so do the others; an answer from the
   model here counts more than what others say. A host that was offline learns it when it is linked again.

*Among linked hosts* (`quota.exchange`): each host publishes which of its logins are blocked, for which
models, since when and until when, and passes on what it heard, so it does not matter which way the
links go. A login is named by an HMAC-SHA256 of its account under a random key. The key is made by the
hosts themselves and only exchanged over links (hosts that meet keep the smaller one), so nobody else
can find the account out by trying addresses or numbers. Accounts, addresses and the used share never
leave the host this way. A login for which omp names no account is not compared. Hosts up to 0.27 do
not know the method and behave as before.

*Short of the limit*, from `omp usage`:

- **Short windows** (less than a day, such as 5 hours): when no login has more than the reserve left
  (`quota.settings`, 10 % unless changed, 0 switches it off), what starts by itself waits until the
  window ends: scheduled runs and rounds stay due, and an agent that another agent starts is created but
  waits with its first prompt (`paused.reserve`; the tool's answer says so). What the user starts or
  writes, what runs already, messages to existing agents and reports go on. A message from the user or
  `agents.resume` starts a waiting agent at once.
- **Longer windows** hold nothing back. The user is told once per window when less than 10 % is left on
  every login (`quota.updated` with `low`).
- The numbers lag. Before such a start they are read again when they are older than 3 minutes and half of
  the window was used, or older than 30 minutes. If omp has no numbers, nothing waits.

A paused agent has `AgentSummary.paused` = `{ provider, until, since, turn?, reserve? }` (Unix ms; `turn`: a turn
of it was interrupted, else only messages wait; `reserve`: no limit is reached yet) and the status of an agent at work, `running`, or
`starting` without a process, so clients and hosts that do not know `paused` do not take it for finished.
Subagents have no pause of their own: their failure is a tool result, and the agent itself pauses at its
next request.

**Refusals.** The safety filter of a model's provider can stop a request, before any output or in the
middle of an answer, which also happens to harmless work. The same conversation is then refused again and
again. omp reports this as a failed message with `stopDetails` (`refusal` or `sensitive`); the agent then
stands still:

1. `AgentSummary.refused` = `{ model, category?, explanation?, at, again?, next?, obstacle? }`, status
   `error` with an `error` in plain words, also while it is hibernated and after a restart. `category` is the
   provider's (`cyber`, `bio`…). `next` = `{ model, name, blind? }` is the model offered to go on with
   (`blind`: it sees no images); it follows a moment later in an `agent.updated`.
2. Until a model has answered again only the user's messages reach the agent. Messages from agents, reports
   and Coocoo's own notices wait (`queued` and `refused` in the result of `agents.prompt`, listed in
   `AgentDetail.queuedFollowUp`), and scheduled runs and rounds for it are skipped.
3. The turn is not over for whoever waits for it: the owner gets a report “was refused by its model and needs a
   decision”, as of a dialog, and the final answer later. Hosts up to 0.29 show it as waiting for the user.
4. `agents.setModel` with another model has the turn go on where it stopped (omp's `/retry`): nothing in the
   conversation is changed or left out. A chat that fills more than 90 % of the new model's context is
   `conflict`; a prompt with `context: "fresh"` is the other way out. The chat says which model goes on, and to
   which provider the whole chat goes when that is another one. Only the user may do this (`forbidden` for agents).
5. The model that took over stays, as the refused message stays in the context: `AgentSummary.standIn` =
   `{ insteadOf, since, auto? }`. With its next fresh context, or when the user chooses it, the agent is back
   on the first one, and the chat says so. When the stand-in refuses too (`refused.again`), the agent stands
   still again.
6. `next` is the model the user chose (`refusals.settings`), else, for Claude models, one that Anthropic
   [names](https://platform.claude.com/docs/en/build-with-claude/refusals-and-fallback/reference/fallback-models)
   for the model and category, so that the chat stays with the provider. Otherwise there is none.
7. With `auto` (off unless switched on, per host and per project) the agent goes on with that model by itself:
   once, not from a stand-in, and only when the refused message had no text and no tool call yet. When that is not
   possible, `refused.obstacle` says why, and the user decides.

omp's own `retry.fallbackChains` still work when the user configured them; Coocoo does not use them for this, as
`retry.fallbackOn` cannot tell a refusal from an overload or a network failure. A subagent's refusal is a tool
result, like its other failures.

**Dialogs outlive the daemon.** A dialog waits in a tool call of the agent's process, which ends when
the daemon stops, is updated or crashes. It stays open all the same: `meta.json` keeps it (`dialogs`),
and after the start the agent is `waiting` again, with the same request ids and without a process, so
copies passed on stay valid too. The answer, from `agents.respond` or `secrets.provide` as before, then
goes to the agent as a message with the question and the answer, which starts it; it is in the outbox
under the request's id before the dialog is taken out, so it arrives once. Until then other messages
reach the agent as usual, with a note that its question is still open (not shown in the chat). Not kept
are permissions (tool and plan approvals) and Coocoo's own confirmations: those agents are told that
the restart cut them off, and ask again. A version up to 0.26 ignores `dialogs` and shows the agent as
cut off.

**Fresh context.** A session re-reads its whole context on every request, and after a pause
writes it into the provider's prompt cache again, although a new task rarely needs the earlier
conversation. `agents.prompt` with `context: "fresh"` therefore keeps the chat (agent, timeline,
title, directory, model) and starts a new omp session below it:

- The daemon stops the agent's process, sets its session aside (the file stays, `meta.json`
  lists it under `pastSessions` with its cost) and adds a `contextCut` timeline item whose
  `text` is the handoff note. The next start has no `--resume`; the note goes out in front of
  the prompt, and the `user` item shows the prompt alone.
- The handoff note is built without a model call from what the daemon has: the chat's tasks
  (a task starts with the user's message before a `coocoo_task_summary` call of the agent; the
  last three with the user's latest messages in them and the agent's last answer, cut at 3000
  characters, up to 20 older ones on one line each), the open todos,
  the uncommitted changes in the agent's directory (`git.diff`: status, path, line counts) and
  where the earlier conversation is (`session://<id>` and the file), to be read only for a
  detail.
- `handoff: "none"` (with a fresh start) leaves the note out: the new session gets the prompt
  alone, and the `contextCut` item has an empty `text`. For callers whose prompt carries all the
  new session should know, such as an assistant with a memory of its own that must not see
  yesterday's conversation again.
- `AgentSummary.sessionCut` = `{ seq, at }` marks where the current session begins: the `seq` of
  its `contextCut` item and the time of the fresh start. Unlike `freshUndo` it stays until the
  next fresh start (`agents.keepContext` puts the one before back), so a client can show a chat
  from its latest cut on; the session itself is `AgentSummary.sessionFile` once its first turn
  runs. A fresh start is announced by `agent.timeline` (the `contextCut` item) and
  `agent.updated` (the new `sessionCut`).
- `context: "fresh"` is `conflict` while the agent is in a turn, has a dialog open or runs
  subagents. It does nothing (the prompt goes into the session as usual) for a slash command and
  for an agent that has no session yet or in whose chat nothing was said so far. `context: "auto"`
  starts fresh only when that is possible and `AgentSummary.freshAfter` has passed. Without
  `context`, nothing is cut: messages from other agents (`coocoo_send`), restart and secret
  continuations and card prompts stay in the session. The one exception is a project's
  coordinator, whose first prompt of a day starts fresh (see `coordinators`).
- `AgentSummary.contextTokens` is the size of the current session's context as of its last
  turn. `freshAfter` (Unix ms) is set while that is at least `agents.freshContextTokens`
  (default 150 000; `0` = never): the last activity plus `agents.freshContextIdleSecs` (default
  3600, long enough that the provider's cache of the old context is gone). The UI shows a chip
  above the composer while `freshAfter` is set and the agent is between turns (“Fresh start” /
  “Keep context”, preselected by whether `freshAfter` has passed) and sends the choice as
  `context`.
- `AgentSummary.freshUndo` is the `seq` of the `contextCut` item that can still be taken back,
  until the next prompt to the agent. `agents.keepContext` stops the process (a turn running in
  the fresh session is cut off), makes the earlier session the agent's session again and sends
  it the prompt the fresh one started with (its images too, unless the daemon restarted since).
  The fresh session's file and cost stay counted.
- `costUsd` and `tokens` of the summary cover all sessions of the agent. omp's title for a
  fresh session does not rename the agent.
- Usage log: `context.fresh` (`ms` = idle time before it, `meta.trigger` user/auto/schedule/folder,
  `meta.tokens` = context size left behind) and `context.keep` (taken back); the Workflows tab
  counts them as the feature “Fresh context for a new task” and the friction “Fresh context
  taken back”. The composer records `ui.context` (`meta.pick`, `meta.suggested`: fresh/keep) for
  every prompt sent while the chip is shown.

### boards — `coocoo-agents` (one Kanban board per project)
Stored in `<data_dir>/boards/<project id>.json`; boards that earlier versions kept per agent move to
the agent's project on startup (cards in doing/done keep that agent). Every method takes
`projectId` (`not_found` for an unknown project).

| Method | Params | Result |
|---|---|---|
| `boards.get` | `{ projectId }` | `Board` — `cards` (`column` inbox/todo/doing/done; a column's order is the order of its cards, first = top; `agentId`/`agentTitle` = the agent it was handed to or that finished it; `refining` while its agent works out a refinement; `refinement`: `{ text (Markdown), attachments?: [{ name, mime, size }], agentId?, agentTitle?, at }`; `pullRequest?: { number, url }` and `gitError?` from finishing it; `doneAt?`: when it last entered `done`, cleared when it moves back — cards finished before Coocoo recorded it have none; `addedBy?: { id, title, hostId? }`; `lastChange?: { by: { id, title, hostId? }, what, at }`: what the Fleet Coordinator of another project did to the card last; `hostId`: that agent is on a linked host), `sources` and `doneAction` (`commit` \| `push` \| `pullRequest`, default `commit`: what `boards.cardDone` does after the commit) |
| `boards.update` | `{ projectId, doneAction? }` | `Board` |
| `boards.cardAdd` | `{ projectId, title, body?, column? (todo), top?: bool, startUrl?, doneUrl?, images?: [{ name?, mimeType, data (base64) }], agentId?, topic? }` | `Card` — `agentId`: the agent adding it, recorded as `addedBy: { id, title }` (`kanban_add`; its inbox suggestions go to the top); `topic`: a recurring kind of card (a weekly report, the latest release): an inbox card with a topic replaces the inbox cards with the same topic and takes the place of the first (their images and attachments are deleted); cards with that topic in todo/doing/done stay; `startUrl`/`doneUrl`: http(s) webhooks, see below. `images`: context images (PNG, JPEG, GIF or WebP, ≤ 5 MiB each, ≤ 10 per card), stored in `<data_dir>/boards/cards/<card id>/` under safe, unique names (`Card.images`: `[{ name, mime, size }]`); the agent that starts or refines the card gets their paths in its prompt, `kanban_list` shows them |
| `boards.cardUpdate` | `{ projectId, cardId, title?, body?, startUrl?, doneUrl? ("" clears each), column?, index?, addImages?: [{ name?, mimeType, data }], removeImages?: [name] }` | `Card` — images as for `cardAdd` (the UI uploads one per call to stay below the socket's message limit); `index` = position in the (target) column, 0 = top, past the end = bottom |
| `boards.cardDelete` | `{ projectId, cardId }` | `{}` (its images and refinement attachments are deleted) |
| `boards.triage` | `{ projectId, model?, parentId?, report? }` | `AgentSummary` — starts a new agent (title "Tidy up the inbox", `source` `triage`) with a fixed prompt: delete inbox cards that are done, superseded or no longer apply, merge duplicates, keep what it cannot judge, order the rest by value (`kanban_delete`, `kanban_edit`, `kanban_move`), leave todo/doing/done alone, change no code, and report what it deleted and the new top five. `invalid` when the inbox is empty |
| `boards.cardStart` | `{ projectId, cardId, agentId?, worktree?: bool, model?, thinking?, parentId? }` | `Card` — prompts `agentId` (one of the project's agents, not archived) with the card (title, body, link, how to finish it) like `agents.prompt` (`auto`), or without `agentId` creates a new agent for it (title = card title, optionally in its own worktree); then records the agent on the card and moves it to the top of `doing`. `conflict` if it is already in doing/done, or if that agent is busy (`starting`, `running` or `waiting`): a card never queues behind a running answer. A refined card's prompt carries its refinement and the attachments' paths. `thinking` and `parentId` (the agent that starts it: `coocoo_spawn` with `cardId`) apply to a new agent only |
| `boards.cardRefine` | `{ projectId, cardId, agentId?, worktree?: bool, model? }` | `Card` — like `boards.cardStart`, but the prompt asks for a refinement instead of the work: research what the agent can find out itself, ask the user (`ask`) only the rest, optionally make UI mocks, then call `kanban_refine`. The card stays in `todo` (an inbox card moves to the bottom of `todo`) with the agent recorded and `refining: true`; an earlier refinement is included for revision. `refining` also clears when the agent's run ends without `kanban_refine` (idle, error, crash; an open `ask` keeps it): after an error the card's `note` becomes `Refinement aborted: <first line of the error>`. Starting or refining a card clears its `note` |
| `boards.refinementSave` | `{ projectId, cardId, agentId?, text (Markdown, ≤ 32768 characters), attachments?: [path] }` | `Card` — what `kanban_refine` calls: replaces the card's refinement and clears `refining`. Attachments (≤ 10, ≤ 5 MiB each; png, jpg, gif, webp, svg, html) are copied to `<data_dir>/boards/attachments/<card id>/`; relative paths resolve in the agent's directory |
| `boards.attachment` | `{ projectId, cardId, name }` | `{ mime, data }` (base64) — a file of the card's refinement. The UI shows HTML mocks only in `sandbox="allow-scripts"` frames (no app origin, no submitting of forms) that load no content from the network, see [Texts of agents in a client](#texts-of-agents-in-a-client) |
| `boards.cardImage` | `{ projectId, cardId, name }` | `{ mime, data }` (base64) — one of the card's images |
| `boards.cardDone` | `{ projectId, cardId, agentId? (the card's agent), commitMessage? (card title), note?, prTitle?, prBody? }` | `{ card, commit?: CommitInfo, commitSkipped?: "not a git repository" \| "nothing to commit", pushed?, pullRequest?: { number, url }, gitError? }` — `git.commit` in that agent's directory (the project's without one), records the agent, then moves the card to the top of `done`; a failing commit leaves the card in place (nothing is pushed either) and returns the error with git's message; `commitSkipped` is set only when there was nothing to commit or there is no repository, and a commit the card had already stays on it. With `doneAction` `push` it then runs `git.push` there; with `pullRequest` also `git.prCreate` for agents in their own worktree when the branch has no open pull request (title `prTitle`, else the card title; body `prBody`, else the card reference, the refinement's Goal/Ziel section or the card text, and the pushed commits), agents in the project checkout only push. A failing push or PR leaves the card done with `card.gitError`; on success `card.pullRequest` is set. An agent in the project checkout that pushed more than one commit gets "Pushed N commits." added to the note |
| `boards.cardPublish` | `{ projectId, cardId }` | `{ card, pushed, pullRequest?, error? }` — repeats the push (and pull request, per `doneAction`) for a done card, e.g. after `gitError`; also pushes when the board is set to `commit` |
| `boards.sourceAdd` | `{ projectId, kind: "feed" \| "command" \| "script", target? (feed URL / command), script? , name? (required for scripts), intervalMins? (15 \| 60 \| 360 \| 1440, default 60), agentId? }` | `{ source: BoardSource, imported }` — an importer for the inbox, run now and then on its schedule while the daemon runs (see below); `source.error` says why a run failed |
| `boards.sourceUpdate` | `{ projectId, sourceId, name? ("" clears, not for scripts), target? (feed/command), script? (scripts), intervalMins?, agentId? }` | `{ source, imported }` — a given `target`/`script` runs right away; `agentId` records who changed it |
| `boards.sourceRemove` | `{ projectId, sourceId }` | `Board` (its cards stay; a script's directory is deleted) |
| `boards.sourceRefresh` | `{ projectId, sourceId }` | `{ source, imported }` — run now |

Lengths, in characters: a card's title 300, body and note 12000, topic 100, refinement 32768. Longer is
`invalid_params`, naming the length and the limit, and changes nothing (`boards.cardDone` commits
nothing either); up to 0.25 the text was cut at 8 KiB without a word. Only importers shorten: such a body
ends with `[Shortened on import: …]` and the length of the whole text, and still fits a card.
`kanban_list` never shortens the texts of an agent's own board; omp may leave out lines of a long result
and says so.

Importers (`BoardSource`): `feed` fetches an RSS/Atom URL with `curl`; `command` runs `sh -c target`
in the project directory; `script` is a program (usually written by an agent through
`kanban_importer_save`) stored in the board and run as `<interpreter from its #! line, else sh>
<file>` in its own directory `<data_dir>/boards/importers/<source id>/` (cwd, `$HOME`,
`$COOCOO_STATE_DIR`; kept between runs) with `$COOCOO_PROJECT_DIR`, `PATH` and `LANG` only, 60 s
timeout. On Linux scripts are sandboxed with Landlock (unprivileged): they can read the system
(`/usr`, `/etc`, `/proc`, …) and the project, write only their directory (and `/dev`); the rest of
the filesystem, including the home directory, is denied; network stays open. `BoardSource.sandboxed`
is the state of the last run (false where Landlock is missing, e.g. macOS). Commands and scripts
print one item per line: plain text (the title, deduped by the line) or a JSON object
`{ title, body?, url? (http/https), id?, topic? }` (deduped by `id`, else `url`, else `title`; `topic` as for `boards.cardAdd`, and of several new entries with one topic only the first, newest, is filed). New entries
go to the top of `inbox` (at most 20 on the first run); entries are remembered, so deleted cards do
not come back. A failing run (non-zero exit: the last stderr lines) lands in `BoardSource.error`.

Card webhooks: when a card enters `doing` (by `boards.cardStart` or a move) its `startUrl`, when it
enters `done` (`boards.cardDone`, `kanban_done` or a move) its `doneUrl` gets a `POST` with JSON
`{ event: "start" | "done", text, card: { id, title, body?, url?, column, note?, commit? }, agent: { id, title }?, project: { id, name, path }?, host, ts }`
(`text` is a one-line summary for chat webhooks that read a `text` field). Sent with `curl` from the
project's host in the background (15 s timeout); a non-2xx answer or network error is stored in
`Card.hookError` (cleared by the next successful call), nothing is retried.

### schedules — `coocoo-agents` (scheduled agent runs per project)
Stored per host in `<data_dir>/schedules.json`. A `Schedule` (`id`, `projectId`, `name`, `prompt`,
`cron?` or `at?`, `timezone`, `agentId?`, `agentTitle?`, `worktree?`, `model?`, `enabled`,
`nextRunAt?`, `lastRun?`, `createdAt`, `updatedAt`, `addedBy?: { id, title }`) runs `prompt` either
in a new agent of the project (title = `name`, optionally in its own worktree and with `model`) or,
with `agentId`, as a message to that agent of the project. `cron` has the five classic fields
(minute hour day-of-month month day-of-week; `*`, lists, ranges, steps, month and weekday names, 0
and 7 = Sunday; day of month and day of week both restricted = either matches) or `@hourly`,
`@daily`, `@weekly`, `@monthly`, `@yearly`, read in the IANA zone `timezone` (a time skipped by a DST
change runs shifted, 02:30 → 03:30); runs are at least 5 minutes apart. `at` (Unix ms) is a one-off
run, after which the schedule disables itself.

| Method | Params | Result |
|---|---|---|
| `schedules.list` | `{ projectId? }` | `Schedule[]` (oldest first; all of the host without `projectId`) |
| `schedules.add` | `{ projectId, name, prompt (≤ 32 KiB), cron? \| at?, timezone? (default: the host's zone), agentId?, freshContext?, worktree?, model?, enabled? (true), byAgentId? }` | `Schedule` — exactly one of `cron`/`at`; `at` must lie in the future; `agentId` must be a non-archived agent of the project (then `worktree`/`model` are dropped); `freshContext` (only with `agentId`; default: true with `cron`, false with `at`): every run starts in a fresh session; `worktree` needs a git project; `byAgentId`: the agent creating it (`coocoo_schedule_save`), recorded as `addedBy` |
| `schedules.update` | `{ projectId, scheduleId, name?, prompt?, cron?, at?, timezone?, agentId? ("" = new agent per run), freshContext?, worktree?, model? ("" = default), enabled? }` | `Schedule` — `cron` drops `at` and vice versa; `nextRunAt` is recomputed when the timing or `enabled` changes (re-enabling a one-off run whose time has passed is `invalid_params`) |
| `schedules.remove` | `{ projectId, scheduleId }` | `{}` (agents it started stay) |
| `schedules.run` | `{ projectId, scheduleId }` | `Schedule` — runs it now (also when disabled; `nextRunAt` stays) and returns it with the new `lastRun` |
| `schedules.preview` | `{ cron, timezone?, count? (5, ≤ 20) }` | `{ next: [Unix ms] }` — the next run times; `invalid_params` with the parse error otherwise |

Runs happen on the project's host while its daemon runs: the scheduler sleeps until the earliest
`nextRunAt` (at most a minute, as the wall clock can jump) and wakes on every change. A schedule
moves on to its next time before its run starts, so a run missed while the daemon was down (or
draining for a restart) happens once when it is back, never several times. A new agent's chat
starts with the notice `Started by the schedule “<name>”`, then the prompt (its usage-log
`agent.created` has `source: "schedule"`). An existing agent gets the same notice and the prompt
like `agents.prompt` (with `freshContext` as `context: "fresh"`, so the runs do not pile up in
one session); if it is `starting`, `running` or `waiting` the run is skipped (never queued),
an archived or deleted agent fails it. While a provider's limit holds the run back (see “Exhausted
quota” under `agents`) it stays due, `nextRunAt` in the past, and happens once when the limit is over
and the agent done with what the limit interrupted. `lastRun` = `{ at, outcome: "started" | "skipped" | "failed",
agentId?, agentTitle?, message? (why it was skipped or failed), manual? (by schedules.run) }`; every
run is also a `schedule.run` usage-log event.

### forum — `coocoo-agents` (what the agents of a host tell each other)
Threads of a host, in `<data_dir>/forum/<thread id>.json` (one file each); projects that switched the
Forum off are in `<data_dir>/forum-off.json`. A `ForumThread` is `{ id, hostId, projectId?,
projectName?, kind: "finding" | "question" | "claim" | "notice", title, covers?, post, replies?,
replyCount, createdAt, updatedAt, expiresAt, ttlMins, closed?: { at, why: "closed" | "expired" |
"holderGone", by? } }`; without `projectId` it concerns the whole host. `post` and each reply is a
`ForumPost` `{ id, author, at, text (Markdown), evidence?, refs?: [string], mentions?: [{ id, title }] }`.
`author` is `{ agentId?, title, projectId?, projectName?, role? }`, without `agentId` the user;
`at` is the post's place in the agent's chat (`#/a/<host>/<agent>?at=<at>`). Ids are random, and
every thread names its host, so threads of several hosts can stand side by side.

| Method | Params | Result |
|---|---|---|
| `forum.list` | `{ scope? ("all", "host" or a project id), hostWide? (true: a project's list has the host-wide threads too), kind?, state? ("open", "closed", "all"), query?, offset?, limit? (20, ≤ 100) }` | `{ threads: (ForumThread without replies, excerpt?)[], total, partial }` — latest first; `scope` defaults to an agent's own project, for the user to all; `state` to `open`, with a `query` to `all`. `query`: all words, anywhere in title, texts, evidence, references, covers, authors and project name; threads with a match in the title first. When none has every word, those with some are listed (`partial: true`) |
| `forum.get` | `{ threadId, offset? }` | `{ thread, more }` — with replies from `offset` on, about 20 000 characters of them; `more` replies follow |
| `forum.post` | `{ projectId?, kind, title (≤ 120 characters), text (≤ 4000), evidence? (≤ 4000), refs? (≤ 10 of ≤ 300), mentions?: [agent id] (≤ 5), minutes? }` | `ForumThread` — a `finding` without `evidence` is `invalid_params`, an open thread of the same title `conflict`; it closes after `minutes` (default and at most 14 days) without activity |
| `forum.claim` | `{ projectId?, covers, title?, text, refs?, minutes? (60, ≤ 240) }` | `ForumThread & { renewed }`, or `conflict` naming the holder and until when |
| `forum.reply` | `{ threadId, text, evidence?, refs?, mentions? }` | `ForumThread` — `conflict` when closed or at 200 replies; puts the end of a thread off, but not of a claim |
| `forum.close` | `{ threadId }` | `ForumThread` — releases a claim; its author or the user |
| `forum.delete` | `{ threadId }` | `{}` — the user only |
| `forum.settings` | `{ projectId, enabled? }` | `{ enabled }` — switching is the user's |

- **Who writes** comes from the request's origin; the parameters have no author, and unknown ones are
  refused. Agents take part in the Forum of their own host only (`forbidden` over a peer link), open
  threads in their own project or host-wide, and reply anywhere. An agent may write 20 posts an hour
  (threads, claims and replies; not renewals). Too much or too long is refused, never cut. Secrets of
  the writer's process and project and of the thread's project are masked before a post is stored.
- **Claims** have one holder at a time; of two calls at the same moment one is refused. `covers` is
  `files:<path>` (stored relative to the project, from any of its worktrees; a directory covers what
  is in it; outside the project absolute and host-wide), `port:<n>` and `service:<name>` (always
  host-wide), `build:<what>` or `other:<what>`. A host-wide claim meets those of every project.
  Claiming what one holds renews it. A claim ends by its time, when released, and when its holder is
  archived or deleted. It locks nothing.
- **Mentions** (`mentions`, or `@<agent id>` in the text) by an agent never start a turn: a working
  agent gets them as an `aside`, any other in front of its next prompt (kept in `meta.json`; its chat
  shows a notice). An agent the *user* mentions is prompted with the post at once.
- **What is new** (at most five titles: open threads of the project and the host since the agent's
  session last heard, replies in threads it wrote in) comes with the result of `coocoo_task_summary`,
  and only if there is something.
- **Switched off** for a project, its agents lose both tools at once (running ones too), their calls
  are `forbidden`, they get no hints and cannot be mentioned, and agents of other projects do not see
  its threads. The user still does.
- The usage log counts `forum.post`, `forum.reply`, `forum.claim` (`meta.outcome`
  taken/renewed/refused), `forum.close`, `forum.release`, `forum.expire`, `forum.delete`,
  `forum.settings` and agents' `forum.read` (`meta.hits`), without any text.

### needs — `coocoo-agents` (“Needs you”: what waits for the user)
A client shows everything that waits for the user on all hosts in one list. Open dialogs
(`AgentDetail.requests`), copies passed on and agents that stopped with an error are in it by
themselves, from the methods above; what is nowhere else is an entry here, a `Need`, in
`<data_dir>/needs.json` on the host of the agent that added it: `{ id, hostId, kind: "decision" |
"todo", projectId?, projectHost?, projectName?, title, reason, options?, effects?, recommended?, link?,
linkLabel?, steps?: { text, link?, linkLabel?, copy? }[], pictures?: { name, mime, caption? }[], worked?, otherwise?,
after?, due? (YYYY-MM-DD), dueAt?, remindAt?, remindedAt?, pr?, conflict?: { at, to?: { id, title } }, cardId?, urgent? (why), calmed?,
solved?: { at, note? }, asked?: { at, what, text?, to: { id, title }, reply?: { at, note? } }, tell?,
author: { id, title }, snoozedUntil?, createdAt, updatedAt, closed?: { at, why, answer?, note? } }`. All
texts are plain text: a client shows them without Markdown, and a link always with its host, whatever
`linkLabel` says.

An entry takes the user by the hand: somebody who knows nothing of the agent's work settles it without
searching. `steps` say what to do (for a decision, what to look at first; `copy` is a value to paste
there), `effects` what each of `options` leads to (in their order, empty for one that says it itself),
`worked`, `otherwise` and `after` how it is seen that it worked, what to do if not, and what happens by
itself then. Refused are a to-do without `steps`, `link`, `pr` and `cardId`, and a decision without
`effects`; an entry stored before that rule stays valid.

| Method | Who | Params | Result |
|---|---|---|---|
| `needs.list` | user, agents | `{ closedSince?, projectId? }` | `{ needs: Need[], later, asks: true }` — the open entries and those closed since then; `later` maps `request:<id>` and `agent:<id>` to until when the user put that dialog or stopped agent off. An agent gets the open ones of its project (the Fleet Coordinator: of the host) |
| `needs.add` | agents | `{ kind, title (≤ 120 characters), reason (≤ 240), options? (decision: 2–4 of ≤ 80), effects? (as many, ≤ 160), recommended? (decision: one of them), link? (≤ 500), linkLabel? (≤ 40), steps? (≤ 8: { text (≤ 200), link?, linkLabel?, copy? (one line, ≤ 1000) }), pictures? (≤ 6: { file, caption? (≤ 80) }, images or HTML of ≤ 5 MiB, copied), worked?, otherwise?, after? (≤ 240 each), due? (a date, or a date and time in the host's zone or with an offset), lead? (minutes, 15), pr?, cardId?, urgent?, tellWhenDone?, projectId?, host? }` | `Need`; `projectId`/`host` (another project, also of a linked host) only from the Fleet Coordinator |
| `needs.update` | user, agents | `{ id, … }` | `Need` — an agent changes any of these fields (an empty text or list removes one; a list replaces the old one), with `note?` for what the user asked; the user sends `urgent: ""` (not urgent, for good) or nothing (still relevant) |
| `needs.close` | user, agents | `{ id, note? }` | `Need` — of an urgent entry an agent only reports that it is solved |
| `needs.answer` | user | `{ id, answer (≤ 4000) }` | `Need`; `conflict` with the first answer once there is one |
| `needs.ask` | user | `{ id, what: "doIt" \| "how" \| "text", text? (≤ 4000, with "text") }` | `Need` with `asked`; to-dos only; `conflict` when nobody is there to ask |
| `needs.picture` | user | `{ id, name }` | `{ mime, data }` (base64) |
| `needs.reopen` | user | `{ id }` | `Need` — its pull request or card no longer closes it; a new answer says that it replaces the earlier one |
| `needs.snooze` | user | `{ id? \| requestId? \| agentId?, until? }` | `{}` — without `until` it is back; an entry is back in time for its `due` (see below); `conflict` for an urgent entry and when no time is left |
| `needs.check` | user | `{}` | `{}` — looks the pull requests of open entries up, at most once a minute |

- **Who.** An agent changes its own entries, a coordinator all of its project on its host. An agent has
  at most one open entry, a coordinator five per project (the Fleet Coordinator five for each project it
  adds entries for), either of them five urgent ones besides; a refusal names what is open. An agent
  that works for another one adds none that is not urgent: its report goes there. A coordinator always
  adds those of its own project itself; the report to whoever it works for ends with the entries it
  added, changed or closed for that order, once each, and when the user settles one that agent is told
  in front of its next prompt, which starts no turn (to a linked host with `news` of `fleet.mail`; one
  up to 0.28 does not look at it). Refused as well are
  a second open entry about the same `pr`, `cardId` or title, and one that names an open dialog (its
  request id or agent id): that goes to the user with `coocoo_request_relay`. For the Fleet Coordinator
  that holds also against the entries on the project's own host, which it can list (`needs.list
  { projectId }` there; hosts up to 0.28 refuse that, and nothing is compared). Agents use the tool
  `coocoo_needs_you` (`action`: list, add, update, close), whose result always lists what is open.
  Secrets of the agent's process and of both projects are masked before anything is stored.
- **The answer** is a message to the agent that begins with `[From the user's list “Needs you”: `, with
  the entry and the answer word for word. It is stored with the entry first, then put into the agent's
  outbox under a fixed id, then noted as handed over; the next start goes on where a daemon that died
  stopped, so it arrives once. A busy agent reads it after its turn, a hibernated one is woken. If the
  agent is archived or deleted the project's coordinator gets it; without one the decision closes
  (`agentGone`), while to-dos stay. An answer is only a message: permissions, secrets and
  confirmations keep their own dialogs.
- **Asking back** goes the same way to the same receiver, once, but the entry stays open, and a to-do
  whose agent is gone and has no coordinator refuses it. The agent answers by changing the entry
  (`coocoo_needs_you`, action `update`), which sets `asked.reply`; what it changes before it has read
  the question does not count. `doIt` asks it to do the task itself: a message, no permission.
- **Time.** With a time of day `due` is the day in the host's zone and `dueAt` the moment, which
  clients show in the user's zone. At `remindAt` (`lead` minutes earlier) the host stores `remindedAt`
  and sends `needs.updated` with `remind` (and `alert`, for clients that do not know it), once per entry
  and never for a closed one; the daemons push it at once, also to devices that get only urgent things
  at once. A host that was down makes up for it up to 12 hours after `dueAt`; so does one that was not
  linked at the time (`push.reminded`). Nothing is put off beyond its deadline: with a time it is back
  at `remindAt`, on its day at 18:00, and after that `needs.snooze` answers `conflict` until it is overdue.
- **Conflicts.** The same lookup reads whether GitHub can merge the pull request. If not, `conflict` is
  there until it can: `at` since when, `to` who was told to have it resolved, by the same way and to
  the same receiver as an answer, once per commit of its branch, also over a restart; once more only
  when that agent is gone and the coordinator takes over. Without `to` nobody is there. The entry keeps
  its place and `updatedAt`, `needs.updated` comes without `alert`, and clients say it quietly. While
  GitHub is still working it out (`unknown`) everything stays, and it is asked again a minute later,
  then with the next lookup. Hosts up to 0.32 send no `conflict`.
- **Closing by itself** (`closed.why`): `merged` or `prClosed` with the GitHub pull request, looked up
  with the host's `gh` (`git.prState { url }`) every 15 minutes while an entry waits for
  one, on `needs.check` and after `git.prMerge`; `cardDone` or `cardGone` with the card of the project's
  board, unless that is on a linked host. The agent hears of `prClosed`, and of a to-do that is done only if it set `tellWhenDone`.
- **Order**, the same in every client and without a model: urgent entries apart; then what is due today
  or earlier (by the time of day), dialogs and stopped agents, the rest, the oldest first within each. Three are shown at
  once; entries with a later `due` and the others follow. “Later” puts something off until eight the next
  morning, or until its deadline asks for it, and says so.
- Entries nobody touched for three days are listed in the coordinator's round prompt; without a
  coordinator clients ask after 14 days whether one still matters. Closed ones are kept 14 days.
- Hosts up to 0.28 send no `asks` and know neither `needs.ask` nor the fields that take the user by the
  hand; an older client shows title, reason, options and link of an entry that has them.
- Hosts up to 0.26 answer `unknown_method`: a client shows their dialogs and stopped agents and says so.
- Usage log: `needs.add/answer/ask/close/reopen/snooze/calm` (`meta.kind`, `urgent`, `why`, and for an answer
  `recommended`: whether it was the recommended one), without any text.

### feed — `coocoo-agents` (what is finished in the projects)
Agents tell in an entry what their finished work changes for the user. It waits, seen by nobody, until
the change is there by the project's rule; the daemon finds that out by itself, without a model and also
when the agent is gone. An entry belongs to the project in whose folder its agent works, the folders of
its linked worktrees included; of folders inside each other the closest counts, and without one the
project the agent is listed under. Each host keeps the entries of its own projects in `<data_dir>/feed/`
(`entries/<id>.json`, `images/<id>/`, `settings.json`); a client reads every host and shows one list.

`FeedEntry` = `{ id, hostId, projectId, projectName, kind: "feature" | "small", title, text?, table?: {
head, rows }, images?: { name, alt, width, height }[], at, by: FeedRule, ref? ("#12", a version), url?,
change?, seenAt?, takenBackAt?, comments?: FeedComment[] }`. A `feature` is a post, a `small` change one line (`title` only). All
texts are plain text. `at` is since when it is there. `change` is the change itself, the same on every
host (address of its pull request, else the commit that brought it): of several hosts' posts about one
change a client shows the earliest, of lines the same words once.

`FeedRule`, per project:

| Rule | There when |
|---|---|
| `merged` | it is in the main branch, the remote's if there is one. `at`: when its pull request was merged, else when Coocoo saw it |
| `released` | a published GitHub release that is no pre-release has it. `at`: when Coocoo saw that, as GitHub does not say when a pre-release became a normal one |
| `live` | whoever brought the project where it is used said so and how they checked it (`feed.live`), and that commit has it |
| `done` | its agent says so |

Coocoo suggests `released` when the latest normal release on GitHub is at most 45 days old, `done`
without git, else `merged`; the user chooses. That merging does not deliver a project (`live`) cannot be
seen, so it is never suggested. While GitHub cannot be asked and nothing is chosen, entries wait.

| Method | Who | Params | Result |
|---|---|---|---|
| `feed.list` | user | `{ limit? (100, ≤ 1000) }` | `{ entries (the latest first; also earlier ones with a reply that is new), older: n, new: id[] (entries and replies new in this visit, as in the Improver's feed), unseen: n (posts, not lines), replies: n (not seen yet), to: { [entryId]: AgentRef } (who gets a comment), moves: bool (`feed.move` is known; missing up to 0.33) }` |
| `feed.image` | user | `{ id, name }` | `{ mime, data (base64) }` — PNG, JPEG, WebP or SVG |
| `feed.seen` | user | `{ ids }` | `{}` — the user has these on the screen, with their replies |
| `feed.comment` | user | `{ id, text (≤ 4000), key? (8–64 letters, digits, hyphens) }` | the `FeedEntry` with it; `conflict` when nobody is there to take it. Sent again with the same `key` it stays one comment |
| `feed.move` | user | `{ id, projectId }` | the `FeedEntry`, from now on of that project of the same host; `not_found` while it waits. Everything else of it stays |
| `feed.check` | user | `{}` | `{}` — looks at what waits, at most once a minute |
| `feed.projects` | user | – | `{ projectId, rule, suggested: FeedRule, why }[]` |
| `feed.setRule` | user | `{ projectId, rule }` | the changed one; what waits is looked at again |
| `feed.add` | agents | `{ kind, title (≤ 80 characters; small: 140), text? (≤ 600; a feature needs it), table? (2–4 columns, ≤ 8 rows), images?: { path, alt }[] (≤ 3, ≤ 5 MiB each), commit?, pr?, cardId?, another? }`, or `{ id, … }` with what changes | `{ id, shown, rule }` |
| `feed.withdraw` | agents | `{ id }` | `{ id }` — what waits goes, what is shown is marked `takenBackAt` |
| `feed.live` | agents | `{ commit?, checked }` | `{ rule, shown: title[], waiting: title[] }` |
| `feed.reply` | agents | `{ id, comment, text (≤ 600) }` | `{ id, comment }` — only the agent that got the comment or the coordinator of the entry's project, at most five times per comment |
| `feed.mine` | agents | – | `{ rule, waiting, shown }` of the agent's project, with comments nobody answered |

- **When it is looked at**: after `feed.add`, `feed.setRule`, `feed.live`, `feed.check` and `git.prMerge`, 20 s after a
  start and every 15 minutes. `git.landed` fetches the main branch and finds the change there: its pull
  request (named, or that of its branch) merged there, its commit, or one with the same changes after a
  squash or rebase. An open pull request never counts. One closed without a merge removes the entry,
  unless the change is there anyway; so do 90 days without getting anywhere. A squash without a pull request that was
  also rewritten is not recognized: the entry waits.
- **Taken back**: for 30 days Coocoo looks once an hour whether a commit in the main branch reverts it
  (`This reverts commit …` or `Reverts owner/repo#12` in its message), for `released` whether a release
  without it is out. A revert of the revert brings it back.
- **One matter, one entry**: `conflict`, naming the entry there is, for the same title, and for a second
  post about the same card, pull request or branch unless `another` is set. Changing an entry that waits
  ties it to the commit of now; one that is shown stays where it is and is not new again.
- **Moved** (`feed.move`): only by the user, and only what is shown. It stays shown whatever the rule of the new project, a
  comment goes to the new project's coordinator, and `feed.changed` tells every client. What is known of its commit stays
  with the project it was made in: there reverts are looked for, and only its author and the agents of that project change
  it or take it back. Texts lose the secret values of the new project too.
- **Refused**: work with changes that are not committed (unless `commit` names it) and addresses of
  private networks (IPv4). Values of secrets that the project or the agent's process knows are masked, in SVG too; EXIF,
  XMP and comments are taken out of pictures. What a picture shows is not checked.
- **Comments**: `FeedComment` = `{ id, at, text, to: AgentRef, undelivered?, replies?: { id, at, text, by:
  AgentRef, seenAt? }[] }`, plain text, secrets masked. A comment goes to the project's coordinator on the
  entry's host, without one to the agent that wrote the entry; an entry missing in `to` has neither, which
  a client says before anybody writes, and it offers to set up a coordinator. It is stored with the entry
  first and then left in the agent's outbox under a fixed id, as an answer in “Needs you”: the agent gets
  it once, after its turn, also when the daemon dies in between. The message names the entry and what was
  said about it before. When the agent was archived meanwhile, the other one gets it; with nobody left the
  comment is marked `undelivered`, and sending it again with its id as `key` delivers it anew. Entries that
  were taken back can be commented on, too. When clients show one of several hosts' posts about a change,
  a comment goes to the shown one, and they show the comments on all of them there.
- Hosts up to 0.31 send no `to` and know neither `feed.comment` nor `feed.reply`: clients offer no comment there.
- `git.change`, `git.pin`, `git.landed` and `git.releases` do the part that needs git and `gh`. They
  keep refs of their own in the repository: `refs/coocoo/feed/<id>` (the commit of what waits, so that it
  outlives its branch) and `refs/coocoo/releases/<tag>`.
- Tool: `coocoo_feed` (`action`: post, reply, withdraw, live, list), and `feed` in `kanban_done`; not for the
  Improver. No pushes, nothing in “Needs you”. Usage log: `feed.add`, `feed.shown`, `feed.comment` (`meta.kind`), `feed.reply`, `feed.move`, without any text.

### pages — `coocoo-agents` (what runs and can be looked at in a browser)
Beside the Feed a client shows what runs right now on every host: what agents put there to be looked
at, and what belongs to a project and is always on.

`RunningPage` = `{ id, hostId, projectId, projectName, name, url, kind: "preview" | "app", reach:
"host" | "home" | "anywhere", since, agent?: AgentRef, forgotten?, picture? (when it was taken) }`.
`reach` follows from the address: `host` is `127.0.0.1` and the like, `home` a private address. Names
are plain text.

| Method | Who | Params | Result |
|---|---|---|---|
| `pages.list` | user | – | `RunningPage[]`, the latest first. Starts a look when the last one is 45 s old; waits for it (at most 8 s) when that is 5 minutes ago, else `pages.changed` tells what it brought |
| `pages.image` | user | `{ id }` | `{ mime, data (base64) }` |
| `pages.keep` | user | `{ id }` | `{}` — not `forgotten` for a week |
| `pages.show` | agents | `{ name (≤ 80 characters), url }`, or `{ id, … }` with what changes | `{ id, url, reach }` — the same address again is the same page |
| `pages.withdraw` | agents | `{ id }` | `{ id }` |
| `pages.mine` | agents | – | `{ id, name, url, answers }[]` of the agent's project |

- **What is listed**, of one port only the first: what agents reported (`preview`); what listens in the
  folder of a project or of a worktree, as a process of this user or as a container whose Compose file or
  bind mount lies there; the projects' `devUrls` (`app`). Found in a worktree or started by an agent it is
  a `preview`, once it runs for 10 minutes (before that it is
  mostly a check of an agent), else an `app`. A project that is the user's whole home claims nothing. Everything else on
  the host is left out. So is what cannot be told apart, such as a container with the host's network that
  runs as root: put its address into `devUrls`.
- **Whether it is a page**: one GET with `curl`, without cookies, at most 3 s and 64 KiB, redirects only on
  the same server; HTML with status 2xx, for a reported page also 401. Known ports of databases, mail and
  the like are not asked. What answers with something else is asked again after 5 minutes. Refused
  connections end an entry at once, silence the second time. What an agent reported comes back when it
  answers again, and is forgotten after a week without.
- **The address**: one of this computer, or on a server in the project's `devUrls`; never with a login, a
  token or another secret in it (refused, `devUrls` with one are left out). When the page also answers at
  this computer's address in its network, that one is listed. Coocoo opens and forwards nothing.
- **Pictures** of previews only: `browser.picture` with an empty profile that is deleted afterwards, at
  most once an hour while somebody looks, in `<data_dir>/pages/` (0700) until the page is gone. Reports are in
  `<data_dir>/pages.json` (0600).
- `forgotten`: a preview that runs for more than 24 hours while its agent does not work. Shown there
  only: no push, nothing in “Needs you”. A client asks the agent to stop it with `agents.prompt`, an archived one's
  coordinator instead.
- Tool: `coocoo_page` (`action`: show, withdraw, list); not for the Improver. Usage log: `pages.show`
  (`meta.reach`).

### coordinators — `coocoo-agents` (one coordinating agent per project)
Stored per host in `<data_dir>/coordinators.json`. A project's `Coordinator` (`projectId`,
`projectPath` (its directory; empty in records written before it was kept), `agentId`, `enabled`, `time` (`HH:MM`), `moreTimes?` (further rounds a day, only the Improver's), `timezone`, `maxAgents`, `lastRound?`, `nextRoundAt?`, `waitsKnown?`,
`lookedAt?`, `sessionDay?`, `createdAt`, `updatedAt`) names one agent in the project directory
whose `AgentSummary.role` is `coordinator`: it hands out work to the project's other agents,
tidies up finished ones and makes a round once a day. Switched off, the record stays (with its
settings) and the agent is an ordinary one again. Archiving or deleting the agent switches the
coordinator off.

A project new to the host (`projects.add`, also when forwarded from a linked host) gets a
coordinator set up as by `coordinators.set` with the defaults, before the call returns (its
`agent.updated` and `project.coordinator` events come first), except for a project with a
`persona` and a directory (`projectPath`) whose latest coordinator was switched off, which stays
off (the new project has none). One that was on when its project was removed is replaced: its
record goes and its agent loses the role. The new agent is
created `hibernated` (no process before its first message) and the record has no `nextRoundAt`: the
daily rounds begin with the first message the agent gets, whoever sends it (`coordinators.run` and
`fleet.set` count as one), also when its settings change before that. Its `lookedAt` is the time it was
set up, so the first round is skipped while nothing happened in the project since. One that is switched off and on again, or
set up with `coordinators.set`, has a `nextRoundAt` at once. At its start the daemon drops the
`nextRoundAt` of coordinators an earlier version set up this way that never had a session, once per
record (`waitsKnown`). A failure is logged
and does not fail `projects.add`.

| Method | Params | Result |
|---|---|---|
| `coordinators.list` | `{ projectId? }` | `Coordinator[]` (also switched-off ones; all of the host without `projectId`) |
| `coordinators.set` | `{ projectId, enabled?, time? (HH:MM), timezone?, model?, thinking?, maxAgents? (1–10) }` | `Coordinator` — sets one up (defaults: on, `07:30` in the host's zone, 3 agents), changes it, or switches it off/on. Switching on creates an agent titled after the project (“Webshop coordinator”, `model`/`thinking` as for `agents.create`), or gives the role back to the agent it had while that is neither archived nor deleted; `model`/`thinking` are otherwise applied to the agent (`agents.setModel`/`agents.setThinking`). An idle agent whose role changes is hibernated, so its next start has the role's tools and instructions. `not_found` when switching off a project that has none |
| `coordinators.run` | `{ projectId }` | `Coordinator` — makes the round now (even if nothing happened since the last one) and returns it with the new `lastRound`; `conflict` while switched off |
| `coordinators.rules` | `{ projectId }` | `{ path: ".coocoo/coordinator.md", text, exists }` — the project's rules for its coordinator |
| `coordinators.rulesSave` | `{ projectId, text (≤ 64 KiB) }` | the same, after writing the file |

- **Daily round.** At `time` in `timezone` the scheduler (see `schedules`: a missed round is made
  once, never several times) sends the coordinator a fixed prompt starting with
  `[Coocoo daily round]` like `agents.prompt` with `context: "fresh"`: read the rules, look at the
  agents, worktrees and board, tidy up, and report in the chat and as an inbox card with
  `topic: "coordinator-report"`. `lastRound` is a `ScheduleRun`; the round is `skipped` while the
  agent is `starting`, `running` or `waiting`, and while nothing happened in the project since the
  last round ended (`lookedAt`): no other agent of it was active and no card but the report changed.
  Every round is a `coordinator.round` usage-log event. A removed project's coordinator gets none:
  its `nextRoundAt` is dropped when the next one comes due, and `coordinators.run` answers
  `not_found`. The record keeps `enabled` (archiving or deleting its left-over agent does not
  switch it off), which decides what the directory gets when added again.
- **A fresh session per day.** The coordinator's first prompt on a new day in `timezone`
  (`sessionDay`) starts a fresh omp session like `context: "fresh"` when it is between turns
  (usage-log trigger `day`); later prompts of the day go on in it. A report (below) never starts
  one: it goes on with the work it belongs to.
- **Reports instead of waiting.** An agent that manages others (the coordinator while it is one,
  a persona's assistant) that starts an agent with `coocoo_spawn` or messages one with
  `coocoo_send` is owed a report; it hands the work out and ends its turn instead of blocking in
  `coocoo_wait`. When the other agent has answered (finished, or aborted) or failed (failed turn,
  crashed process, failed start), the daemon queues a report at the owner
  and delivers it like `agents.prompt` (no `context`): a user message
  `[Report from agent “<title>” (agentId <id>, host <host>) via Coocoo: <finished its turn | stopped: its turn was aborted | ended with an error>]`
  followed by the error and the full final answer (`agents.output`). An owner between turns
  (also `hibernated` or `error`) starts a turn with it; a busy one, or one with a dialog open,
  gets it when that turn ends, several due reports in one message. An agent that opens a dialog
  (an omp `agent.request` or a `secret` request) is reported once per dialog as `is waiting for
  the user`, with the agent's text leading up to it and the request itself as JSON (`requestId`,
  `kind` = method, the payload without `type`/`id`/`timeout` and with long data URIs cut,
  `answerWith`: how to answer it), dropped if that dialog closed before delivery; its final
  answer follows later.
  Every message has a report of its own (its id is `watch` in the owner's `awaiting`, in the
  message's `outbox.json` entry, and in the agent's `working` in `meta.json` once it was read), and
  gets the answer the agent gives after reading it. An agent for which messages wait goes on with
  the next one without ending its turn; the answer before is reported when it reads that message,
  whoever sent it (the user, an agent, the owner itself, Coocoo). Messages read during the same
  work (`steer`, `aside`) share one answer and one report. If omp then says that jobs of the
  agent still run (`hasPendingAsyncWork`), that report is an intermediate one, as below, and the next answer
  is reported too. When omp's process ends in the turn, messages it had read are reported as
  `ended with an error`, those that wait get their answer from the next process. A message that
  never reached the agent (not delivered, taken back with `agents.removeQueued`) is reported as an
  error, too. A
  `coocoo_send` message that owes a report ends with a note telling the receiver that its final
  answer goes back by itself, so it need not reply with `coocoo_send`.
  A **notice** (`coocoo_send` with `notice: true`: information, thanks, nothing to be done) owes no
  report: none is asked for, the message ends with a note saying so instead, and `agents.prompt` gets
  `notice: true`. The tool result says that nothing comes back. An order of the Improver (`finding`)
  cannot be a notice.
  Whoever sent a message is told the answers about it, and none about anything else. An answer is
  about what the agent read since its answer before (`about` in `meta.json`): a message with a report
  owed (by its `watch`), or reports on work it handed out while it worked on that message (`orders` of
  its `awaiting` and `reports`). While something a coordinator handed out for the message is still open
  (owed or due to it), or jobs of an agent's own run, the answer is an intermediate one, reported as
  `ended a turn; agents still work on this for it or its own jobs still run, so its next answer about this is reported too`,
  and the report stays owed. With the first answer after which nothing for the message is open, nothing
  is owed for it any more, whatever else the agent does. If it goes on for others, the report ends with
  a note from Coocoo that this was the last one and that the agent has to write with `coocoo_send` if it
  promised more. An answer about something else is not reported at all, nor an error in such a turn.
  Requests that its agents have open in a coordinator's chat are listed only with the message those
  agents work for, and a dialog of its own is reported with its content only for the message it is about;
  whoever's message still waits to be read hears only that the agent waits for the user.
  A turn that goes on by itself is one turn: while omp waits for jobs of the agent (`sessionSettled: false`)
  and while Coocoo restarts its session for a new secret, the agent stays `running` (or `starting`), and
  only what it says after that is its answer. What wakes it after the turn is settled (a service's `notify`,
  a schedule, a shell child it left running) belongs to no order; the note under a message says so.
  When it is **not known** what an answer is about (work handed out by a daemon up to 0.26, which did not
  note `orders`), its text is left out: while something may be open for the message, a note says once that
  the agent is still at it, and at the end one says that it is over; `coocoo_output` shows the text. Work
  of unknown purpose counts as open for the messages that came before it, not for later ones. What such
  a daemon left in `awaiting` ends by the same rules.
  Work for a message is always handed out after the message came, so coordinators that hand work to each
  other in a circle (over any number of hosts) never wait for each other. `trails` in an intermediate
  report is only there for daemons up to 0.26, which pass on nothing without it. Agents on linked hosts
  report the same way (below).
  Not owed: messages to an agent that is itself owed a report by the sender (they answer its work), and
  reports themselves (no `coocoo_send`), so nothing loops; an answer collected with `coocoo_wait`
  (not timed out) is not reported. The wait returns once everything the waiting agent sent is
  answered, also when the other agent already works for somebody else (`note`); several answers come as
  `earlierAnswers` (oldest first) and `text`. What is owed and due is kept in the owner's `meta.json`
  (`awaiting`, `reports`), so it survives hibernation and restarts. While a restart drains, nothing
  is reported or delivered: paused agents report when they finish after it. On start, owed
  reports of agents that ended unseen (`error` after a crash, or active since the hand-out without
  a restart mark) become due, those of deleted or archived agents are dropped, and due reports go
  out to owners that are not resumed (resumed ones get them at the end of that turn); messages still
  unread stay owed, as the agent gets them now. Work handed
  out on a daily round says so in its report (nobody watching). The owner's `AgentSummary.awaiting`
  lists the ids of the agents it is owed a report by, in hand-out order (omitted when none); every
  change (hand-out, report, `coocoo_wait`, archive/delete of the agent, settling on start) is an
  `agent.updated` of the owner. Clients show that agents work for it while it is idle itself.
- **Quiet reports.** `TimelineItem.quiet` (`{ from: seq, since: ts, reports: n }`) on an agent's answer
  says that everything from the item `from` (the message with `n` reports, written at `since`) up to this
  answer needs nothing from the user; clients may fold it. The daemon sets it when the answer is given, never
  from the wording, and only when
  - the agent read nothing else since its answer before, and every report was of a finished turn (no
    error, abort, question or closed dialog),
  - for every message behind that work (the user's, a schedule's, another agent's order; `orders`, as above)
    an agent still works or a report is due, so the answer to that message is yet to come,
  - meanwhile the agent had no error, opened or passed on no dialog, asked for no secret, neither added nor
    changed an entry of “Needs you”, and attached no refinement to a card, and
  - no text of its asks something (a question mark at the end of a word; this only ever keeps it open).

  In doubt it is absent: when it is not known what the work was for, after a restart in the middle of the
  turn, for messages of `coocoo_send`, in chats from before this and from daemons up to 0.26. It arrives as a further upsert of the answer.
  Reports, turns and delivery do not depend on it. A client leaves the stretch open when it finds an error or a
  message of the user in it, e.g. a slash command sent meanwhile.
- **Who wrote it.** A `user` item with reports, or with a message of `coocoo_send`, has
  `TimelineItem.from`: a `FromAgent` for each report or for the message (`kind`: `message`, `finished`,
  `aborted`, `error`, `waiting` or `closed`; `agentId`, `hostId`, `title`, `lead?`: `fleet` or `improver` for a
  message of the Fleet Coordinator or the Improver, `more?`: another report follows, `text?`: Markdown, cut
  after 100 000 bytes). Clients show it instead of `text`, which stays what the model got: header, quotation
  marks and notes of Coocoo included. Of a dialog it has the question alone. The daemon takes it from the
  report, or from the caller of `agents.prompt`, whose header must name that agent and its host; it is no
  parameter, so text that looks like a header, typed or sent on a schedule, has none. It is also absent
  when omp changed the message so much that Coocoo is not sure which one the agent read, for the first
  prompt of an agent, in chats from before this, and from daemons up to 0.28.
- **Reports from linked hosts.** A link goes one way, so the working agent's host keeps what is due
  and the owner's host fetches it. The owner's tool passes `report: "<id>"` with `agents.prompt`,
  `agents.create` or `boards.cardStart` (on its own host, too); the receiving daemon takes the owner from the request's
  origin and the link's host (never from parameters; without an agent as origin `report` is ignored) and notes the
  watch in `<data_dir>/fleet-mail.json`; `agents.prompt` then answers `{ watched: bool }` (`false`:
  the message answers work the receiver was handed by that agent). What is due is queued there with
  a growing `seq` and announced with the event `fleet.mail`. The owner's daemon calls
  `fleet.mail { ack? }` (daemons of linked hosts only) → `{ items, watches, relays }`: it writes the
  items into the owner's `meta.json`, then acknowledges the last `seq`, which deletes them; an item
  whose watch is settled or whose `seq` was seen is dropped (an answer to several messages of one
  owner comes once, under the newest `watch` that stays open or else the newest, the others in `also`), so each report arrives once even when
  the link or either daemon goes down in between. `watches` and `relays` name what is still open
  there; anything else the owner still waits for is given up (its agent is gone). It fetches when
  the link comes up, on `fleet.mail`, after handing out, and every minute while something is owed.
  Mail nobody fetches is dropped after 30 days; unlinking a host ends what was owed from there.
  Before handing out, the tool makes such a fetch: `unknown_method` means a daemon without this, and
  the tool result says to `coocoo_wait`. A notice carries no `report`, so no daemon of any version
  owes one for it. A daemon up to 0.26 reports every answer of a coordinator that has work under way,
  whatever it is about, and its reports lack `sorted: true`. The owner's daemon then passes on the
  first answer after a message in full; of the later ones it reports the first and the final one, without
  the text (`coocoo_output` shows it), and drops those in between.
  A dialog reported from a linked host can be answered or passed on only by the Fleet Coordinator,
  in a coordinator's chat or in a project without one (see `fleet`); for any other, and for a
  coordinator that hears from an agent of another project, the report says that the user answers it there.
- **Requests of the agents it manages.** The same agents (the coordinator: any agent of its
  project on its host; an assistant: the agents it started) can have their open requests
  answered or passed on, never the managing agent's own:
  - `coocoo_request_answer { agentId, requestId, response }` answers for the user with an
    `agents.respond` body, checked against the request (ask: every question answered with known
    option labels or `customInput`; select: one of `options`; confirm: `confirmed`; input/editor:
    `value`; form: `data`; or `cancelled`). The asking agent's chat gets a notice
    `Answered by “<title>” for the user: <answer>`. Refused: `secret` requests, permissions
    (`select` with `approval: true` or `planFilePath`: tool and plan approvals) and Coocoo's own
    confirmations (above). Tool and plan approvals may be passed on; omp's login prompts cannot be
    told apart from other `input`s and count as ordinary input (Coocoo starts no omp login).
  - `coocoo_request_relay { agentId, requestId, note? }` puts a copy of the request into the
    managing agent's chat: a `UiRequest` with a new `id`, its own `agentId`, the original
    `method`/`payload` and `relay: { agentId, agentTitle, requestId, hostId?, note? }` (`hostId`:
    the asking agent's host when it is a linked one), announced with
    `agent.request`. Copies are kept apart from the agent's own dialogs (`meta.json` `relays`):
    they appear in `AgentDetail.requests` and count in `pendingRequests` (so the agent shows
    “needs you”), but do not set `status: waiting`, hold back its reports or go with its process.
    The client answers a copy like any request, under the managing agent's id: `agents.respond`,
    and for a `secret` copy `secrets.provide` (value to the store only) or `{ cancelled: true }`.
    The original stays answerable; the first answer wins (the request is taken before its answer
    is sent; a secret's waiter is claimed while saving), and closing the original closes every
    copy (`agent.requestResolved`) with a notice in that chat and a report
    (`the request you passed on to the user is closed`) with the answer; for a secret only that it
    was saved or declined. Withdrawn originals (omp cancel, aborted tool call) and ones gone with
    the process close their copies the same way. A copy outlives a restart with its original
    (“Dialogs outlive the daemon” under `agents`). Where that one does not (a permission), the next start
    closes the copy with a notice and marks the asking agent (`relayAgain` in its `meta.json`); the
    request it opens in its next turn is passed on to the same chat again. Archiving or deleting
    the managing agent drops its copies.
  - `coocoo_output`, `coocoo_wait` (`agents.output` carries `requests`) and `coocoo_agents` (for
    this host's agents; plus `relayed`) list open requests in the same form. For a managing agent
    `coocoo_wait` also returns when the agent waits on a request it has not passed on yet.
- **Its tools** (registered only for the role, checked again on every call; own project and host
  only): `coocoo_agent_archive`, `coocoo_agent_delete` (the agent with its worktree and branch;
  agents without a worktree are archived instead), `coocoo_models` (`agents.models`). Its
  `coocoo_spawn` refuses while `maxAgents` agents of the project are `starting`, `running` or
  `waiting`.
- **Its name.** `coocoo_rename_self` (`name`, `userAsked?`), for the role only, sets the title of the
  calling agent's own `AgentSummary`, which `agent.updated` announces; there is no second name field. A
  name is one line of at most 40 Latin letters (at least one), digits, spaces, `-`, `'` and `.`, and none
  that could pass for the user, Coocoo or the Fleet Coordinator. It picks one once: a title given by
  `agents.rename` or by itself (`titleFrom` in the agent's `meta.json`, see “Titles” under `agents`; absent in older records, where any
  title but “Coordinator” counts as given) changes only with `userAsked`, and never on a round. Without
  `userAsked` a name another coordinator of the host has is refused. The role instructions of every
  start, so also of a fresh session, say its name or that it may pick one. Until it has one, its title is
  `<project name> coordinator` and follows `projects.update`; at startup those that earlier versions
  titled “Coordinator” get it too. A host up to 0.25 still sends “Coordinator”: clients put the
  project in front, as `coocoo_agents` does. Titles carry no rights and identify nobody: `role`,
  `fleet` and the agent id do.
- **Confirmation.** An agent is archived or deleted right away only when nothing is lost and
  nobody relies on it. Otherwise the daemon opens a `UiRequest` with `method: "confirm"` at the
  coordinator (`payload`: `title`, `message` with the facts, `yesLabel`, `noLabel`, `danger`),
  answered with `agents.respond` (`{ confirmed }` or `{ cancelled: true }`); it never reaches omp,
  and the tool acts only on `confirmed: true`. Reasons to ask: the agent is `starting`, `running`
  or `waiting`, is pinned, is the target of a schedule, works on a card in Doing, or has an open entry in “Needs you”; for a deletion
  also uncommitted files in its worktree or commits its base branch lacks (looked up afresh with
  `projects.refresh`; a branch merged by squash or rebase, `changesInBase`, lacks nothing). During
  a round nobody watches, so the tool refuses instead of asking and the coordinator adds it to “Needs you”.
- **A persona's assistant.** The agent in the directory of a project with a persona
  (`Project.persona`; no worktree, started by no other agent) gets `coocoo_agent_archive`,
  `coocoo_agent_delete` and `coocoo_models` too, without the role, the round or the instructions:
  for agents on its host whose `parentId` is itself or another agent of its project (the
  assistant of an earlier day), in whatever project they work, with the same confirmations.
- **Role instructions.** Its process gets a paragraph after the usual `--append-system-prompt`
  text: read `.coocoo/coordinator.md` first, when to message an existing agent or start a new one,
  when to give it its own worktree, to end its turn after handing out work and act on the reports,
  to ask for the model of a kind of task once and note the answer as a rule in that file, when to
  archive and delete, to write no code itself, and what to do with its agents' requests: answer
  when the rules, the task or the conversation settle it, pass real decisions of the user's (and
  always secrets and permissions) on with a note, never send the user to the other chat; on a
  round answer only what the rules or the task settle without doubt.

### fleet — `coocoo-agents` (the Fleet Coordinator)
One coordinator, the Fleet Coordinator, leads the coordinators of all projects on its host and the
hosts that host is linked to. It stays the coordinator of its own project; its
`AgentSummary.fleet` is `true`.

`FleetState` = `{ role?: FleetRole, hosts?: FleetHost[] }`, `FleetRole` = `{ hostId, hostName,
projectId, projectName, agentId, since, mode?, seat?, rule? (the Improver's) }`, `FleetHost` = `{ hostId, name, state: "joined" |
"offline" | "outdated" | "conflict" | "error", other?: FleetRole, error? }`.

| Method | Who | Params | Result |
|---|---|---|---|
| `fleet.get` | all | – | `FleetState` — the Fleet Coordinator this host follows; `hosts` (the linked ones and how far they follow) only on its own host |
| `fleet.set` | user | `{ projectId, enabled }` | `FleetState` — makes the project's coordinator (which must be on) the Fleet Coordinator, or takes that away. `conflict` while this or a reachable linked host follows another one. A round still at the default `07:30` moves to `08:30`, after the others' |
| `fleet.release` | user | – | `FleetState` — this host stops following one on another host (gone or out of reach); one that is linked and still has the role joins again. `conflict` when it is on this host |
| `fleet.join` / `fleet.leave` | linked daemon | `{ role }` / – | `FleetState` afterwards |
| `fleet.mail` | linked daemon | `{ ack? }` | see “Reports from linked hosts” |
| `fleet.respond` / `fleet.provide` | linked daemon | `{ agentId, requestId, response }` / `{ agentId, requestId, value }` | `{}` — the user's answer to a request that was passed on to an agent of that host; only for such requests |
| `fleet.coordinators` | Fleet Coordinator | `{ reports? }` | `{ projects: { projectId, project, path, note?, coordinator \| null }[] }` — with settings, state, rounds, rules length, open `requests` (its own, and copies it passed on with `passedOnFrom`), the project's `devUrls` if it has any, and on demand the latest `coordinator-report` card; `requests` of a project without a coordinator that is on: those of its agents, with `agentId` and `agent` (title). `requestsOfAgents: true` beside `projects`: this daemon knows those |
| `fleet.configure` | Fleet Coordinator | as `coordinators.set` | `{ project, agentId, changes: { setting, old, new }[], text }`; `invalid_params` for a model the host does not have |
| `fleet.rules` | Fleet Coordinator | `{ projectId }` | as `coordinators.rules`, plus `revision` |
| `fleet.rulesSave` | Fleet Coordinator | `{ projectId, revision, text }` | `{ project, revision, text (changed lines) }`; `conflict`, nothing written, when the file is no longer the one with `revision` |
| `fleet.round` | Fleet Coordinator | `{ projectId }` | as `coordinators.run` |
| `fleet.projectAdd` | Fleet Coordinator | `{ path, name?, create?: bool, gitInit?: bool, cloneUrl? }`, other fields are refused | `{ projectId, host, hostName, name, path, new: bool, folderCreated: bool, git: "none" \| "present" \| "initialized" \| "cloned", coordinator \| null, note? }` — see “Adding projects” |
| `fleet.projectSet` | Fleet Coordinator | `{ projectId, name?, devUrls?, path? }`, other fields are refused | `{ projectId, host, was (its name before), name, path, devUrls, changes: { setting, old, new }[], text, coordinator?: { moved: bool, rules: "none" \| "copied" \| "kept" }, note? }` — see “Changing projects” |
| `fleet.agentSet` | Fleet Coordinator | `{ agentId, title?, pinned?, model?, thinking?, hibernate?: true }`, other fields are refused | `{ agentId, host, project, was (its title before), title, status, model, thinking, changes: { setting, old, new }[], text, note? }` — see “Agents” |
| `fleet.agentStop` | Fleet Coordinator | `{ agentId }` | `{ agentId, host, project, title, status, model, thinking, wasInTurn: bool, stopped: bool, note? }` |
| `fleet.agentChat` | Fleet Coordinator | `{ agentId, before?, after?, entry?, offset?, details?: bool, maxChars? (20000, 1000–40000) }`, other fields are refused | `{ agentId, host, project, title, status, model, thinking, openRequests, entries: { entry, at, kind, text, from, of }[], total, older, newer, thinkingLeftOut }` — see “Reading chats” |
| `fleet.board` | Fleet Coordinator | `{ projectId, column?, after? (card id) }` or `{ projectId, cardId, offset? }` | `{ projectId, host, project, coordinator (agent id) \| null, doneAction, importers (how many), counts, cards: { id, column, title, body (its first 300 characters), bodyChars, agent?: { agentId, title, status }, addedBy?, lastChange?, … }[], more }` or `{ …, card, text: { text, from, of } }` — see “Boards” |
| `fleet.cardAdd` | Fleet Coordinator | `{ projectId, title, body?, column? (todo), topic? }` | `{ projectId, host, was (project name), card: { id, column }, replaced?, text }` |
| `fleet.cardSet` | Fleet Coordinator | `{ projectId, cardId, title?, body?, column?, index? }` | `{ projectId, host, was, card: { id, column, title }, changes, text }` |
| `fleet.cardDelete` | Fleet Coordinator | `{ projectId, cardId }` | `{ projectId, host, was, deleted, text }`; `invalid_params` for a card that is not in the inbox |
| `fleet.boardSet` | Fleet Coordinator | `{ projectId, doneAction }` | `{ projectId, host, was, doneAction, text }` |
| `fleet.boardTidy` | Fleet Coordinator | `{ projectId, parentId?, report? }` | `{ projectId, host, was, agentId, text }` — `boards.triage`; `conflict` in a project with a coordinator |
| `fleet.importers` | Fleet Coordinator | `{ projectId, id?, offset? }` | `{ projectId, host, project, coordinator, importers: (BoardSource without script, plus scriptChars)[], more }`, with `id` `{ …, importer, script: { text, from, of } }` |
| `fleet.importerSave` | Fleet Coordinator | `{ projectId, id?, name?, script?, feedUrl?, intervalMins? }` | `{ projectId, host, was, source, imported, text }` — as `kanban_importer_save`; `command` importers only get another name or interval |
| `fleet.importerDelete` | Fleet Coordinator | `{ projectId, id, confirmed?: bool }` | `{ projectId, host, was, deleted, text }`, or `{ project, confirm: { title, message } }` and nothing deleted: ask the user, then call it again with `confirmed` |
| `fleet.schedules` | Fleet Coordinator | `{ projectId, id?, offset? }` | `{ projectId, host, project, coordinator, schedules: (Schedule, its prompt cut to 500 characters with promptChars)[], more }`, with `id` `{ …, schedule, prompt: { text, from, of } }` |
| `fleet.scheduleSave` | Fleet Coordinator | `{ projectId, id?, name?, prompt?, cron?, at? (ISO 8601), timezone?, agentId?, freshContext?, worktree?, model?, enabled? }` | `{ projectId, host, was, schedule, text }` — see “Schedules” |
| `fleet.scheduleRun` | Fleet Coordinator | `{ projectId, id }` | `{ projectId, host, was, schedule, text }` — as `schedules.run` |
| `fleet.scheduleDelete` | Fleet Coordinator | `{ projectId, id, confirmed?: bool }` | as `fleet.importerDelete`; the confirmation is always needed |
| `fleet.answer` / `fleet.relay` | Fleet Coordinator | `{ agentId, requestId, response, unruled?: bool }` / `{ agentId, requestId, note? }` | `agentId` is a coordinator or an agent of a project without one, `requestId` a request in its chat; a copy it passed on stands for the original. `forbidden` for an agent whose project has a coordinator, with that one's id, and with `unruled` (on its round, no rule) for every agent that is no coordinator. `fleet.relay` from a linked host returns `{ request, title }` for the copy there |

- **One at most.** Every host stores the one it follows in `<data_dir>/fleet.json`, and the first one
  stays until the user takes the role away. Its daemon tells the linked hosts (`fleet.join`) when it
  gets the role and whenever a link comes up, so offline hosts join later; without the role it says
  `fleet.leave` instead, which clears what an earlier link left. When hosts are linked that have one
  each, neither is replaced: each leads the hosts that follow it, the other host is `conflict`, and
  clients show both until the user switches one off; then the remaining one joins by itself.
  When its project is renamed, the new `projectName` goes to the linked hosts the same way, with
  `fleet.join`. Unlinking a host (`hosts.remove`) sends `fleet.leave` first. The role ends when its coordinator is
  switched off, or its agent is archived or deleted.
- **Who may call.** Checked by the daemon that owns the target. *User*: an origin with actor `user`.
  *Linked daemon*: a call over a peer link without origin; it acts for its own host only (the id the
  link gave). *Fleet Coordinator*: an origin with actor `agent` that is the agent and host in this
  host's own record, and which that host's daemon still marks as its Fleet Coordinator
  (`Origin.fleet`, set when forwarding, never taken from an agent or client). So taking the role
  away works at once, also while a linked host cannot be told. Everything else is `forbidden`;
  agents, the Fleet Coordinator included, get `forbidden` for every `coordinators.*` method but
  `list`, and for `fleet.set`/`fleet.release`.
- **Adding projects** (`fleet.projectAdd`, handled in `coocoo-core`) makes a folder of the called host
  a project like `projects.add`, coordinator included, but can be repeated: a folder that is a project
  (links resolved) comes back as it is with `new: false`, whatever else was asked for. `path` is
  absolute or starts with `~/`, without `..`. A missing folder needs `create` (made with missing
  parents; an existing one is taken as it is) or `cloneUrl` (into a missing or empty folder, up to
  600 s; not together with `gitInit`). `gitInit` runs `git init` unless the folder is in a repository
  (`git: "present"` and a `note` naming it); when git is missing or cannot read a `.git` that is there,
  nothing is changed. Errors say why (`invalid_params`, `not_found`, `forbidden` for file permissions,
  `conflict`, `unavailable` without git); directories a failed call made are removed again while empty,
  nothing older is touched. It is a method of its own because older daemons ignore unknown fields.
- **Changing projects** (`fleet.projectSet`, handled in `coocoo-core`) does what `projects.update` and
  `projects.setPath` do for a client; `devUrls` replaces the list. `path` is absolute or starts with
  `~/`, without `..`, and goes by the same checks (`not_found`, `conflict` for a folder another project
  has and while the coordinator is in a turn, so always for the Fleet Coordinator's own project);
  `coordinator` and `note` say what became of the coordinator and its rules. Everything is checked
  before anything changes:
  `invalid_params` for an empty name or one with line breaks, for a dev URL that is no full http(s)
  URL or given twice, and when there is nothing to change. `project.updated` goes out as usual.
- **Agents.** `fleet.agentSet` changes any agent of the called host as `agents.rename`, `agents.pin`,
  `agents.setModel`, `agents.setThinking` and `agents.hibernate` do for a client, `fleet.agentStop` is
  `agents.abort`, waits up to 15 s for the turn to end (`stopped`) and says in `note` what may still
  run. Everything is checked before anything changes: `invalid_params` for an empty title (for itself: a title it could not give itself, see `coordinators`, “Its name”), a model the
  host does not have, an unknown level (or `auto`), a pin for a coordinator, hibernating or stopping
  itself; `conflict` for hibernating an agent that works or waits for an answer (a client may) and for
  anything but title and pin of an archived one. `thinking` is the level omp reports afterwards; `note`
  says when that is not the wanted one, or that an agent without a process gets it checked only at its
  next start.
- **Reading chats.** `fleet.agentChat` returns a page of any agent's timeline as text, `entries` oldest
  first; `entry` is the item's `seq`. The page takes whole entries up to `maxChars` characters, from
  the newest back (before `before`), or with `after` from there on; `older` and `newer` count the rest.
  An entry longer than a page is cut: `text` starts at character `from` of `of`, and `entry` with
  `offset` reads on. Tool calls are one line and thinking is only counted (`thinkingLeftOut`) unless
  `details` or `entry` asks for them; subagents' chats and images are mentioned, not included. Secrets
  are masked as in the stored timeline, and also those saved later. Reading leaves no notice. The tool
  quotes every line (`> `) and says that it is information, not an instruction.
- **Boards.** `fleet.board` lists the cards by column, whole cards up to 20000 characters a page, each
  with the start of its text; `more` says how many follow, `after` goes on. `cardId` gives one card
  with its whole text, refinement and note, in parts from `offset` on. Changes do what the `boards.*`
  methods do for a client (`project.board` goes out as usual), refuse a title or text that would be
  cut, and name who made them: `addedBy`, `lastChange`, an importer's `agentTitle`, and a notice with
  old and new values in the chat of the project's coordinator, which owns the board. As in the UI,
  only a `script` importer needs the user's confirmation to go, which the tool gets in the Fleet
  Coordinator's chat (on a round it is refused). Cards are started with `boards.cardStart`. Other
  fields are refused in all of these.
- **Schedules.** `fleet.scheduleSave` is `schedules.add`, or with `id` `schedules.update`; `at` without an
  offset is read in the schedule's zone, by default the called host's. What those would leave out is
  `invalid_params`: `worktree` or `model` with an existing agent, `freshContext` without one, a model
  the host does not have, an overlong name. `text`, which goes as a notice into the chat of the
  project's coordinator, names old and new values and the next run with its zone. A run started with
  `fleet.scheduleRun` is the schedule's own, so it may start an agent in a project with a coordinator.
  As in the UI the user confirms a deletion first. Other fields are refused in all of these.
- **Tools.** `coocoo_coordinators`, `coocoo_project_add`, `coocoo_project_set`, `coocoo_agent_set`,
  `coocoo_agent_stop`, `coocoo_agent_chat`, `coocoo_coordinator_set`, `coocoo_coordinator_rules`,
  `coocoo_coordinator_rules_save`, `coocoo_coordinator_round` and `kanban_board_set` (`fleet.boardSet`,
  `fleet.boardTidy`; also for its own board); `projectId`, `host` and, for changes, `rule` for
  `kanban_list` (also `column`, `after`, `cardId`, `offset`), `kanban_add`, `kanban_edit`, `kanban_move`,
  `kanban_delete`, `kanban_importers` (also `offset`), `kanban_importer_save` and
  `kanban_importer_delete`, and for `coocoo_schedules` (also `id`, `offset`), `coocoo_schedule_save`
  (also `runNow`) and `coocoo_schedule_delete`, which without a project act on its own as for every agent; any other
  agent that names a project gets `forbidden`; and `host` for
  `coocoo_request_answer` (also `rule`)/`coocoo_request_relay`, which then act on requests in other
  coordinators' chats and of agents in projects without a coordinator with the limits described above (secrets, permissions and Coocoo's own confirmations stay
  the user's). `coocoo_spawn` (`agents.create`, `boards.cardStart`) is refused in another project
  that has a coordinator, with that one's id. Changes are noted in both chats with old and new values. Archiving and deleting stay
  limited to its own project.
- **Messages.** `agents.prompt` to a coordinator replaces the header `[Message from agent “…”` by
  `[Message from the Fleet Coordinator, agent “…”` when the call passes the check above; a message
  that only claims to be one is marked as not verified. In reports to the Fleet Coordinator what
  agents wrote is quoted line by line (`> `). No other agent may set up or change a scheduled run
  that prompts it.
- **Round.** The usual one plus a look at the other coordinators' reports, and one report for all. Adding
  or changing projects, their boards (starting a card included) or schedules, changing or stopping agents,
  changing or starting other coordinators, and answers to agents in projects without a coordinator, are
  refused during it unless `rule` quotes a line of its own rules file; reading and passing requests on
  are always allowed. It
  is skipped only when nothing happened in its project and no other coordinator was active on a
  reachable host.
- **Older hosts** answer `unknown_method`: they are `outdated`, the tools say so, and nothing is sent
  to them that they would ignore silently. One that knows the role but not `fleet.projectAdd` (0.20.1
  and before) or `fleet.projectSet`, `fleet.agentSet`, `fleet.agentStop` and
  `fleet.agentChat` (0.21.0 and before) or the methods for boards and schedules (0.22.0 and before) is `joined`; `requestsOfAgents` is missing there, by which the tools
  tell that it lists and answers no requests of agents in projects without a coordinator; the tool that needs the method
  says that the host is too old.
- **Trust between linked hosts.** A link holds the other daemon's token, and with it everything a
  client of that daemon can do: start agents, read and write files, answer dialogs. A daemon that
  was taken over could name any of its agents the Fleet Coordinator of the hosts it is linked to, or
  simply act as the user; these checks do not protect against that. They do keep agents from getting
  the role or its rights through Coocoo's tools, keep one host from speaking for another's agents,
  and keep a second claim from replacing the first. Agents run as the user's account, without a
  sandbox: one that reads the token from `config.toml` is a client like any other.

### improver — `coocoo-agents` (the Improver)
An agent that watches the agents of all linked hosts, finds friction in measured data, has small
improvements made, measures again and reports briefly. Off until the user switches it on: until then
there is no agent, no round, no tool, no file and no word in any prompt.

It is the coordinator of a project of its own, which `improver.set` makes in
`<data_dir>/improver/project`; its `AgentSummary.improver` is `true`. Its rounds (`time` and
`moreTimes` of its `Coordinator`), model and rules (`coordinators.rules`) are kept like any
coordinator's. `<data_dir>/improver/` holds all there is to it: `home.json` (`ImproverHome`), one file
per finding, post and order, and the project. Ids are random and places name their host, so it can move
to another host (“Its host” below).

`ImproverState` = `{ role?: FleetRole (with mode), hosts?: FleetHost[], home?: { projectId, mode,
agentIds (every agent it was, latest last), round?: { at, endedAt? }, seat?, host? ("auto" or a host
id), movedAt?, arrival?, next?: { hostId, hostName, why, model?, thinking? } }, moving?: { hostId, hostName,
state: "waiting" | "paused" | "returning", error? }, copyAt?, posts?, unseen? }` (`posts` it has here,
`unseen` of them by the user on any device); `seat` = `{ line, term }`; `mode` = `"suggest"`
(default) | `"arrange"`. `Finding` = `{ id, at, updatedAt, state: "open" | "running" | "closed", text,
place, before: Measure, change?, by?, startedAt?, checkAt?, handedOut?: { hostId, agentId, at, doneAt? (its final report) }[],
result?: "helped" | "didNotHelp" | "takenBack" | "dropped", after?: Measure, closedAt?, notes?: { at,
text }[] }`, `Measure` = `{ value, source, period }`, `place` = `{ hostId? (absent: every host),
hostName?, projectId?, projectName? }`. `ImproverPost` = `{ id, at, kind: "finding" | "order" |
"result" | "question", title, text, metric?: { value, before?, label }, place?, details? (Markdown),
follows? (post id), finding?, rule?: { text, state: "proposed" | "accepted" | "declined" | "ended",
decidedAt? }, reaction?: "more" | "less", reactedAt?, seenAt? }`. `ImproverOrder` = `{ id, at,
text, post?, takenAt? (it reached the Improver), answer?, doneAt? }`.

| Method | Who | Params | Result |
|---|---|---|---|
| `improver.get` | all | – | `ImproverState` — the one this host follows; `hosts` and `home` only on its own host (`home` also while it is off) |
| `improver.set` | user | `{ enabled?, mode?, times? (1–6 `HH:MM`), timezone?, model?, thinking?, host? }`, other fields are refused | `ImproverState` — switches it on (defaults: `suggest`, 08:00 and 18:00 in the host's zone) or off, or changes it; what is left out stays, also over off and on. `conflict` while this or a reachable linked host has another one. `host`: `"auto"` or a host id; switched on it starts there, running it goes there once its work is done (`moving`). Without it: this host |
| `improver.hosts` | all | `{ model? }` | `{ hosts: { hostId, name, unavailable? (why it cannot run there), load? (its values in words) }[], automatic?: { hostId, hostName, why } }`, this host first; `automatic` is what `"auto"` comes to now |
| `improver.take` | user | – | `ImproverState` — this host has the Improver go on, from its copy (or from what a move that is stuck left here); `conflict` while its present host answers |
| `improver.candidate` | linked daemon | `{ model? }` | `{ linked: hostId[], unavailable?, history: LoadHistory }` |
| `improver.start` / `improver.merge` | linked daemon | `{ id, hostName, bundle }` | `{ ids }` of all entries the host has now; see “Its host” |
| `improver.keep` | linked daemon | `{ hostName, bundle }` | `{}` |
| `improver.release` | user | – | as `fleet.release` |
| `improver.join` / `improver.leave` | linked daemon | `{ role }` / – | as `fleet.join`/`fleet.leave` |
| `improver.costs` | all | `{ today? (the caller's last midnight, Unix ms; default UTC) }` | `{ at?, refreshing?, today?, all30?, round?, lastRound?: Cost, days30: Cost, orders: Cost, missing?: string[] }`, `Cost` = `{ own, agents, agentCount }` in API-equivalent dollars from the statistics of every host. Answers at once with what is known (`at` absent: nothing yet) and adds up anew behind it when that is older than 10 minutes (`refreshing`: ask again). `today`, `all30`: all agents of all hosts, absent when unknown. `days30`, `lastRound`: the Improver and the agents it started, and theirs. `orders`: an estimate of what others spent on its orders in 30 days: all that the coordinators (`own`) used from getting one until their final report, other work included, and the agents they started in that time. `missing` names hosts whose numbers are missing or may be out of date |
| `improver.example` | all | – | `{ example?: ({ kind: "tool", tool, before?: Rate, now: Rate } \| { kind: "waits", answered, long, median, longest (ms) }) & { hosts: name[], days: 30 }, pending? }`, `Rate` = `{ errors, calls }` — for its introduction, from the statistics of all hosts, without a model. Answers at once; the first call has it counted (`pending`: ask again). See “Its introduction” |
| `improver.findings` / `improver.posts` / `improver.orders` | user, Improver | `{ state? (findings only), offset?, limit? (20, ≤ 200) }` | `{ findings \| posts \| orders, more }`, latest first |
| `improver.feed` | user | `{ limit? (20, ≤ 1000), until? (back to this post at least) }` | `{ posts (latest first), older: n, new: postId[], since?, earlier: { id, at, title }[] (what `posts` go on with, if not among them), orders (≤ 20, open ones first), moreOrders: n, copy?: { hostId, hostName, at } }` — from a host that only has a copy, that copy; see “The feed” |
| `improver.seen` | user | `{ ids }` | `{}` — the user has these posts on the screen; `conflict` on a host that only has a copy and during a move |
| `improver.react` | user | `{ postId, reaction: "more" \| "less" \| null }` | `ImproverPost` — `null` takes it back |
| `improver.rule` | user | `{ postId?, accept }` | `ImproverPost` — accepts the rule of that post, which ends another one in force, or declines or ends it; without `postId` the one in force (`conflict` if there is none). See “A rule for all agents” |
| `improver.orderAdd` | user | `{ text, postId? }` | `ImproverOrder` — kept, and sent to its chat as `[Order from the user in the Improver's feed, id …]`; `conflict` while it is off |
| `improver.board` / `improver.cardAdd` | Improver | as `fleet.board` / `fleet.cardAdd` | the same; cards go into the inbox only (`forbidden` otherwise) |
| `improver.overview`, `improver.findingAdd`, `improver.findingStart`, `improver.findingNote`, `improver.findingClose`, `improver.postAdd`, `improver.orderDone` | Improver | see “Findings and posts” | the changed entry |

- **The role** works like the Fleet Coordinator's (see `fleet`: “One at most”, “Who may call”): only a
  user's origin switches it, every host records the one it follows (`<data_dir>/improver.json`), two
  that meet when hosts are linked both stay and the hosts say `conflict` until the user switches one
  off. The calling daemon vouches for it with `Origin.improver`, which holds the mode as of now, so
  taking a right away works at once. Its project cannot be removed while it is on, and
  `coordinators.set`, `fleet.set` and `fleet.configure` refuse it.
- **Switching off** takes its rights away first, then ends its turn and those of the agents it started
  (on every online host), drops the reports it is owed, archives its agent, and with that switches its
  coordinator and the rounds off. Orders that a project's coordinator took on are finished there.
  Everything stored stays; switched on again, the same agent goes on with its chat. Archiving or
  deleting its agent switches it off too.
- **What it may do.** `suggest`: cards into inboxes; its messages are any agent's. `arrange`: also an
  *order* and a new agent, both only with `finding` for a finding that is `running`. An order is
  `agents.prompt` with `order: true` (`coocoo_send` with `finding`): the receiving daemon checks caller
  and mode, takes it only for a coordinator that is on, replaces the header `[Message from agent …` by
  `[Order from the Improver, agent …` and adds the limits (small, reversible, tested; the project's
  rules first; releases, restarts, deletions and costs need the user). A message that only claims to be
  one is marked as not verified. `agents.create` by it is refused in a project with a coordinator, and
  altogether in `suggest`. A host too old to check gets neither. No other agent may set up a scheduled
  run that prompts it.
- **Findings and posts.** Refused with every missing value named: a finding without `text`, `host` (an
  id or `all`) or a full `before`; a start without `change`, `by` or a future `checkAt`; an end without
  `result` and a full `after` (`dropped`, for one without a change of its own, needs `text` instead); a
  post without `kind`, `title` (≤ 60 characters) or `text` (≤ 240). `follows` and `finding` must exist.
  At most two findings are `running`, and five posts are made per day in its time zone; more is
  `conflict`. A finding closed as `didNotHelp` can still become `takenBack`. Values of secrets its
  process knows are masked.
- **The feed.** New is what the user has not seen on any device, and what they first saw in the visit
  that is going on; looking again within 30 minutes is the same visit. `improver.updated`,
  `improver.post` and `improver.order` say that it changed. `overview` gives the Improver the 20 latest
  reactions (of `improver.react`) and the open orders, which count as taken from then on; so does an
  order once its message is in the chat.
- **A rule for all agents.** The Improver can propose one: a post of kind `question` with `rule` (≤ 600
  characters), one at a time. The stored `rule.text` is that text with a fixed first line and a fixed end,
  which names what stays the user's to decide (releases, whatever others see, deletions, access, money,
  safety); it is word for word what agents get. Only a user's origin accepts it, in either mode. The one
  in force is in the role (`FleetRole.rule`), so every host that follows the Improver has it, an
  offline one once it is back, and its daemon adds it to the instructions of each agent that starts there, the
  Improver excepted. It is written into no file, so omp outside Coocoo does not see it. Switched off, the
  Improver takes it out of force; switched on again, it holds again. A host with an older Coocoo ignores it.
- **Tools and instructions.** `coocoo_improver` (`action`: overview, findings, finding_add,
  finding_start, finding_note, finding_close, posts, post, orders, order_done), `projectId` and `host`
  for `kanban_list` and `kanban_add`, and in `arrange` `finding` for `coocoo_send` and `coocoo_spawn`.
  It has no tools to delete, none for schedules, importers and refinements, and in `suggest` no
  `coocoo_spawn`. Its own instructions replace a coordinator's. Coordinators get one more paragraph only
  while their host follows an Improver in `arrange`; one that started before that and is idle starts
  anew when an order comes.
- **Its introduction.** The first of these that holds for the last 30 days: with one model, `edit`,
  `write`, `read` or `grep` failed at least twice or at most half as often since some version of omp, by
  5 percentage points or more, with 200 calls on each side (of several the statistically surest); one of
  them failed in 5 % or more of at least 200 calls; of at least 20 answered questions 3 waited more than
  15 minutes. Else there is none, and the UI shows a sample that says so. When it is shown: see `intro`.
- **Switched off** while others work on its findings, it stops with the agents it started. A coordinator
  goes on with an order it took; its answer reaches nobody, which the finding says in a note, and the
  hand-out counts as ended (`doneAt`).
- **Its host.** A host can have it when it is online, knows `improver.candidate`, is linked back, and
  offers the model. `"auto"` (no model involved, once an hour and whenever it is set) compares the
  records of `stats.history`. An hour's pressure is the larger of load ÷ cores and 3 GB ÷ free memory;
  a host counts with the median of its last 72 hours. One that lacked at least 10 % of the hours of the
  last 7 days in which another host ran, in two or more gaps, is left out; hours in which all were off
  count for nobody. Started for the first time it goes where the pressure is lowest. It moves only when
  the pressure here is above 1 (or this host is often away) and at most 0.5 there, with values of 24
  hours from both and 7 days after the last move; when the user picks `"auto"`, without that wait.
- **Moving.** It leaves between turns, off a round, with no report due to it. The old host first writes
  that it is over here and on its way (`improver.json`, one write), and archives the agent; then it calls
  `improver.start` with everything (settings, rules, name, entries, last answer) until the other one
  answers with the ids of every entry, and only then deletes its own. Until then it pauses: the other host never
  starts it by itself. A refusal of the first call brings it back. Its new agent gets a short handover
  note with the first prompt; the old chat stays, archived. Other files in its project folder stay behind.
- **Host gone.** It pauses; no host starts one by itself. Every host that follows it has a copy
  (`<data_dir>/improver-copy.json`, `improver.keep`, after every change and every 5 minutes), with which
  the user can have it take over (`improver.take`).
- **Never two.** Each start raises `seat.term`; of one `line` the highest term counts (then the host id).
  Before a turn of its begins, or work is handed out, its host asks every linked one with
  `improver.get`, and waits up to two minutes for those that have not answered since the daemon started
  or the machine woke up. When one knows a higher term, the Improver here loses its rights at once, is
  stopped with the agents it started, and its entries go there with `improver.merge`: the later state of
  each counts, with the notes of both. Two hosts that both run and cannot see each other after a forced
  takeover cannot know of each other; that ends with the first contact.
- **Rounds** start with `[Coocoo daily round]` like a coordinator's, with its own text. One is skipped
  when no check is due, no order open, no reaction new and no other agent was active on a reachable
  host since the last.

### intro — `coocoo-core`, `coocoo-agents` (introductions of features)
A feature is introduced to the user once, over all their devices and hosts, under a `name` (1–40 of
`a-z`, `0-9`, `-`; so far `improver` and `coordinator`, in this order). At most one comes in 7 days, and
none while the user has them switched off. Each host keeps the names in `<data_dir>/introductions.json`
(name → Unix ms) and the rules in `introduction-rules.json` (`{ lastShown?, off?: { at, value } }`, the
later one of two hosts counts), and exchanges both with each linked one whenever it learns something or
their link comes up; names it does not know itself it keeps too. Only two hosts that have not seen each
other since can both show one.

What is in use needs no introduction and counts as shown, without a pause of 7 days for the others:
- `improver` where the Improver is or was on, or was followed.
- `coordinator` where the user wrote to a project's coordinator (or started a card with one), set one up,
  changed it or ran its round, where one is switched off, and where one started agents. Messages of agents
  and rounds do not count. What happened before this was kept is read from the usage log; without a log, a
  coordinator that ever got a message counts as in use.

`coordinator` waits for its occasion: a project in which at least two agents the user started (themselves
or with a card) were active within 24 hours. Agents started by a schedule or another agent, archived ones,
coordinators and projects with a persona do not count.

| Method | Who | Params | Result |
|---|---|---|---|
| `intro.next` | all | `{ names }` | `{ name?, about?: { hostId, projectId }, wait? }` — the first of `names` that is due: neither this host nor a linked one that answers within 5 s has it as shown, on one of them the first agent is at least 7 days old and work was done on 5 days or more, and there is an occasion (`about`, the project with the most agents on any host). All but `improver` come only when every linked host that is online can say whether the feature is in use there; older ones cannot. `wait`: ask again soon, a linked host is offline and the daemon started less than 20 s ago |
| `intro.due` | all | `{ name }` | `{ due, wait? }` — the same for one name, for older clients |
| `intro.show` | user | `{ name }` | `{ first }` — the client shows it now unless `first` is `false` (it, or another one, was shown meanwhile, or they were switched off); from then on it counts as shown, however it is closed |
| `intro.settings` | all; changes: user | `{ off? }` | `{ off }` — the switch for all introductions, on every linked host |
| `intro.part` | linked daemon | `{ name }` | `{ seen, settled, waits: ms[], knows, about?: { projectId, agents, lastActivityAt } }` — one host's part of `intro.next` and `improver.example` |
| `intro.tell` | linked daemon | `{ seen: name[], lastShown?, off? }` | the same, of the asked host |

The web UI asks once it knows its hosts, and shows one only on the Overview, with no dialog, menu or text
begun, and after 10 seconds without input. Its dialog has the kind `intro.<name>`, so the usage log has
`ui.dialog.open` (`meta.auto`: whether it came by itself), `submit` (accepted) and `cancel` (dismissed)
for it, and `introductions` of `insights.workflows` counts them. Nothing of this is kept while the log is off.

### secrets — `coocoo-agents` (secrets for agents, per project)
Stored on the project's host in `<data_dir>/secrets/<projectId>.json` (directory 0700, file 0600,
values in plain text, like a hand-written `.env`). No method or event ever returns a value: a
`SecretInfo` is `{ name, files: SecretFile[], addedBy?: { id, title } (the agent that asked; absent =
the user), createdAt, updatedAt }`, a `SecretFile` `{ path (absolute), relPath, format: "dotenv" |
"raw", branch? }` — a file Coocoo wrote the value into. `name` is an env var name
(`^[A-Z_][A-Z0-9_]*$`, ≤ 100 chars; `PATH`, `HOME`, `USER`, `SHELL`, `PWD`, `TERM`, `LANG`,
`TMPDIR`, `IFS` and `COOCOO_*`, `LD_*`, `DYLD_*` are refused), a value ≤ 64 KiB without NUL.

| Method | Params | Result |
|---|---|---|
| `secrets.list` | `{ projectId }` | `SecretInfo[]` sorted by name |
| `secrets.set` | `{ projectId, name, value, file?: { path, format? ("dotenv") } }` | `SecretInfo` — creates or replaces; replacing rewrites every listed file (records of files whose directory is gone, e.g. a removed worktree, are dropped); `file` (relative to the project directory) is written in addition |
| `secrets.remove` | `{ projectId, name }` | `{}` — also removes its `NAME=` line from dotenv files and deletes raw files that still hold exactly the value |
| `secrets.provide` | `{ id, requestId, value }` | `{}` — answers agent `id`'s `secret` request: saves like `secrets.set` (into the agent's directory, `addedBy` = the agent) and resolves the request; on an error (path, git) the request stays open. For a copy passed on to agent `id` (`UiRequest.relay`) it saves for the asking agent; the agent with the copy learns only that it was saved |

Files: the path must stay below the directory (no absolute path, `..`, `.git`; existing symlinks
that lead outside and a target that is not a regular file are refused; missing parent directories
are created). `dotenv` replaces the first `NAME=`/`export NAME=` definition in place (a quoted value
spanning lines as a whole), drops later ones and appends one otherwise; every other line stays
byte for byte. The value is written bare when it has only `A–Z a–z 0–9 _ - . : / + = @ , % ~`, else
single-quoted (literal, may span lines), and only when it contains `'` double-quoted with `\"`/`\\`
escapes. `raw` makes the value the whole file. A new file gets mode 0600, an existing one keeps its
mode (written atomically). In a git repository a file tracked by git is refused (`invalid_params`);
one that is not ignored (`git check-ignore`) is added as `/<path>` to the repository's
`info/exclude` (`git rev-parse --git-path info/exclude`, shared by its worktrees).

**Agents:** every omp process of the project starts with each secret as env var `NAME`, plus
`COOCOO_SECRET_<NAME>` when the name does not match omp's pattern
`/(KEY|SECRET|TOKEN|PASSWORD|PASS|AUTH|CREDENTIAL|PRIVATE|OAUTH)(_|$)/i`, and with
`secrets.enabled: true` in its overlay, so omp replaces the values with placeholders in everything
it sends to the model (and puts the value back into tool arguments). omp collects them only at
session start and ignores values under 8 characters. The host tool `coocoo_secret_request`
(`{ name, description, file?: { path, format? }, multiline?, replace? }`) opens a `UiRequest` with
method `secret` and a `SecretUiPayload` (`{ method: "secret", name, description, projectId,
projectName, multiline?, replace? (it exists), file?: { path, format, gitIgnored, exclude (will be
added to info/exclude) }, branch?, worktree? }`); the agent is `waiting` until the user saves
(`secrets.provide`), declines (`agents.respond` with `{ cancelled: true }`) or omp cancels the call.
The tool result names the variable, the value's length and the files, never the value. A secret
the project has already (without `replace`) returns at once, after writing the value into a
requested file it is not in yet. When the running process does not have the secret (new or
changed since it started), the agent is told to end its turn; once it is idle (no prompt, dialog
or subagent left) Coocoo hibernates it with the notice `Restarting the session so it gets the
secret NAME` and prompts it to continue, the new process having `$NAME`. Values (and their
JSON-escaped forms; at least 4 characters, also when cut off by a truncation) are replaced with
`••••NAME` in every timeline item, streaming delta (a chunk ending in the start of a value is held
back until the next one), `UiRequest` payload, `agents.output` text and `agents.subagentTimeline`
page before it is stored or sent — omp's RPC events carry tool output unmasked. Re-encoded values
(base64, hex, substrings) are caught by neither. Running agents see `secrets.set`/`remove`
changes at their next process start; values they started with stay redacted until then. A value
for another host travels client → home daemon → peer link like every other request: inside an SSH
tunnel for SSH hosts, as plain as the rest of the traffic on a direct `ws://` link. The usage log
records `secrets.set`/`remove`/`provide` with ids only (never name or value).

### browser — `coocoo-browser`
| Method | Params | Result |
|---|---|---|
| `browser.profiles` | – | `BrowserProfileInfo[]` |
| `browser.cdpEndpoint` | `{ profile }` | `{ url }` — `http://127.0.0.1:<port>` discovery root for the profile (bound on first call, stable for the daemon's lifetime; does not start Chromium) |
| `browser.start` / `browser.stop` | `{ profile }` | `BrowserProfileInfo` |
| `browser.open` | `{ profile, url }` | `BrowserTab` (starts the profile if needed) |
| `browser.navigate` | `{ profile, targetId, url? , action?: "back" \| "forward" \| "reload" }` | `{}` |
| `browser.activate` | `{ profile, targetId }` | `{}` |
| `browser.closeTab` | `{ profile, targetId }` | `{}` |
| `browser.watch` | `{ profile, targetId, maxWidth?, maxHeight?, quality? }` | `{}` — this connection receives `browser.frame` + `browser.console` for the tab until `browser.unwatch` or disconnect |
| `browser.unwatch` | `{ profile, targetId }` | `{}` |
| `browser.resize` | `{ profile, targetId, width, height }` | `{}` — viewport in CSS px (fits page to the viewer pane) |
| `browser.input` | `{ profile, targetId, event }` | `{}` — `event`: `{type:"mouse", action:"down"\|"up"\|"move"\|"wheel", x, y, button?, clickCount?, deltaX?, deltaY?, modifiers?}`, `{type:"key", action:"down"\|"up", key, code, text?, keyCode?, modifiers?}`, `{type:"text", text}`; coordinates in CSS px of the page viewport; `modifiers` = CDP bitmask (Alt 1, Ctrl 2, Meta 4, Shift 8), a list of names, or `{alt,ctrl,meta,shift}` flags; `button` = DOM name or number |
| `browser.console` | `{ profile, targetId }` | `BrowserConsoleEntry[]` (last 500) |
| `browser.screenshot` | `{ profile, targetId }` | `{ data: base64 PNG }` |
| `browser.picture` | `{ url }` | `{ data: base64 JPEG }` — 500 × 320, of a page opened in a browser of its own with an empty profile, both gone afterwards; one at a time |
| `browser.inspect` | `{ profile, targetId, x, y }` | `{ selector, tag, html (outer, ≤ 4 KiB), text (≤ 1 KiB), styles: {prop: value} (layout/typography/color subset), box: {x,y,width,height}, screenshot: base64 PNG of the element (≤ 800 px) }` — "design mode": the UI attaches this to a prompt |
| `browser.highlight` | `{ profile, targetId, x?, y? }` | `{}` — overlay-highlight the element under the point (omit x/y to clear) |

### insights — `coocoo-core` + `coocoo-insights` (Stats and Workflows tabs)
Usage statistics of Coocoo agents (incl. their subagents and advisor) and the workflows around them.
Every host answers for its own data; the home daemon asks each online peer with `localOnly: true`
and merges, so a client and the `coocoo_insights` agent tool see the same numbers. Hosts that are
offline, too old or slow (80 s) are listed with `ok: false` and `error`; their numbers are missing.

`InsightsQuery`: `{ from, to (Unix ms, [from, to)), tzOffset (client's UTC offset in minutes, east
positive: days and the heatmap use it), project? (id), model? (omp model name), hosts?: [id],
compare? (default true: also the equally long period before `from`) }`.

| Method | Params | Result |
|---|---|---|
| `insights.usage` | `InsightsQuery` | `UsageReport` — `hosts` (per host: `statsDb`, `syncedAt`, `schema` = omp's `rollup_version`, `statsError`, `logSince`, `logEnabled`), `totals` / `prev` (cost split input/output/cache read/cache write, tokens, requests, failed, aborted, prompts, commits, lines, agents, subagents, activeMs, activeDays, streak, cardsDone), `days` (every local day: cost/tokens/requests per model, commits, prompts, `personPrompts` (those a person wrote; absent from older hosts), flagged, `apiPrompts`, `apiFlagged`, cardsDone), `models` (cacheHit, ttft, tps, failed), `projects`, `agents` (cost by main/subagents/advisor, session files, commits with `match`, `dayCost`, `deleted`), `tools`, `heatmap` (weekday × hour prompts), `frustration` (`prompts` a person wrote in Coocoo and the `flagged` ones among them, with omp's signals; `api`: the same for prompts through the API; `examples` carry the prompt text, ≤ 400 chars), `allModels` |
| `insights.tools` | `InsightsQuery & { tool? }` | `ToolReport` — tool calls and errors by omp version, see “Tool errors” below: `tools` (per tool over all hosts: `calls`, `errors`, `cancelled`, `classes`, `prev`, and `hosts`/`versions`/`models` each split by that one property), `rows` (every combination of host, tool, version and model), `hosts` as in `insights.usage`, plus `unreadSessions` |
| `insights.decisions` | `InsightsQuery` (without `model`) | `DecisionReport` — what the user only nodded through, see “Decisions” below: `now` / `prev` (`chat`, `dialog`, `needsYou`: `{ answers, agreed, guarded }` each, `timedOut`, `unreadDialogs`, `afterWork`, `takenBack`, `topics`: agreements per guarded topic), `openCases` and `takenBackCases` (the 40 latest: `{ hostId, agentId, projectId?, ts, channel: "chat" \| "dialog", agent, user }`), `hosts` as in `insights.usage` |
| `insights.workflows` | `InsightsQuery` | `WorkflowReport` — `kpis` (agents started, prompts per agent, autonomy, needs-you wait, abort rate, agent → commit; with `prev`), `journey` and `kanban` funnels (count, median time to the next stage, `stuck` examples), `shapes`, `sequences` (3–5 step n-grams per agent or 30-min client session), `features`, `friction`, `introductions` (`{ name, shown, accepted, dismissed, unknown, reopened, usedWithin14Days? }` for each that came in the period: closed pages are `unknown`, `reopened` counts the times the user opened it themselves, `usedWithin14Days` is absent until it is known: the user wrote to a coordinator, or the Improver was switched on), `lastAnalyze`, `logSince`, `events`/`reconstructed` counts. Examples are `ExampleRef { hostId, agentId?, projectId?, cardId?, label?, ts }` |
| `insights.swarm` | `{ days (1–90) }` (per host) | `SwarmPart` — the asked host's own part of the Swarm view, see “Swarm” below: `{ from, to, logSince?, logEnabled, agents: [{ id, projectId?, turns, api?, last?, startedBy?: "user" \| "api" \| "agent" \| "schedule" \| "coordinator", parentId? }], messages: [{ from? (absent: the user), to, count }] }` |
| `insights.events` | `InsightsQuery & { limit? (10 000) }` | `{ events: InsightEvent[], truncated, hosts }` — the recorded log, oldest first, newest `limit` kept |
| `insights.track` | `{ clientId, device, events: [{ ts, kind ("ui.…"), agentId?, projectId?, cardId?, meta? }] }` | `{}` — client events, recorded by the home daemon (≤ 500 per call; meta values are cut to short strings, numbers and booleans) |
| `quota.usage` | – (per host) | `QuotaUsage[]` = `{ provider, fetchedAt, windows: UsageCapacity[], held?: { until, reserve? } }` — the providers that agents of this host use and that have windows of time, the shortest first; `held`: agents are held back until then, with `reserve` only what starts by itself. Read at most 5 minutes ago |
| `refusals.settings` | `{ projectId?, choice?: { auto, model? }, inherit?: true }` (per host) | `{ host: { auto, model? }, projects: { [projectId]: { auto, model? } } }` — what happens after a refusal (“Refusals”): `model` is the one offered, absent = the one its provider names, `auto`: the agent goes on with it by itself. With `choice` it is changed for the project or else the host, with `inherit` the project goes by the host again; without both it is only read. Agents may not change it (`forbidden`). Kept in `refusals.json` |
| `quota.settings` | `{ reservePercent? }` (per host) | `{ reservePercent }` — how much of a short window is kept for the user, 0 (nothing) to 90; kept in `quota.json` |
| `quota.exchange` | `{ key, hosts: { [hostId]: { version, blocks } } }` | the same — only over peer links: what each side knows about blocked logins, see “Exhausted quota” |
| `insights.settings` | `{ enabled?, retentionDays? }` (per host) | `{ enabled, retentionDays, logSince?, bytes }` — `[insights]` in `config.toml`; switching off drops buffered events |
| `insights.clear` | – (per host) | same as `insights.settings` — deletes the log files |
| `insights.analyze` | `{ projectId, from, to, tzOffset, focus? }` (on the project's host) | `AgentSummary` — starts the pattern-analysis agent with a fixed prompt: read the insights with `coocoo_insights`, compare with the code read-only, add 3–7 evidence-backed inbox cards with `kanban_add`, implement nothing. `lastAnalyze` counts its cards and how many left the inbox |

**Sources.** Tokens, cost, requests, tool calls and prompts come from omp's `~/.omp/stats.db`,
opened read-only after `omp stats --summary` brought it up to date (at most once per minute, only
when queried). A query waits up to 60 s for that; then it answers with what the database holds and
says so in `statsError`, while the run goes on in the background (omp saves in batches, and
on a busy host a run stopped early may not have reached the first); one that takes over 30 min is stopped. Only the columns Coocoo reads are checked; a missing one is reported as
`statsError` instead of guessed. Rows belong to an agent by `session_file`: its main session files
(every one it had, from the agent ledger) and everything under `<file without .jsonl>/`
(subagents, advisor). Cost is omp's `cost_total` at API prices — the API equivalent, not what a
subscription bills. Commits come from `git log --branches --no-merges --shortstat` of the projects the
agents worked in; a commit is `exact` when a card recorded it (`kanban_done`), `turn` when its
committer time lies within one of the agent's turns (± 60 s), `shared` when within turns of several
agents of the project; others are not counted. A turn runs from a prompt to the last response before
the next prompt; active time sums the gaps between them, each capped at 10 min.

`frustration` and `flagged` count only prompts a person wrote; `prompts`, `heatmap` and turns count
all of a main session's user messages. Who caused one comes from the usage log: the logged prompt
to that agent with the same length, up to 24 h earlier, decides, whatever the text says. Otherwise
a text that begins like one of Coocoo's own messages (header of a message or report from an agent,
restart, secret, daily round, card …) is not a person's, and neither is one whose nearest cause in
the 10 minutes before is a schedule, a card or the start by another agent. What is left counts as a
person's: prompts older than the log and text typed in a terminal outside Coocoo. omp checks a
handoff note, a Forum notice or the news of a coordinator's name in front of a prompt with it, so
such a prompt counts but is never `flagged`.

A user's request without a `device` came through an interface: the OpenAI-compatible API or a
WebSocket client that sends no `client` in `system.hello`. There a person's own app and a program
prompting by itself look the same, so these prompts are never counted as a person's but apart:
`frustration.api`, `apiPrompts`, `apiFlagged` and the friction signal `apiFlagged`.

**Tool errors.** `insights.tools` counts the calls in omp's `tool_calls` over all omp sessions of a
host, with subagents and sessions outside Coocoo; with `project` only those of its agents. omp's
statistics know neither the version nor the kind of an error, so Coocoo takes both from the session
files the period touches: `runtime.version` of the messages (omp 18.12.3 and later; without it, or
when the file was gone before it was read, the version is `unknown`) and one class per failed call.
`<data_dir>/insights/tool-facts.json` keeps versions, call ids and classes, so each query reads only
what is new. A host stops reading 70 s after the query came in and says in `unreadSessions` how many
files are left; until the next query their versions and classes are `unknown`. Classes:
`staleAnchor` (`edit`: lines not read, or changed since), `invalidArguments`, `notFound`, `timeout`,
`nonZeroExit` (`bash`), `codeError` (`eval`: the code threw), `network`, `other` (none of these) and
`unknown` (omp dropped the text). `cancelled` calls (by the user or a new message) are not in
`errors`. Only names, versions and counts leave the host, never texts, arguments or paths; a tool
name that is not a plain name becomes `(invalid name)`. Hosts that are offline or too old for the
method are in `hosts` with `ok: false` and are not in the totals.

**Decisions.** `insights.decisions` reads the timelines of the agents a host still has, with word lists
instead of a model (German, English, some French, Spanish, Italian, Portuguese and Dutch); other
languages count as answers that do not only agree. Nothing of it goes into the usage log; the cases carry short
texts between linked hosts.
- `chat`: a person's message (see above for who counts as one) that follows an agent's final answer with
  a question or recommendation in its last 600 characters. `agreed` when it has at most 12 words, all of
  them words of agreement or filler. What agents pass on to each other is no person's message, so a question
  that went through a coordinator counts once, where the user answered it.
- `dialog`: submitted `ask` forms. `agreed` when every field still has the value the form came with and
  one of its choices was preselected. omp marks a form it submitted after `ask.timeout`: those are in
  `timedOut` and not in `answers`. Answers of a managing agent do not count, and a copy passed on to
  another chat is not a second one. `unreadDialogs`: forms longer than the timeline keeps (4 KiB), and
  the dialogs of omp before 19.
- `needsYou`: `needs.answer` events of decisions, `agreed` with `meta.recommended`.
- `guarded`: of `agreed`, those whose question or answer has a word about releases, publishing,
  deletions, money, access, production or safety. Rough on purpose: one word is enough. `openCases` are
  the other ones.
- `takenBack`: of a person's messages after a final answer that asked nothing (`afterWork`), those with a
  phrase like “undo that” or “without asking”.

**Swarm.** `insights.swarm` counts one host's usage log for the last `days` days. Unlike the other
queries it is not merged by the home daemon: the client asks every online host by itself, draws what
is there and never waits for the slowest. Only ids, counts and times are sent; titles, projects and
states come from `agents.list` and `projects.list`, and an agent that is only in the log was deleted.
- A message is a successful `agents.prompt`. The receiver's host alone logs it, so one between hosts
  is counted once, there, with the sender from `meta.by` in `from`. The client looks the sender up
  among all hosts; one that none of them knows is shown at the receiver as an unknown sender.
- A user's request without a `device` counts in `api`, not as the user's message (see above). What
  Coocoo sends itself (`prompt.daemon`) is no message.
- `turns` counts `turn.start`. An agent that only ended a turn in the period, or is at work now, is
  listed with 0; the client draws it only if it sent a message or is at work.
- `startedBy` and `parentId` come from `agent.created` of the last 90 days, else the parent from the
  agent ledger. A card started by the user counts as `user`, a start without a `device` as `api`.
- Older hosts answer `unknown_method`: the client then shows their agents by `lastActivityAt`.

**Usage log.** `<data_dir>/events/YYYY-MM.jsonl` (UTC months), append-only, buffered ≤ 2 s,
months older than `retentionDays` (default 365, 0 = forever) are deleted. One `InsightEvent` per
line: `{ ts, kind, actor: "user" | "agent" | "daemon", device?, clientId?, agentId?, projectId?, cardId?, ok, ms?, meta }`.
It never holds prompt texts, arguments, file contents or paths; `meta` holds ids, counts and names
(prompt length, image count, a slash command's name, a panel or dialog name, a model). Recorded are:
- **Actions** with user intent, by the host that executes them, once (nested calls are not
  recorded again): `agents.create/prompt/abort/respond/setModel/setThinking/markRead/rename/hibernate/keepContext/archive/delete`
  (`agents.prompt` with `meta.context` when given, and `meta.coordinator` when it goes to a project's coordinator),
  `boards.card*`, `boards.update`, `boards.source*`, `git.commit/merge/push/fetch/fastForward/resetToBase/prCreate/prMerge/worktreeCreate/worktreeRemove`,
  `browser.start/open/navigate/watch/input` (input at most every 10 min per client and profile),
  `terminal.open`, `actions.run`, `projects.add/setPath/remove`, `hosts.add/remove`, `fleet.set/release/configure/rulesSave/round/projectAdd/projectSet/agentSet/agentStop/answer/relay`, `improver.set/take/release/react/rule/orderAdd/orderDone/cardAdd/findingAdd/findingStart/findingClose/postAdd`, `insights.analyze`.
  `actor` is `user` for a client's request (with `device`, `clientId` from `system.hello`), `agent`
  for a host tool's call (`meta.by` = the agent), and comes with the request when a peer link
  forwards it (`Request.origin`). The daemon's own calls (diff stats, refreshes) are not recorded.
- **Domain events** from the agents subsystem, carrying the actor of the request that caused them:
  `agent.created` (`meta.source` user/card/agent), `agent.deleted`, `turn.start`, `turn.end`
  (`ms`, `meta.stop` completed/aborted/error, `meta.tools`), `request.ask` / `request.answer` /
  `request.cancel` (`ms` = wait, `meta.reason` user/omp/process), `model.change` (`meta.cause`
  user/switch/fallback/respawn/refusal), `refusal` (`meta.model`, `meta.category`, `meta.again`, `meta.auto`), `retry.start`/`retry.end`, `compaction`, `agent.crash`,
  `agent.hibernate`, `agent.resume`, `context.fresh`, `context.keep`, `command.refused`,
  `fleet.role`, `improver.role`, `prompt.daemon` (a prompt Coocoo itself sent: reports, schedules, rounds, cards,
  restarts, notices; `meta.chars`), `forum.*` (see `forum`), `needs.*` (see `needs`), `feed.*` (see `feed`), `pages.show` (see `pages`), `card.add`, `card.move` (`meta.from`/`to`), `card.refined`, `card.delete`.
- **Client events** (`insights.track`): `ui.route`, `ui.tab`, `ui.panel`, `ui.palette.open|run`,
  `ui.shortcut`, `ui.dialog.open|submit|cancel`, `ui.slash`, `ui.model.open|pick`, `ui.context`,
  `ui.leave`, `ui.return`, `ui.example`.

Workflow data from before a host's log began is reconstructed (marked `reconstructed`) from agent
timelines, cards and omp's statistics. The agent ledger `<data_dir>/insights/ledger.jsonl` keeps
each agent's title, project, directory, worktree, session files and deletion time, so deleted
agents stay in the statistics.

## What an agent waits for

A tool item of omp's `wait` or of `coocoo_wait` carries `tool.wait` = `{ reason?, since, targets? }`,
and while the call runs `AgentSummary.wait` has the same in short (no `command`, `lastOutputAt`,
`activity`; labels ≤ 160 bytes; several calls at once are merged, their reasons joined with ` · `). The agent's status stays
`running`: `waiting` means blocked on the user.

- `reason` (one line, ≤ 240 bytes) says why, in the agent's words; clients show it first and the
  targets below. Both calls require it and are refused without one: `coocoo_wait` by the daemon,
  omp's `wait` by an omp extension the daemon loads into every agent (`--extension
  <agent dir>/wait-reason.js`), which puts the parameter in front of omp's own tool. When an omp
  does not take the extension, the agent starts and waits without it, and `reason` is the call's
  intent if it has one. It is also unset for agents whose process started before the update, and
  for older sessions; then clients show the targets.
- `since` (Unix ms) is the start of the call, or of the first one when the agent waits for the
  same thing several times in a row (at most a minute apart). Clients tick from it; no events are
  sent for the time. A finished wait took `ts + durationMs - since`.
- `targets` lists what is awaited: `kind` (`command`, `service`, `subagent`, `agent`, `reply`,
  `job`), `id`, `label`, and where known `host` (`agent` on another host), `command` (whole, when
  the label is cut short), `title` (what a command is about: the intent
  of the call that started it, or omp's name for the job; better than the raw `label`), `startedAt`, `lastOutputAt` (last output, for a subagent its last
  progress), `activity` (subagent). Jobs that finished are left out while the call runs; a
  finished call lists what it was for. Without `targets` it is not known. With services only,
  nothing may come of the wait: they run until stopped.
- Commands and subagents come from omp's `tool_execution_update` of the `wait` call, sent when it
  blocks and when a job changes. Services and owed replies are not in it; the daemon follows them
  from the calls that started or messaged them, so it does not know those from before the agent's
  process started. `lastOutputAt` exists for subagents and for commands omp moved to the
  background; for ones the agent started with `&` omp reports no output while waiting.
- `coocoo_wait` names the agent by its title; for one on another `host` the label is its id and
  clients use the title they know.
- Reasons and labels are redacted like all tool output. Older daemons send neither field.

## Texts of agents in a client

Markdown and forms of agents, and texts imported from elsewhere, are somebody else's: an image address
can carry data out of the text to a server just by being shown. Coocoo's UI therefore sanitizes them and
loads an image from another address only after a tap on its placeholder, which names the host and the
alternative text and shows the full address on request; the tap counts for that one image. Images of
the text itself (`data:`) and from the UI's own address load at once. Sound and film from elsewhere
become links; `srcset`, `<picture>` sources, posters and SVG references to other documents are dropped.
The desktop app's content security policy admits images only from the computer itself: there the tap leads to a link
that opens the address in the browser. Other clients should do the same.

HTML mocks run their inline scripts and styles and may use `data:` and `blob:`, but load no content from the network: a
Content-Security-Policy put before the mock's own code keeps out images, styles, fonts, scripts, requests,
workers, frames and other pages from elsewhere, and a line below the mock says when something was blocked.
Links within the mock (`#…`) scroll, others do nothing. The daemon serves `/draft.html`, the page the mocks
are shown in, with `Connection-Allowlist: ()`, which blocks all connections in browsers that support it.

## Events

| Event | Payload | Scope |
|---|---|---|
| `host.updated` | `HostInfo` | all |
| `host.removed` | `{ id }` | all |
| `host.stats` | `HostStats` | all (only while watched) |
| `project.updated` / `project.removed` | `Project` / `{ id }` | all |
| `agent.updated` / `agent.removed` | `AgentSummary` / `{ id }` | all |
| `agent.timeline` | `TimelineEvent` (upsert by `item.id`) — a tool item's `tool.subagents` lists the subagents the call started (`status`, `activity`, `toolCount`, `costUsd`, `model`, `sessionFile`); their live progress arrives as further upserts at most once per second. A `wait` or `coocoo_wait` item has `tool.wait`, see “What an agent waits for” | all |
| `agent.delta` | `TimelineDelta` (append to partial item text) | all |
| `agent.request` / `agent.requestResolved` | `UiRequest` / `{ agentId, requestId }` | all |
| `project.board` | `BoardEvent` (`{ projectId, board }`, the whole board after every change) | all |
| `project.schedules` | `{ projectId, schedules: Schedule[] }` — the project's whole list after every change, including each run | all |
| `project.coordinator` | `Coordinator` — the project's coordinator after every change, including each round | all |
| `fleet.updated` | `FleetState` — who the Fleet Coordinator of this host is, or how far it reaches, changed | all |
| `fleet.mail` | `{ hostId }` — something waits here for agents of that linked host | all (for its daemon) |
| `improver.updated` | `ImproverState` — the Improver of this host was switched, changed, or its reach did | all |
| `improver.finding` / `improver.post` / `improver.order` | `Finding` / `ImproverPost` / `ImproverOrder` — new or changed | all |
| `quota.updated` | `{ provider, until, agents: title[], over, low?, pool? }` — a provider's limit pauses the agents of this host until then (Unix ms), or (`over`) they go on; `low`: nobody is paused, but less than 10 % is left of a window of days (`pool`: of these models only), see “Exhausted quota” | all |
| `quota.changed` | `{}` — what this host knows about limits changed: a linked host asks with `quota.exchange` | all |
| `feed.changed` | `{ unseen: n, replies: n }` — what the Feed of this host shows changed, or the user saw something of it | all |
| `pages.changed` | `{}` — other pages run on this host, or a picture is new (`pages.list`) | all |
| `needs.updated` | `{ need?, alert?, remind?, later? }` — an entry of “Needs you” was added, changed or closed (`alert`: it just became urgent; `remind`: its time is near), or the whole `later` map changed | all |
| `forum.thread` | `ForumThread` without its replies — opened, answered, renewed or closed | all |
| `forum.removed` | `{ id }` — the user deleted the thread | all |
| `forum.settings` | `{ projectId, enabled }` | all |
| `project.secrets` | `{ projectId, secrets: SecretInfo[] }` — the project's whole list after every change (never values) | all |
| `agent.commands` | `{ agentId, commands: SlashCommand[] }` — the catalog changed (startup, skills/plugins reloaded) | all |
| `browser.updated` | `BrowserProfileInfo` | all |
| `browser.frame` | `BrowserFrame` | watching connection only |
| `browser.console` | `BrowserConsoleEntry` | watching connection only |
| `terminal.output` | `{ id, data }` (UTF-8 text) | attached connections only |
| `terminal.exit` | `{ id, code? }` (`null` when killed by a signal) | attached connections only |
| `terminal.updated` / `terminal.removed` | `TerminalInfo` (opened, or its process ended) / `{ id }` | all |
| `system.resync` | `{}` | connection that lagged; refetch everything |

## OpenAI-compatible agent API — `coocoo-core` (`openai.rs`)

Plain HTTP on the daemon's port, for tools that speak OpenAI's Chat Completions API (Open WebUI,
SDKs, curl). Every request needs `Authorization: Bearer <token>` (the daemon token, `coocoo
token`); errors are OpenAI-shaped `{ error: { message, type, code } }` with the HTTP status of the
error code (`invalid_params` 400, `unauthorized` 401, `not_found` 404, `conflict` 409,
`unavailable` 503, else 500). Requests go through the same routing as WebSocket calls (as a
user, without a device), so the home daemon reaches agents on every online peer.

| Route | Result |
|---|---|
| `GET /v1/models` | `{ object: "list", data: [{ id, object: "model", created, owned_by, name }] }` — every agent of the fleet except archived ones: `id` = agent id, `owned_by` = host name, `name` = agent title |
| `POST /v1/chat/completions` | `{ model, messages, stream? }` — `model` is the agent id |
| `GET /agents/{id}/v1/models`, `POST /agents/{id}/v1/chat/completions` | The same for one agent as the base URL; `model` is ignored |

A completion sends the **last `user` message** as `agents.prompt` (earlier messages and system
prompts are ignored: the agent keeps its own conversation). Its content is a string or parts of
type `text` and `image_url` (`data:image/…;base64,…` only; other URLs are refused); bodies up to
16 MiB. An agent that is `running`, `starting` or `waiting` answers `409`; an archived one too.
The answer is the assistant text of the turn the prompt starts — every assistant message of
the turn, separated by a blank line; thinking and tool calls are left out — taken from the
`agent.timeline`/`agent.delta` events (and the timeline after a lag) once the agent's status,
read with `agents.output`, is no longer `running`/`starting`, or when the agent is paused at a provider's
limit, which ends with a note. A turn that ends `waiting` (a
question for the user) or `error` ends the answer with a bracketed `[Coocoo: …]` note.
`stream: true` sends `chat.completion.chunk` Server-Sent Events as the text streams (a role
chunk first, a `finish_reason: "stop"` chunk, then `data: [DONE]`; keep-alive comments every
15 s); otherwise one `chat.completion` with `finish_reason: "stop"` and no `usage`. A client that
disconnects does not stop the turn.

## omp integration

Each agent is one `omp --mode rpc-ui` process (same wire protocol as `rpc`, plus omp's tool dialogs
such as `ask`; via the vendored official Rust client `crates/omp-rpc`). The daemon:

- passes `--config <overlay>` setting `browser.cdpUrl` to the profile's discovery root from
  `browser.cdpEndpoint` (`http://127.0.0.1:<port>`; profile = project id, or `default`), so omp's
  own browser tool drives the daemon-managed, per-project Chromium that the UI live-views; the
  spawn fails with an agent error if the endpoint cannot be obtained;
- registers host tools (`coocoo_hosts`, `coocoo_projects`, `coocoo_agents`, `coocoo_spawn`,
  `coocoo_send`, `coocoo_wait`) so agents orchestrate other agents on any host of the fleet.
  Agents that manage others get the results of `coocoo_spawn`/`coocoo_send` on any host as
  reports without waiting (see `coordinators`, “Reports instead of waiting”); their tool texts say
  so. Every other agent collects results with `coocoo_wait` as before.
  `coocoo_agents` leaves archived agents out unless `archived: true` and lists per agent
  `lastActivityAt` (ISO 8601), `model`, `costUsd`, `pendingRequests`, `pinned`, `role?`, for an
  agent in a worktree `worktree: { path, changed, baseAhead, changesInBase, safeToRemove, conflicts? }` (or
  `{ path, missing: true }`), and for this host's agents `keep`: why somebody still relies on it,
  `requests`: its open requests with their content, `relayed`: requests of others it passed on.
  `conflicts` comes only with `projectId`, from `git.conflicts` of the listed agents' worktrees:
  `{ base, withBase: false | { files, more? }, withAgents: { agentId, title, files, more? }[],
  moreAgents?, sharesCommitsWith?, inBase?, uncommitted?, note? }`, at most six files each and the six
  agents that worked last; without it nothing is known.
  `coocoo_output` and `coocoo_wait` add `requests` too. All three have `paused` (`provider`, `until`, `next`)
  for an agent that a provider's limit pauses.
  `coocoo_spawn` takes `thinking` and, instead of `prompt`, `cardId`: the card is started through
  `boards.cardStart` (with `parentId`), so it moves to Doing and names its agent. When the new
  agent works in the caller's own working copy (on this host), the result carries `workingCopy`:
  the rules for sharing it (its changes are not the caller's, commit only your own, don't switch
  the branch). A project's
  coordinator and a persona's assistant also get `coocoo_agent_archive`, `coocoo_agent_delete`,
  `coocoo_models`, `coocoo_request_answer` and `coocoo_request_relay`, a coordinator also `coocoo_rename_self` (see `coordinators`); the Fleet Coordinator the tools listed under `fleet`, the Improver those under `improver`. Further:
  `coocoo_insights` (read-only: the Stats/Workflows numbers by section — usage, workflows,
  friction, features, sequences, events — for a period, project and host),
  `coocoo_actions` (read-only: the project's parsed `.coocoo/actions.toml` and its problems; the tool description carries the file format),
  `coocoo_task_summary` (`title?` in an agent's first call names the agent, see “Titles” under `agents`; `summary` sets `AgentSummary.task` = `{ text, since? }`: one or two sentences on the agent's current task, single line, ≤ 400 bytes, and the time of the newest user message, so the UI pins it above the transcript and jumps to that message),
  `kanban_list`, `kanban_add` (suggestions go to the inbox, work the user asked for to todo; also problems with the task or environment in unattended runs; `topic` for recurring cards, see `boards.cardAdd`), `kanban_edit` (title and/or body of a card), `kanban_move`, `kanban_delete` (inbox cards only), `kanban_done`, `kanban_refine` (attach a refinement with mocks, see `boards.refinementSave`) for the board of the agent's project, `kanban_importers`, `kanban_importer_save` (create/change a script or feed importer; runs it once and reports the result), `kanban_importer_delete` for its inbox importers (agents cannot create or change `command` importers),
  `coocoo_schedules`, `coocoo_schedule_save` (create/change a scheduled run of the agent's project: `cron` or `at` as an ISO 8601 date-time, read in `timezone` without an offset; `agentId: "self"` targets the agent itself) and `coocoo_schedule_delete`,
  `coocoo_forum` (search, list and read the host's Forum) and `coocoo_forum_post` (`action`: post, reply, claim, release, close), unless the Forum is off for the project (see `forum`),
  `coocoo_needs_you` (the user's list “Needs you”, see `needs`; not for the Improver), `coocoo_feed` (what is finished, see `feed`; not for the Improver), `coocoo_page` (what runs, see `pages`; not for the Improver), and
  `coocoo_secret_request` (ask the user for a secret without seeing it, see `secrets`);
- passes `--append-system-prompt` telling the agent it runs in Coocoo, to call `coocoo_task_summary` first whenever it starts a new task (the first time with a `title`, except coordinators), to get secrets only through `coocoo_secret_request` and never print or re-encode them, and to note what later work needs to know about the project (build, test, deploy, conventions, the user's preferences) briefly in `AGENTS.md` in the project root, which omp loads into every session, since a later task may start in a fresh session (“Fresh context”); while the Forum is on for the project, when to use it (see `forum`); when other agents (not archived) work in the same working copy (the same directory, or within one project's checkout one inside the other; worktrees are separate), it also lists them (title, id, status, task; at most 10) with the rules for shared work (don't revert, stash, reset or reformat their changes, commit only your own, don't switch the branch, coordinate with `coocoo_send`). Agents already in that working copy are told when a new one is created (except the one that started it, its `parentId`: its `coocoo_spawn` result says so): as an `aside` while in a turn, else at the start of their next turn (never woken for it); a process that starts gets the current list instead;
- enables `set_ask_dialog` and surfaces omp `extension_ui_request`s as `UiRequest`s. omp ≥ 19's `ask` tool sends `method: "form"` with the agent's HTML `<form>` (`payload.html`); clients render it from an allowlist (no scripts, styles or event handlers; an `<img src>` from another address only after a tap), add the "Other" answer omp promises for radio and checkbox groups, and answer with `{ data }` by control name (string, number for `type=number`, string array for checkbox groups and multi-selects; unchecked radios and lone checkboxes omitted) or `{ cancelled: true }`. A `<booldeck>` of yes/no `<card name>`s (omp ≥ 19.4) is rendered as one block per card with its two answers (the deck's or card's `yes`/`no` labels) and answered with a boolean per card name, skipped cards omitted. A `select` that is a tool approval carries `approval: true` (omp ≥ 19.5.1);
- starts every process of a project with its secrets in the env and omp's secret obfuscation on;
- hibernates idle agents (process exit, session kept) and resumes them with `--resume <sessionFile>`.
