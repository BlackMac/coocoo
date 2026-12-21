# Notes for agents working on Coocoo

- **Layout**: Rust workspace in `crates/` (`coocoo-proto` wire types, `coocoo-agents` omp
  processes/board/schedules/coordinators, `coocoo-workspace` projects/git, `coocoo-core` daemon,
  `coocoo-cli`), Svelte 5 UI in `ui/`, wire protocol documented in `docs/PROTOCOL.md` (keep it and
  `README.md` in step with behaviour changes). `crates/omp-rpc` is vendored: see its `VENDORED.md`.
- **Checks**: `cargo test -p <crate> -j 4`, `cargo clippy --workspace --exclude coocoo-desktop
  --all-targets -j 4` (one known warning in `coocoo-core/src/push.rs`), `cd ui && npm run check`.
  `cargo` may need `export PATH="$HOME/.cargo/bin:$PATH"`. The host has 16 GB: keep `-j 4`.
- **Trying it out**: `cd ui && npm run build`, `cargo build -p coocoo-cli -j 4`, then
  `COOCOO_HOME=$PWD/target/<name>-home target/debug/coocoo token` (creates the config; never print
  the token), set `defaultModel`/`defaultThinking` under `[agents]` in its `config/config.toml`,
  and `COOCOO_HOME=… target/debug/coocoo serve --listen 127.0.0.1:7499`. Drive it over
  `ws://127.0.0.1:7499/ws?token=…` (`{id, method, params}`) or open `http://127.0.0.1:7499/#token=…`.
  Remove the test home and the `~/.omp/agent/sessions/*` directories of the test paths afterwards.
- **Shared checkout**: other agents may work here at the same time. Commit only your own changes.
- **Style**: the user writes German; UI texts, code comments and docs are English.
