# Handoff: zaku Rust port

State as of 2026-12-27. Start by reading `MAP.md`, `NEXT-STEPS.md`,
`CREW-SPLIT.md`, `PORT_MAP.md`, `RULES.md` and `DECISIONS.md`.

## Where the port stands

- `app lift` completed and committed. `rust/app` is now a pure Rust app;
  the Python fallback path and generated wrappers are removed.
- `rust/app` replay: 90/90 at 0.0% fallback against
  `rust/app/target/debug/zaku.exe`.
- `rust/app` `cargo test --test app_cases` passes all 90 trycmd cases.
- All unit gates pass; obligations `--check` exits 0 with no blocking items.
- `rust/app` fmt and clippy are clean.
- `rust/lift-commit.json` was cleared after the lift; the original Python
  tree is untouched.

## Fetch core (2026-12-28)

- `zaku get`, `getraw`, `plan` and `auto` now run through `fetch-rs::port` with
  the `FetchHost` adapter in `rust/app/src/engine.rs` (glue in
  `rust/app/src/engine/glue.rs`). The old "could not be run by the native
  port" stubs are gone.
- Flags are parsed once by `units/fetch.rs` (`parse_common`, `options_from`,
  `appids_from`) and reused by `units/plan.rs`.
- `plan --json` emits the full `Package.to_dict`, `Plan.to_dict` and
  `Outcome.to_dict` documents via `fetch-rs`'s `package_to_dict` /
  `plan_to_dict`; `plan` prints `source` (for example `from local`).
- Lua keys from `luatools-rs` are handed to `keys-rs` as a `$dict` with
  numeric depots, so `key from lua` resolves without a keys file.
- `fetch-rs::port::set_quiet` keeps `log_note`/`log_rule` off under `--quiet`
  while warnings stay on.
- `auto` runs its `fix` and `fixapply` steps as a child of the same binary with
  `ZAKU_INTERNAL_BANNER_DONE=1` so the banner is printed once.
- Checks on 2026-12-28: `cargo fmt --check`, `cargo clippy --offline
  --all-targets -- -D warnings`, `cargo test --offline` in `rust/app`
  (including the 90/90 `app_cases` replay), `plan-rs` tests and `fetch-rs`
  tests all pass.

## Notes

- `rust/app/tests/app_cases.rs` stages a temporary copy of `rust/app-cases`,
  merges the shared `files/` fixture snapshot into each case input, and maps
  `.exe` to `[EXE]` plus `[REPO]` to a wildcard for trycmd.
- The lift tool handles read-only fixture files when clearing or overwriting
  them during commit.
- Do not stage `rust/audit.jsonl`.

## Next session

Run `rust-anything app replay . --build rust/app/target/debug/zaku.exe` and
`cargo test` in `rust/app` to confirm the figures. Remaining work is optional
cleanup, documentation refresh, and user-approved decisions only.
