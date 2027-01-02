# Development

A Rust workspace, a Svelte 5 interface and a Tauri 2 desktop app. How the parts work together is in
[ARCHITECTURE.md](ARCHITECTURE.md), the WebSocket protocol in [PROTOCOL.md](PROTOCOL.md).

```
crates/coocoo-proto      wire types, event bus, Orchestrator trait (the contract)
crates/coocoo-core       daemon: config, HTTP/WS server, routing, peers (direct + SSH), embedded UI
crates/coocoo-agents     omp supervisor: processes, chats, board, schedules, coordinators, host tools
crates/coocoo-browser    Chromium per project over raw CDP: discovery, screencast, input, design mode
crates/coocoo-workspace  projects, git, GitHub pull requests via gh, files, host stats, terminals
crates/coocoo-insights   usage log, and the numbers of Stats, Workflows and Swarm
crates/coocoo-cli        the `coocoo` binary
crates/omp-rpc           official omp RPC client (vendored, MIT)
vendor/ece               Web Push encryption without OpenSSL (patched)
src-tauri                desktop app (tray, notifications, updates, embedded daemon)
ui                       web interface (desktop, web, phone)
website                  coocoo.dev (PHP), see website/README.md
```

## Building

```sh
# interface → ui/dist, embedded by the daemon and bundled by the app
cd ui && npm ci && npm run build

# daemon and command line → target/release/coocoo
cargo build --release -p coocoo-cli

# desktop app → deb, AppImage, dmg or nsis; Linux needs the dev packages of webkit2gtk-4.1 and gtk3
cd src-tauri && npm install && npm run build
```

Checks:

```sh
cargo test --workspace --exclude coocoo-desktop     # without --exclude where the webkit2gtk and gtk3 packages are
cargo clippy --workspace --exclude coocoo-desktop --all-targets
cd ui && npm run check && npm test
```

To try a build beside the Coocoo you use, give it a home and a port of its own:

```sh
export COOCOO_HOME="$PWD/target/dev-home"
echo "http://127.0.0.1:7499/#token=$(target/release/coocoo token)"
target/release/coocoo serve --listen 127.0.0.1:7499
```

The pictures in the [README](../README.md) show the built interface with invented data and no daemon:
`node website/shots/shots.mjs readme <Chromium binary>` takes them again.

## Releases

Pushing a `v*` tag makes [desktop-release.yml](../.github/workflows/desktop-release.yml) build the installers for Linux, macOS
(universal, signed and notarized) and Windows, and the archives of the `coocoo` binary that `install.sh` downloads
(`coocoo-linux-x86_64.tar.gz` and `coocoo-linux-aarch64.tar.gz`, static musl; `coocoo-macos-universal.tar.gz`, signed and
notarized), and publish them as a GitHub release. Running it by hand with *cli_tag* (say, `v0.4.0`) only adds the archives to a
release that exists. A local `npm run build` on a Mac is signed ad hoc (`signingIdentity: "-"` in
`src-tauri/tauri.conf.json`).

It needs these repository secrets. Without the Apple ones the macOS jobs fail, without the updater key all app builds:

- `APPLE_CERTIFICATE`, `APPLE_CERTIFICATE_PASSWORD`: a *Developer ID Application* certificate (developer.apple.com →
  Certificates, or Xcode → Settings → Accounts → Manage Certificates), exported with its private key from Keychain Access as
  `.p12`, then `base64 -i cert.p12 | gh secret set APPLE_CERTIFICATE` and `gh secret set APPLE_CERTIFICATE_PASSWORD`.
- `APPLE_ID`, `APPLE_PASSWORD`, `APPLE_TEAM_ID`: the Apple account's email, an app-specific password (account.apple.com → Sign-In
  and Security) and the team ID (developer.apple.com → Membership), for notarization.
- `TAURI_SIGNING_PRIVATE_KEY`, and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` if it has one: the key that signs updates (`latest.json`,
  `.app.tar.gz`, `.deb`, `.AppImage`, `-setup.exe`), made with `npm run tauri signer generate`. The public key is in
  `src-tauri/tauri.conf.json`. Local builds need no key; release builds make the updates with `--config
  tauri.release.conf.json`.

## Resource use

Measured on 2 January 2027 with the released Linux binary (x86_64) of 0.33.0 on Ubuntu, a new and empty `COOCOO_HOME`, omp
19.8.7. PSS splits memory that processes share; adding up RSS counts it several times.

| | |
|---|---|
| `coocoo` binary, interface included | 21.2 MB |
| `coocoo-desktop` binary (from the `.deb`) | 28.5 MB |
| Daemon, idle for 45 s | 9.3 MB RSS, 5 threads |
| Daemon, CPU over the next 30 s | 0 ticks |
| First page load, as sent (not compressed) | 743 KB JavaScript, 162 KB CSS |
| One omp agent that has not been given anything to do | 197 MB PSS, 278 MB RSS |
| One project's Chromium with one tab, headless | 498 MB PSS, 1.2 GB RSS, 13 processes |

Most of the memory goes to agents and Chromium, so Coocoo keeps both short-lived: idle agents hibernate after 15 minutes, and a
project's Chromium stops about 10 minutes after the last one looked. The host cards on the overview show the breakdown live.

To measure again: `VmRSS` in `/proc/<pid>/status` after 45 idle seconds, then the CPU ticks (`/proc/<pid>/stat`, fields 14 and
15) over another 30; `Pss` and `Rss` in `/proc/<pid>/smaps_rollup`, added up over the process and its children.
