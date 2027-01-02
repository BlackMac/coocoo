# Notes for agents working on Coocoo

- **Layout**: Rust workspace in `crates/` (`coocoo-proto` wire types, `coocoo-agents` omp
  processes/board/schedules/coordinators, `coocoo-workspace` projects/git, `coocoo-core` daemon,
  `coocoo-cli`), Svelte 5 UI in `ui/`, wire protocol documented in `docs/PROTOCOL.md`. Keep it and the
  user docs in step with behaviour changes: `docs/GUIDE.md` (features), `docs/COORDINATORS.md` (coordinators, Improver),
  `docs/CONFIGURATION.md` (setup, config, actions, personas, known limitations), `docs/DEVELOPMENT.md`. `README.md` stays
  short: change it only when what it says is no longer true; its pictures come from `website/shots/`.
  `crates/omp-rpc` is vendored: see its `VENDORED.md`.
- **Checks**: `cargo test -p <crate> -j 4`, `cargo clippy --workspace --exclude coocoo-desktop
  --all-targets -j 4` (one known warning in `coocoo-core/src/push.rs`), `cd ui && npm run check`, `npm test` (Swarm view, Improver examples, what texts of agents may load),
  `npm run test:browser` after changes to HTML drafts, to the Feed, to pictures or to how chats scroll (Chrome and Playwright's WebKit; on homebase
  with `WEBKIT=~/.cache/ms-playwright/webkit-2370/pw_run.sh`, the newest does not start).
  The desktop app: `. ~/.local/share/coocoo-sysroot/env.sh`, then `cargo test -p coocoo-desktop -j 4`.
  `cargo` may need `export PATH="$HOME/.cargo/bin:$PATH"`. The host has 16 GB: keep `-j 4`.
- **Trying it out**: `cd ui && npm run build`, `cargo build -p coocoo-cli -j 4`, then
  `COOCOO_HOME=$PWD/target/<name>-home target/debug/coocoo token` (creates the config; never print
  the token), set `defaultModel`/`defaultThinking` under `[agents]` in its `config/config.toml`,
  and `COOCOO_HOME=… target/debug/coocoo serve --listen 127.0.0.1:7499`. Drive it over
  `ws://127.0.0.1:7499/ws?token=…` (`{id, method, params}`) or open `http://127.0.0.1:7499/#token=…`.
  Remove the test home and the `~/.omp/agent/sessions/*` directories of the test paths afterwards.
- **Release**: after green checks, a commit `Version X.Y.Z` (`Cargo.toml`, `Cargo.lock`, `ui/package.json`,
  `ui/package-lock.json`) on `master`, tag `vX.Y.Z`, push both; `desktop-release.yml` builds and publishes
  (check all files and `latest.json`). No test CI: for macOS push a temporary branch with a throwaway workflow.
  On those runners processes are held at priority 20 (start them with `launchctl bootstrap gui/…`) and App Nap is off
  (`defaults delete NSGlobalDomain NSAppSleepDisabled`): both hide how macOS treats Coocoo beside busy agents.
- **Dropping files**: Chrome takes a real drag from CDP (`Input.dispatchDragEvent` with `files`). On the macOS and Windows
  runners the mouse can be driven (`CGEvent`, `mouse_event`), so a drag from Finder or Explorer onto the app can be tested.
- **Rollout on homebase** (this host): put the binary from the release's `coocoo-linux-x86_64.tar.gz` at
  `~/.local/bin/coocoo` (`mv`, old one as `coocoo.prev`), then `systemctl --user restart coocoo`, only when no
  other agent is starting, running or waiting: a restart interrupts all of them, you included.
- **Feed** (`feed.*`): Coocoo's own entries appear with a normal release, not with a pre-release. `gh auth status`
  without `--active` takes a minute on homebase (a second login is locked away).
- **Locks**: `if let`/`match`/`for` on `x.lock()…` holds the lock to the end of the block: take the value out in a
  statement of its own first. Never lock one agent's `state` while holding another's (or its own).
  Stacks of a released macOS binary: rebuild its tag on a runner with rustc's `-Cdebuginfo=line-tables-only
  -Csplit-debuginfo=packed -Cstrip=none` added by a `RUSTC_WRAPPER`; the code stays byte for byte the same.
- **Shared checkout**: other agents may work here at the same time. Commit only your own changes.
- **Style**: the user writes German; UI texts, code comments and docs are English.
