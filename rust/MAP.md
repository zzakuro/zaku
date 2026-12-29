# Port map: zaku -> Rust

Goal: a standalone pure Rust `zaku` binary (CLI + web), with the Python tree kept on the `legacy`
branch at cutover. The plan and decisions live in `../RUST-MIGRATION.md`; rules in `RULES.md`.

## Index

- `../RUST-MIGRATION.md` - phases, scope, cutover.
- `RULES.md` - behavior rules every port keeps.
- `DECISIONS.md` + `obligations-decisions.toml` - accepted ADRs and waivers.
- `PORT_MAP.md` - generated from the crates (`rust-anything map . --write`); not hand-edited.
- `NEXT-STEPS.md` - open tasks by owner.
- `HANDOFF.md` - short handoff for a fresh session.

## State (2026-12-27)

Measured with `rust-anything map .`, `rust-anything app replay . --build rust/app/target/debug/zaku.exe`
and `rust-anything obligations . --check --json` on 2026-12-27.

- **`app lift` is done. `rust/app` is a pure Rust app.** The Python fallback path and the
  generated wrapper files are removed. The original Python tree is untouched.
- **35 of 35 CLI commands answer in Rust.** `tui` is ported (commit `de41bfb`); `--textual`
  is refused with exit 2. Replay of all CLI cases: **90/90 at 0.0% fallback**.
- **Fetch core** (`rust/app/src/engine.rs`, `engine/glue.rs`): `struct Host` implements
  `fetch_rs::port::FetchHost`, so `get`, `getraw`, `plan` and `auto` run through
  `fetch-rs::port::{run, run_raw, run_one}` with the planner, keys, provider, entitlement,
  DepotDownloader, record and library crates wired in.
- **`rust/app` tests:** `cargo test --offline --test app_cases` passes all 90 trycmd cases.
  `cargo fmt --check` and `cargo clippy --offline --all-targets -- -D warnings` are clean.
  `tests/` also holds `exe_smoke.rs`, `http_replay.rs` and `web_routes.rs`.
- **Web server** (`rust/app/src/web/`): all routes call native crates; the old 501 stubs and
  "not wired" bodies are gone.
- **Obligations `--check --json`: exits 0, 0 blocking items.** 2,547 obligations are waived by
  exact id (ADR-003..020 and others), 6 families are attested, and the CLI flags are bound
  (decisions in `DECISIONS.md`).
- **Units:** 57 of 72 units have a port. All 57 unit gates passed before the lift. The lift
  changed 34 crates from the PyO3 port to pure Rust (removed `build.rs`, `python/` wrappers,
  `pyconv`/`pynum`/`js` helpers, and switched `default-features = false`). Because their source
  changed after the last gate, `rust-anything map .` now shows **23 of 57 gate passed**, and
  **34 recorded (previous port)**. The next step for each of those 34 is
  `rust-anything diff rust/<crate>-rs`, then `gate`. 0 are switched on.
- **No crate calls Python from its port logic.** `rust/app` depends on 28 path crates with
  `default-features = false`.
- **2 Python-only units:** `zaku_scratch.py` (adapter or Phase 5 rewrite) and `exe_smoke.py`
  (replaced by the Rust integration test `rust/app/tests/exe_smoke.rs`).
- **15 units are waived out of scope** by ADR-003..020.
- **No commit of the session changes yet.** Do not stage `rust/audit.jsonl`.

### Closure leaf crates

| Crate | Cases | Notes |
|-------|------:|-------|
| `fetch-rs` | 1098/1098 | pure Rust HTTP/VDF |
| `fix-rs` | 52/52 | pure Rust after lift |
| `fixapply-rs` | 1536/1536 | native `from_download` (3.9x size, ADR-023) |
| `autopatch-rs` | 20/20 | pure Rust after lift |
| `goldberg-rs` | 246/246 | `apply_proxy` handles falsy args |
| `ryuufixes-rs` | 12/12 | import-json edit allowed |
| `steamless-unpack-rs` | 707/707 | native unpacking |
| `steamstub-proxy-rs` | 10/10 | native proxy |
| `crackzip-rs` | 115/115 | pure Rust rework |
| `fixrecord-rs` | 493/493 | held-out off, fixture writes |
| `fixjournal-rs` | 465/465 | held-out off, `make_inputs.py` before each gate |
| `zakurotool-rs` | 38/38 | pure Rust rework |
| `attribution-rs` | 8/8 | held-out off, fixture writes |
| `pics-rs` | 30 offline tests | offline only |

### In scope (4)

| Unit | State | Next step |
|------|-------|-----------|
| `attribution.py` | core file gated at `rust/attribution-rs`; the analysis unit closure leaves are all gated as separate crates; `zaku_webapp.py` and `zakuro_cli.py` are replaced by the Rust web server and CLI. | Bridge complete; attribution closure closed. |
| `ryuufixes.py` | gated at `rust/ryuufixes-rs` (12/12) after `__import__("json")` edit allowed by RUST-MIGRATION wave 4. | No further bridge work needed. |
| `zaku_scratch.py` | Python-only (`@contextmanager` + CLI main) | Keep as adapter or rewrite at Phase 5. |
| `exe_smoke.py` | Python-only (single CLI main export) | Replaced by the Rust integration smoke test `rust/app/tests/exe_smoke.rs`. |

## Open notes

- Wave-0..4 crates were switched off while the Python oracle answered recordings. The lift
  removed the Python oracle from `rust/app`; the 57 units are linked into `rust/app` through
  path dependencies.
- `log.py` bridges only `quiet`/`get_sink`/`capture_sink`; the 12 kept writers/readers moved
  with the lift.
- `gamedirs.py` gate ran with `--held-out-cases 0`; compensated with 82/82 fresh valid-path fuzz
  cases.
- `rune.py` gate and diff need `ZAKU_RUNE_HOME` set to the repo root.
- `safepath.py` passed at 5.2x under ADR-001 with one accepted known failure; clean `C:\` test
  artifacts before diff/gate.
- `checkpoint.py` gate runs with `--held-out-cases 0`; recreate `testdata/cases` before each
  diff/gate.
- `manifest.py`: zip fixtures embed timestamps and absolute paths; a fresh `record` is needed if
  `make_manifest_testdata.py` reruns.
- `authtime.py`: cases embed absolute PE fixture paths; a fresh `record` is needed if
  `fixtures/make_fixtures.py` reruns.
- `depotkeys.py`: delete `C:\tmp\report.tar.gz` if it exists as a directory before diff/gate.
- `keys.py`: restore `%LOCALAPPDATA%`/`.local/share/zaku` cache files from
  `rust/keys-rs/fixtures/keydb_cache.json` and `manifesthub_cache.json` after every diff/gate.
- `library.py`: set `ZAKURO_LIBRARY_DIR=<abs>/rust/library-rs/fixtures/data` and restore
  `fixtures/data/library.jsonl` from `fixtures/seed_library.jsonl` before every run.
- `buildinfo.py`, `fakestack.py`: run `fixtures/make_fixtures.py` before record/diff/gate.
- `steamapi.py`: run `fixtures/make_fixtures.py`, set `PYTHONPATH=rust/steamapi-rs/fixtures/offline`,
  and use `--held-out-cases 0`.
- `filesyard_upload.py`: native in `port.rs`; offline test seam turns on only when
  `fixtures/offline/sitecustomize.py` patches `urllib.request`.
- `upload.py`: gate/diff need the committed offline stub: set
  `PYTHONPATH=<repo>/rust/upload-rs/fixtures/offline` (it answers FilesYard and matchaup.my
  from fixtures with no socket).
- `acf.py`, `csrin.py`, `prep.py` have hand-written trim/urlencode/radix parsing warnings; parity
  cases were added for obligations.
- `fixrecord-rs`, `fixjournal-rs`, `goldberg-rs` gate with `--held-out-cases 0` under ADR-021
  because their write cases leave state in `C:\.zaku-fixes` and `C:\tmp\report.tar.gz` between
  runs; reset that state before each record/diff/gate. `fixjournal-rs` also mutates its fixture
  journals: run `python rust/fixjournal-rs/make_inputs.py` before every diff/gate.
- `C:\tmp\report.tar.gz` must be deleted before any diff/gate (environment artifact; creates
  PermissionError 13 vs recorded Errno 2).
- `fixapply-rs`: run `python rust/fixapply-rs/make_inputs.py` before every `record`, `diff` and
  `gate`. The apply cases write into `rust/fixapply-rs/fixtures/game_apply` and `game_apply2`.
- `fixauth-rs`: run `fixtures/make_fixtures.py` with `ZY_RYUU_KEY` and `ZY_HUBCAP_KEY` unset.
- Run `C:/Users/Mfree/AppData/Local/Temp/opencode/cleansafe.py` before and after every
  `diff`/`gate` to clear stale `C:\` artifacts.
- Lift tool staging: `rust/app/tests/app_cases.rs` stages a temp copy of `rust/app-cases`, merges
  the shared `files/` fixture snapshot into each TOML input, maps `.exe` to `[EXE]` and `[REPO]`
  to a wildcard, and runs trycmd with a relative path. Lift copies `fix.py` and `vendor/rune` to
  the stage root and clears read-only flags on fixtures before overwrite or delete.

### Gated units (44 before lift; all 57 gates passed before lift)

| Unit | Crate | Cases | Notes |
| --- | --- | ---: | --- |
| `acf.py` | `rust/acf-rs` | 1837/1837 | |
| `appinfo.py` | `rust/appinfo-rs` | 2129/2129 | |
| `archive.py` | `rust/archive-rs` | 95/95 | |
| `authtime.py` | `rust/authtime-rs` | 481/481 | `main` kept in Python before lift |
| `batch.py` | `rust/batch-rs` | 226/226 | |
| `buildinfo.py` | `rust/buildinfo-rs` | 37/37 | held-out off (fixture writes) |
| `cdn.py` | `rust/cdn-rs` | 3603/3603 | native `ureq`/`zstd`/`zip` |
| `checkpoint.py` | `rust/checkpoint-rs` | 78/78 | ADR-002 size 4.2x; held-out off |
| `csrin.py` | `rust/csrin-rs` | 1130/1130 | |
| `depotdownloader.py` | `rust/depotdownloader-rs` | 51/51 | includes `tools.py` |
| `depotkeys.py` | `rust/depotkeys-rs` | 421/421 | positive `config.vdf` paths unreached |
| `dlm.py` | `rust/dlm-rs` | 1116/1116 | |
| `engines.py` | `rust/engines-rs` | 83/83 | |
| `entitlement.py` | `rust/entitlement-rs` | 428/428 | |
| `fakestack.py` | `rust/fakestack-rs` | 14/14 | held-out off (fixture writes) |
| `filesyard_upload.py` | `rust/filesyard-upload-rs` | 197/197 | |
| `fixauth.py` | `rust/fixauth-rs` | 253/253 | credential file 0600; never returns a value |
| `gamedirs.py` | `rust/gamedirs-rs` | 42/42 | |
| `gamefixes.py` | `rust/gamefixes-rs` | 296/296 | |
| `gmrc.py` | `rust/gmrc-rs` | 617/617 | |
| `jobs.py` | `rust/jobs-rs` | 11/11 | |
| `keys.py` | `rust/keys-rs` | 98/98 | restore cache fixtures after runs |
| `library.py` | `rust/library-rs` | 34/34 | held-out off; fixture isolation |
| `linkfixes.py` | `rust/linkfixes-rs` | 256/256 | |
| `loader/` | `rust/loader-rs` | 5/5 | includes `loader/build.py` |
| `log.py` | `rust/log-rs` | 3/3 | bridge only before lift |
| `luatools.py` | `rust/luatools-rs` | 725/725 | |
| `luatoolsauth.py` | `rust/luatoolsauth-rs` | 57/57 | native `ureq`/`native-tls` |
| `manifest.py` | `rust/manifest-rs` | 242/242 | |
| `onlinefix.py` | `rust/onlinefix-rs` | 828/828 | |
| `parallel.py` | `rust/parallel-rs` | 1026/1026 | |
| `plan.py` | `rust/plan-rs` | 1072/1072 | |
| `prep.py` | `rust/prep-rs` | 155/155 | |
| `probe.py` | `rust/probe-rs` | 1129/1129 | |
| `probe_flag0.py` | `rust/probe-flag0-rs` | 246/246 | |
| `provider.py` | `rust/provider-rs` | 221/221 | |
| `rune.py` | `rust/rune-rs` | 1650/1650 | needs `ZAKU_RUNE_HOME` at repo root |
| `safepath.py` | `rust/safepath-rs` | 2195/2196 | ADR-001 size 5.2x; 1 accepted known failure |
| `steamapi.py` | `rust/steamapi-rs` | 39/39 | offline urllib stub; held-out off |
| `steamcmd.py` | `rust/steamcmd-rs` | 496/496 | |
| `steamcmd_pics.py` | `rust/steamcmd-pics-rs` | 147/147 | |
| `upload.py` | `rust/upload-rs` | 96/96 | |
| `vdf.py` | `rust/vdf-rs` | 952/952 | |
| `verify_depot.py` | `rust/verify-depot-rs` | 763/763 | |

### Not ported (2)

`zaku_scratch.py` (adapter or Phase 5 rewrite) and `exe_smoke.py` (Phase 5 Rust integration
test) stay Python; all other original units are gated (see the closure leaf crates table and the
gated units table above).
