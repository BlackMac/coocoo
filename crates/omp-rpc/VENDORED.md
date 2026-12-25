# Vendored: omp-rpc

Official Rust client for the omp RPC protocol, copied from
https://github.com/can1357/oh-my-pi/tree/v19.8.6/sdk/rust/omp-rpc (MIT). `LICENSE` is the
upstream repository license at that tag. Changes against upstream:

- `Cargo.toml`: the standalone `[workspace]` table is removed.
- `tests/smoke.rs`: the match on `UserContent` also covers `Audio`; upstream's test does not
  compile at this tag (the variant was added to `wire.rs`, the test was not updated).
- `src/client.rs`: `ClientOptions.skip_frame` drops frames before they are parsed (and
  `tests/transport.rs` sets the field).
- `src/client.rs`: `Client::next_id` is public and `Client::call_as` sends a command under such an
  id, so a prompt's id is known before its `prompt_result` can arrive.
- `src/host_tool.rs`, `src/client.rs`: `HostTool::in_order` runs calls with the same key one after
  another, in the order omp made them (tested in `tests/transport.rs`).

`src/wire.rs` is generated upstream from the RPC wire schema. To update, copy `src`, `tests`,
`README.md` and `Cargo.toml` from the omp tag to track and re-apply the changes above (drop the
second once upstream compiles). Fields added by newer tags are optional or have defaults, so
the client keeps decoding what an older omp sends.
