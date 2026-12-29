# Next steps for the zaku Rust port (3-agent split)

State as of 2026-12-28 (measured with `cargo test --offline` in `rust/app`):

- Fetch core is wired: `zaku get`, `getraw`, `plan` and `auto` call
  `fetch-rs::port` through the `FetchHost` adapter in `rust/app/src/engine.rs`
  (`engine/glue.rs` holds the planner, keys, listing, record and library
  glue). `plan --json` and the dry-run JSON events match Python's `to_dict`
  shapes.
- `zaku tui` is ported (commit `de41bfb`); `--textual` is refused with exit 2.
- `rust/app`: fmt, clippy `-D warnings`, `cargo test --offline` pass; the
  90/90 CLI replay (`app_cases`) is green; `plan-rs` and `fetch-rs` tests pass.
- Not yet done: live download check of `get` against real services, the web
  Download action from one free app, and re-gating the lifted crates.

The 2026-12-27 figures below are kept for reference.

State as of 2026-12-27 (measured with `rust-anything map .`, `rust-anything obligations
. --check --json`, `rust-anything app replay . --build rust/app/target/debug/zaku.exe`):

- `app lift` is done. `rust/app` is a pure Rust app. `app replay` is 90/90 at
  0.0% fallback. `cargo test --offline --test app_cases` passes 90/90.
- `rust/app` fmt and clippy with `-D warnings` are clean.
- 57 of 72 units have a port. All 57 unit gates passed before the lift.
- The lift changed 34 crates to pure Rust (removed PyO3 wrappers and helpers,
  `default-features = false`). `rust-anything map .` shows 23 of 57 gate passed
  and 34 recorded (previous port). Next step for each of the 34: `rust-anything
  diff rust/<crate>-rs`, then `gate`.
- 0 are switched on. 15 units are waived out of scope by ADR-003..020.
- All 35 CLI commands answer in Rust; `tui` is a refusal stub.
- Web server has no stubs in `rust/app/src/web/http.rs`.
- Obligations `--check --json` exits 0 with 0 blocking items: 2,547 waived by
  exact id, 6 families attested, CLI flags bound.
- The original Python tree is untouched. No commit of the session changes yet.
- Cutover (legacy branch, Python removal) has not started.

---

## Remaining work (2026-12-27)

1. **Re-gate the 34 pure-Rust crates** from the lift. Each needs `cleansafe.py`,
   `rust-anything diff rust/<crate>-rs`, `cleansafe.py`, `rust-anything gate`,
   `cleansafe.py`, with the fixture resets in `MAP.md`. Agent scope: the crate itself.
2. **Commit the session changes.** Stage all port files but not `rust/audit.jsonl`.
3. **Cutover (coordinator only, after re-gating and user approval):** the `legacy`
   branch, Python removal from `master`, goldberg restore hash proof.

---

The sections below are the 2026-12-24 three-agent split and are kept for reference.

Read `rust/RULES.md`, `rust/DECISIONS.md`, `rust/MAP.md`, `rust/PORT_MAP.md`
and `rust/AGENT-PROMPTS.md` ("Common rules for every agent" and "Git workflow")
before you start. Rules for all three agents: no edits to Python originals,
no hand edits to recorded cases or fixtures, no weakening gate flags, no live
network, `cleansafe.py` before and after every `diff`/`gate`, no
`enable`/`wire`/`lift` (Agent 2 wires only through the owned `rust/app` scope;
no `enable` or `lift` by anyone), stage only your own files, never stage
`rust/audit.jsonl`, no AI or `Co-Authored-By` footers.

---

## Agent 1 — Gate lane (5 failing patch crates)

Scope (only these): `rust/crackzip-rs/**`, `rust/steamstub-proxy-rs/**`,
`rust/steamless-unpack-rs/**`, `rust/autopatch-rs/**`, `rust/fix-rs/**`,
plus `rust/goldberg-rs/**` and `rust/prep-rs/**` for the shared literal and
runtime blockers. Editor of no other crate.

Order and open checks:
1. `crackzip-rs` (115/115 behavior): cut `src/port.rs` from 878 to 710 code
   lines or fewer (or ask the coordinator to request an ADR from the user).
2. `steamstub-proxy-rs` (10/10): `size` 69.8x.
3. `steamless-unpack-rs` (707/707): `size` 50.2x, `runtime` (`src/port.rs:469`
   starts a program).
4. `autopatch-rs` (20/20): `size` 40.7x, `runtime`.
5. `fix-rs` (52/52): `size` 50.1x, 3 recorded literals
   (`steam_api64.dll` in `goldberg-rs/src/port.rs:58`, `ExeReport` in
   `prep-rs/src/lib.rs:498`, `steamclient64.dll` in `prep-rs/src/port.rs:18`),
   `runtime`.

Notes:
- `size` counts path-dependency files. Do not add path dependencies as a fix.
- Keep Windows-only code behind `cfg(windows)`; all code must compile on Linux
  and macOS.
- If a check cannot be fixed without changing a gate rule or adding a waiver,
  stop and report it to the coordinator. Only the user approves ADRs.
- Loop per crate: `cargo fmt`, `cleansafe.py`, `rust-anything build`,
  `cleansafe.py`, `rust-anything diff`, `cleansafe.py`, `rust-anything gate`,
  `cleansafe.py`. Reset fixtures per the `MAP.md` notes.

Done when: all 5 gates pass with held-out on, or the remaining blocker is
reported with exact gate output and no workaround.

Prompt:

> You are Agent 1. Close the five failing gates in this order:
> `crackzip-rs`, `steamstub-proxy-rs`, `steamless-unpack-rs`, `autopatch-rs`,
> `fix-rs`. Your scope is those five crates plus `goldberg-rs` and `prep-rs`
> for the shared literal and runtime blockers. Do not edit Python originals,
> `rust/app`, `rust/app-cases`, shared docs, cases, or fixtures. Run
> `cleansafe.py` before and after every `diff` and `gate`. Verify with
> `cargo build`, `rust-anything build`, `rust-anything diff`,
> `rust-anything gate` for each crate. Report per crate: gate matched/total,
> coverage, size ratio, held-out result, non-default flags, files changed,
> blockers with exact errors. Commit your own files after each crate passes.
> No footer.

---

## Agent 2 — Wiring lane (CLI commands and web stubs)

Scope (only these): `rust/app/src/**`, `rust/app/tests/**`,
`rust/app/rust-anything.json`, `rust/app/Cargo.toml`. Editor of nothing else.
Do not add or edit files in `rust/app-cases/` (Agent 3 owns that folder).

1. Wire the remaining 22 CLI commands in waves, one command at a time with
   `rust-anything app wire`, then make the unit answer natively in
   `rust/app/src/units/**` with fallback kept for uncovered options.
   - Wave A: `csrin`, `onlinefix`, `luatools`, `download`.
   - Wave B: `depots`, `provider` (`probe` is already wired).
   - Wave C: `fix`, `crack`, `autopatch`, `fixes` (finish beyond applied),
     `tools`.
   - Wave D: `info`, `search`, `plan`, `get`, `getraw`, `auto`, `verify`,
     `harvest`, `owned`, `batch`, `app`, `licenses`, `library`, `config`,
     `auth`, `upload`, `archive` (`--quiet` and `--upload`), `probe-flag0`.
   Already wired: `describe`, `upload` (hosts), `fixes` (applied), `scan`,
   `config`, `entitlement`, `library`, `auth`, `fixapply`, `archive` (basic),
   `probe`.
2. Replace the 5 web stubs in `rust/app/src/web/http.rs`:
   - `GET /api/jobs` (returns `[]`)
   - `POST /api/jobs/clear` (returns 0 cleared)
   - `POST /api/credential/test` (returns 501)
   - `GET /api/fixes` lookup (returns 501)
   - `POST /api/ryuu/request` (returns 501)
3. After each wave: `app replay` must stay 53/53 at 0.0% fallback, clippy
   with `-D warnings` must be clean, and the 22 HTTP replay tests must pass.
   If a crate panics without Python, fix the crate (report to the coordinator
   if it is outside your scope) instead of papering over it in `rust/app`.

Done when: all 35 commands answer natively except the `tui` refusal stub,
0.0% fallback on replay, 5 stubs replaced, web tests green.

Prompt:

> You are Agent 2. Wire the remaining 22 CLI commands into `rust/app` in waves
> A-D and replace the 5 web stubs. Your scope is `rust/app/src/**`,
> `rust/app/tests/**`, `rust/app/rust-anything.json` and
> `rust/app/Cargo.toml`. Do not edit Python originals, other crates,
> `rust/app-cases`, shared docs, cases, or fixtures. Run `cleansafe.py` before
> and after `app replay`. Keep 53/53 replay at 0.0% fallback after each wave.
> Run clippy with `-D warnings`. Do not run `enable` or `lift`. Report per
> wave: commands wired, replay matched/total and fallback %, clippy result,
> files changed, blockers with exact errors. Commit your own files after each
> wave. No footer.

---

## Agent 3 — Parity, obligations and HTTP/crate clean-up

Scope (only these): `rust/fetch-rs/**`, `rust/provider-rs/**`,
`rust/keys-rs/**`, `rust/app-cases/**`. Editor of nothing else. Do not edit
`rust/app/src/**`, `rust/app/tests/**`, `rust/DECISIONS.md` or
`rust/obligations-decisions.toml`; ADRs and waivers need the user's approval,
so write proposals in your report.

Tasks:
1. Clean-up from the old worker-2 list:
   - Make `provider-rs` build with `--no-default-features` (the last check
     failed because `ToPy::into_py` is called unconditionally in `lib.rs`).
   - Confirm `fetch-rs`, `provider-rs`, `probe-rs`, `entitlement-rs` build
     with `default-features = false` and make no Python calls.
   - Make `resolve_appid` in `fetch-rs` do a store lookup for non-string app
     names instead of raising `SystemExit`.
   - Draft (do not accept) an ADR for the HTTP transport choice: `ureq` +
     `native-tls` was kept because rustls is not in the offline cargo cache.
   - `cdn-rs` and `luatoolsauth-rs` are native now; confirm no Python calls
     remain in them.
2. Obligations lane: run `rust-anything obligations --check` and
   `rust-anything obligations --evidence --write`. Group the 2,331 blockers
   (no-case: export 1496, command 32, flag 310, env 32, error-path 455; plus
   6 incomplete families). For each group, record real CLI cases into
   `rust/app-cases/` with `rust-anything app record` where a real input
   exists; never invent a pass. Report what cannot be recorded and needs a
   user-approved waiver or family attestation.
3. Verify each crate with its normal loop: `cargo fmt`, `cleansafe.py`,
   `rust-anything build`, `cleansafe.py`, `rust-anything diff`,
   `cleansafe.py`, `rust-anything gate`, `cleansafe.py` (for `app-cases`,
   run `app replay` and report counts).

Done when: the clean-up builds pass, obligations are triaged with recorded
cases where possible, and the remaining blockers are listed with proposed
waiver or attestation wording for the user to approve.

Prompt:

> You are Agent 3. Finish the HTTP/crate clean-up (`provider-rs`
> `--no-default-features` build, `fetch-rs` non-string `resolve_appid`,
> `--no-default-features` confirmation, TLS ADR draft) and triage the 2,331
> obligations blockers, recording real CLI cases into `rust/app-cases/` where
> possible. Your scope is `rust/fetch-rs/**`, `rust/provider-rs/**`,
> `rust/keys-rs/**` and `rust/app-cases/**`. Do not edit Python originals,
> `rust/app/src/**`, `rust/app/tests/**`, other crates, `rust/DECISIONS.md`,
> `rust/obligations-decisions.toml`, or fixtures. Run `cleansafe.py` before
> and after every `diff` and `gate`. Report per task: result, counts, files
> changed, blockers with exact errors, and any proposed ADR or waiver text
> for user approval. Commit your own files after each finished task. No
> footer.

---

## Order and handoff

1. All three agents start at once. Their file scopes do not overlap.
2. Agent 1 reports any check that needs an ADR. Agent 3 reports any waiver
   or attestation the user must approve. Agent 2 reports any crate bug found
   during wiring; the coordinator routes it to Agent 1 or Agent 3 by scope.
3. Coordinator merges reports, updates `MAP.md`/`HANDOFF.md`/`PORT_MAP.md`,
   and runs `rust-anything map .` for fresh figures.
4. Cutover (coordinator only, after all gates pass, wiring is 0% fallback
   and obligations are clean): `rust-anything app enable` for every unit,
   `rust-anything app lift`, replay + 22 web tests, the goldberg restore hash
   proof, then the `legacy` branch and Python removal from `master`.
