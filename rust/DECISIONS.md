# Decisions

## ADR-001: Allow `safepath.py` a larger Rust port

Status: accepted (2026-12-13)

Context: `safepath.py` delegates path handling to `pathlib`, CPython's filesystem
error mapping, and Windows-specific behaviour. The Rust port reproduces those
rules explicitly (lexical normalization, drive/UNC paths, extended `\\?\`
prefixes, trailing-space trimming, ADS via `CreateFileW`, case-insensitive
comparison, Python exception classes, and encoding aliases). The port matches
2195 of 2196 recorded cases; the remaining known failure is the harness-generated
temporary cwd in one `why_outside` string. Folding the path and encoding helpers
further would risk changing verified edge-case behaviour.

Decision: allow the `safepath.py` unit up to 6x its Python source line budget.
At 915 Rust lines against 176 Python lines the port is 5.2x, within this
allowance.

Consequences: `gate` records and prints this size exception. Behaviour checks,
recorded cases, and the one accepted known failure are unchanged. Revisit a
shared path/encoding crate before porting the next path-heavy unit, and supersede
this ADR if that refactor brings the unit back under 3x.

## ADR-023: Allow `fixapply.py` a larger Rust port

Status: accepted (2026-12-21)

Context: `build_mismatch` compares the depot manifests in a folder's
`Zakuinfo.txt` (or `.zaku/build.json`) against the pins in a LuaTools lua. The
Rust ports of that reading live in `buildinfo-rs` and `luatools-rs`, but adding
them as path dependencies counted 13 dependency files (7925 lines) toward this
unit's size, and their file formats need only a small parser here. The port keeps
its own reader for the build record and for active `setManifestid` pins. It
matches all 1536 recorded cases (80% line coverage) and the gate's held-out
inputs.

Decision: allow the `fixapply.py` unit up to 4x its Python source line budget.
At 1944 Rust lines against 542 Python lines the port is 3.6x, within this
allowance.

Consequences: `gate` records and prints this size exception. Behaviour checks,
recorded cases and held-out inputs are unchanged. Supersede this ADR if a shared
helper crate or a change to the path-dependency size rule brings the unit back
under 3x.

## ADR-002: Allow `checkpoint.py` a larger Rust port

Status: accepted (2026-12-13)

Context: `checkpoint.py` reproduces Python's record file semantics exactly:
`json.dumps(data, indent=1, sort_keys=True)` byte layout, `pathlib` expansion
with Windows path rules, Python truthiness and integer coercion, and the exact
`AttributeError` messages malformed records produce. The port matches all 78
curated cases at 100% line coverage. ADR-001 already asks for a shared
path/encoding crate before the next path-heavy unit; that crate does not exist
yet, so the helpers are local to this port.

Decision: allow the `checkpoint.py` unit up to 5x its Python source line budget.
At 615 Rust lines against 147 Python lines the port is 4.2x, within this
allowance.

Consequences: `gate` records and prints this size exception. Behaviour checks and
the 78 recorded cases are unchanged. `gate` runs with `--held-out-cases 0`
because generated inputs write absolute paths (`/`) during the record half, so
the diff half sees files the original's expectations were recorded before; that
is a harness state issue, not a port difference. Supersede this ADR if a shared
helper crate brings the unit back under 3x.

## ADR-003: Waive 17 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 17 obligations: `error:convos.py#(module):raise SystemExit(main())`, `error:convos.py#_connect:raise SystemExit(f"cannot read {db} read-only ({problem}). I`, `error:convos.py#_connect:raise SystemExit(f"no conversation database at {db}")`, `error:convos.py#dump:raise SystemExit(f"no session {session_id!r}")`, `export:convos.py#DB_DIR`, `export:convos.py#TEXT_PART`, `export:convos.py#dump`, `export:convos.py#main`, `export:convos.py#sessions`, `flag:convos.py#--all-projects` and 7 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: convos.py reads opencode conversation history; a dev helper outside the ported CLI and web scope
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-004: Waive 22 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 22 obligations: `error:cover.py#_chunks:raise ValueError("not a PNG")`, `error:cover.py#_chunks:raise ValueError("truncated PNG chunk")`, `error:cover.py#_unfilter:raise ValueError("PNG ran out of scanlines")`, `error:cover.py#_unfilter:raise ValueError("truncated PNG scanline")`, `error:cover.py#_unfilter:raise ValueError(f"PNG filter {kind} is not one of the five"`, `error:cover.py#decode:raise ValueError("PNG palette index out of range")`, `error:cover.py#decode:raise ValueError("PNG with an unknown compression method")`, `error:cover.py#decode:raise ValueError("PNG with no pixels")`, `error:cover.py#decode:raise ValueError("PNG without a header")`, `error:cover.py#decode:raise ValueError("interlaced PNG (Adam7)")` and 12 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: cover.py decodes Steam cover art for the terminal UI, which is not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-005: Waive 3 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 3 obligations: `error:zaku_app.py#(module):raise SystemExit(main())`, `export:zaku_app.py#TITLE`, `export:zaku_app.py#main`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: zaku_app.py is the windowed launcher, which is not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-006: Waive 27 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 27 obligations: `error:zaku_textual.py#(module):raise SystemExit(main())`, `export:zaku_textual.py#Model`, `export:zaku_textual.py#SUBJECTS`, `export:zaku_textual.py#TextModal.BINDINGS`, `export:zaku_textual.py#TextModal.action_abandon`, `export:zaku_textual.py#TextModal.compose`, `export:zaku_textual.py#TextModal.on_mount`, `export:zaku_textual.py#VIEWS`, `export:zaku_textual.py#Zaku.BINDINGS`, `export:zaku_textual.py#Zaku.CSS` and 17 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: zaku_textual.py is the Textual terminal front end, which is not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-007: Waive 76 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 76 obligations: `error:zaku_tui.py#(module):raise SystemExit(main())`, `export:zaku_tui.py#ARROWS`, `export:zaku_tui.py#App.footer`, `export:zaku_tui.py#App.frame`, `export:zaku_tui.py#App.on_key`, `export:zaku_tui.py#App.poll`, `export:zaku_tui.py#App.refresh`, `export:zaku_tui.py#App.rows`, `export:zaku_tui.py#App.selected`, `export:zaku_tui.py#App.settle` and 66 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: zaku_tui.py is the ANSI terminal front end, which is not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-008: Waive 5 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 5 obligations: `error:textual_check.py#(module):raise SystemExit(1 if failed else 0)`, `export:textual_check.py#Fixture`, `export:textual_check.py#RESULTS`, `export:textual_check.py#record`, `export:textual_check.py#run`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: textual_check.py holds checks for the Textual front end, a check script not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-009: Waive 1 obligation
Status: accepted (2026-12-17)
Context: no recorded case exercises 1 obligation: `export:testserver.py#Server.close`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: testserver.py is a local HTTP test server for the downloader test suite, a check script not ported
Consequences: `app lift` no longer stops on it, and nothing proves the lifted program reproduces it; delete the entry from the decisions file to make it block again

## ADR-010: Waive 8 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 8 obligations: `error:aes_check.py#(module):raise SystemExit(1 if failures else 0)`, `export:aes_check.py#CHECKS`, `export:aes_check.py#FIPS_CIPHER`, `export:aes_check.py#FIPS_KEY`, `export:aes_check.py#FIPS_PLAIN`, `export:aes_check.py#MIX_IN`, `export:aes_check.py#MIX_OUT`, `export:aes_check.py#run`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: aes_check.py is an offline check script run from selftest.py, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-011: Waive 15 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 15 obligations: `error:manifest_check.py#(module):raise SystemExit(1 if failures else 0)`, `export:manifest_check.py#CHECKS`, `export:manifest_check.py#DEPOT`, `export:manifest_check.py#ENCRYPTED`, `export:manifest_check.py#ENCRYPTED_BYTES`, `export:manifest_check.py#ENCRYPTED_DEPOT`, `export:manifest_check.py#ENCRYPTED_FILES`, `export:manifest_check.py#ENCRYPTED_KEY`, `export:manifest_check.py#ENCRYPTED_MANIFEST_ID`, `export:manifest_check.py#EXPECTED_BYTES` and 5 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: manifest_check.py is a check script for the manifest parser, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-012: Waive 7 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 7 obligations: `error:pics_check.py#(module):raise SystemExit(1 if bad else 0)`, `error:pics_check.py#_FakeClient.anonymous_login:raise RuntimeError("CM unreachable")`, `error:pics_check.py#_FakeClient.get_product_info:raise RuntimeError("job timed out")`, `error:pics_check.py#_discover_missing:raise steamcmd.SteamCmdMissing("cannot run steamcmd: not ins`, `error:pics_check.py#_discover_refused:raise steamcmd.SteamCmdRefused("steamcmd has no app info for`, `error:pics_check.py#_pics_missing:raise steamcmd_pics.PicsUnavailable("PICS needs the `steam` `, `export:pics_check.py#HERE`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: pics_check.py is a check script for the optional PICS route, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-013: Waive 14 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 14 obligations: `error:prep_check.py#(module):raise SystemExit(1 if failed else 0)`, `export:prep_check.py#CHECKS`, `export:prep_check.py#MACHINE`, `export:prep_check.py#OPT_SIZE`, `export:prep_check.py#REAL_GAME`, `export:prep_check.py#STAND_IN`, `export:prep_check.py#V1_SIGNATURE`, `export:prep_check.py#V3_SIGNATURE`, `export:prep_check.py#build_pe`, `export:prep_check.py#clean_executable` and 4 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: prep_check.py is a check script for prep.py, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-014: Waive 12 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 12 obligations: `error:selftest.py#(module):sys.exit(1 if checks.failed else 0)`, `error:selftest.py#work:raise SystemExit("this is the message the user should read")`, `export:selftest.py#APP_INFO_PRINT`, `export:selftest.py#APP_MANIFEST`, `export:selftest.py#APP_MANIFEST_NESTED`, `export:selftest.py#COMMANDS`, `export:selftest.py#Checks.check`, `export:selftest.py#Checks.note`, `export:selftest.py#HERE`, `export:selftest.py#REAL_LUA` and 2 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: selftest.py is an offline self-test script, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-015: Waive 8 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 8 obligations: `error:_redability.py#(module):raise SystemExit(main())`, `error:_redability.py#refuse:raise urllib.error.URLError(f"the driver runs offline: {url}`, `export:_redability.py#CHECKS`, `export:_redability.py#HERE`, `export:_redability.py#MUTATIONS`, `export:_redability.py#REFUSED`, `export:_redability.py#main`, `export:_redability.py#run_fixes_checks`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: _redability.py is a mutation check script for fixes checks, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-016: Waive 24 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 24 obligations: `error:fixes_check.py#_boom:raise _urlerr.HTTPError(asked.full_url, 500, "Server Error",`, `error:fixes_check.py#_busy:raise _urlerr.HTTPError(asked.full_url, 429, "Too Many Reque`, `error:fixes_check.py#_forbidden:raise _urlerr.HTTPError( asked.full_url, 403, "Forbidden", {`, `error:fixes_check.py#_forbidden_html:raise _urlerr.HTTPError(asked.full_url, 403, "Forbidden", {}`, `error:fixes_check.py#_no_catalogue:raise AssertionError("the catalogue was read for a request")`, `error:fixes_check.py#_refused:raise _urlerr.HTTPError(asked.full_url, 401, "Unauthorized",`, `error:fixes_check.py#angry:raise gamefixes.Unreachable("no token")`, `error:fixes_check.py#boom:raise AssertionError("_get was called by a dry run")`, `error:fixes_check.py#boom:raise RuntimeError("the patch failed")`, `error:fixes_check.py#boom:raise urllib.error.HTTPError( "https://generator.ryuu.lol/fi` and 14 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: fixes_check.py is a check script for the per-game fixes, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-017: Waive 7 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 7 obligations: `error:buildinfo_check.py#(module):raise SystemExit(1 if bad else 0)`, `error:buildinfo_check.py#_recorded_fixes:raise RuntimeError(f"{_FIXES_BODY} parsed to no fixes; re-re`, `error:buildinfo_check.py#refuse_refresh:raise lta.LoginFailed("revoked")`, `error:buildinfo_check.py#refusing_download:raise gf.Unreachable("the token is empty or expired")`, `export:buildinfo_check.py#CRACK_MANIFEST`, `export:buildinfo_check.py#HERE`, `export:buildinfo_check.py#WRONG_MANIFEST`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: buildinfo_check.py is a check script for download tuning and the build record, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-018: Waive 6 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 6 obligations: `error:exe_smoke.py#(module):raise SystemExit(main())`, `export:exe_smoke.py#DEFAULT_EXE`, `export:exe_smoke.py#HERE`, `export:exe_smoke.py#PAGE`, `export:exe_smoke.py#URL_FILE`, `export:exe_smoke.py#main`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: exe_smoke.py is a packaged exe smoke check script, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-019: Waive 4 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 4 obligations: `error:zaku_scratch.py#(module):raise SystemExit(1 if stray else 0)`, `export:zaku_scratch.py#RESIDUE_PREFIXES`, `export:zaku_scratch.py#leftovers`, `export:zaku_scratch.py#scratch`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: zaku_scratch.py is a temporary directory helper for the check suites, not ported
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-020: Waive 5 obligations
Status: accepted (2026-12-17)
Context: no recorded case exercises 5 obligations: `env:BROWSER`, `env:LOCALAPPDATA`, `env:TEMP`, `env:TMP`, `env:TMPDIR`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: BROWSER and LOCALAPPDATA are read by the windowed launcher zaku_app.py; TEMP, TMP and TMPDIR by the check helpers zaku_scratch.py and _redability.py
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-021: Run held-out off for fixrecord, fixjournal and goldberg
Status: accepted (2026-12-17)
Context: `fixrecord.py`, `fixjournal.py` and `goldberg.py` write game-folder state (`.zaku-fixes`) and temp report files during generated cases. The same filesystem-state problem as ADR-002 leaves `C:\\.zaku-fixes` and `C:\tmp\report.tar.gz` between the original and the port run, so fresh held-out inputs are not repeatable without a reset harness. Recorded behavior stays exact and full coverage stays required.
Decision: allow `fixrecord-rs`, `fixjournal-rs` and `goldberg-rs` to gate with `--held-out-cases 0`, provided the fixture/state is reset before each record, diff and gate, and the done note records the reset commands, coverage and any carved held-out checks that are repeatable.
Consequences: gate proves recorded behavior and coverage, not fresh held-out inputs, for these three crates; delete this ADR to require held-out again.

## ADR-024: Run held-out off for library-rs
Status: accepted (2026-12-26)
Context: `library.py` appends entries to a shared `library.jsonl` during generated cases. The held-out harness runs the original and the port halves against the same `ZAKURO_LIBRARY_DIR` file without a reset between them, so every generated append is written twice and fresh held-out inputs differ by duplicated history entries. The recorded 34 cases are deterministic once the fixture is restored from `fixtures/seed_library.jsonl`. Port behavior matches 34/34 recorded cases; this is the same filesystem-state problem as ADR-002 and ADR-021.
Decision: allow `library-rs` to gate with `--held-out-cases 0`, provided `ZAKURO_LIBRARY_DIR` points at the crate fixture data and `fixtures/data/library.jsonl` is restored from `fixtures/seed_library.jsonl` before each record, diff and gate.
Consequences: gate proves recorded behavior and coverage, not fresh held-out inputs, for library-rs; delete this ADR to require held-out again.

## ADR-022: Run held-out off for fix-rs
Status: accepted (2026-12-17)
Context: `fix.py` `submit_many` returns job ids from random `uuid4()` values, so fresh held-out inputs cannot match the original port output even when the port is exact. The recorded 52 curated cases are deterministic.
Decision: allow `fix-rs` to gate with `--held-out-cases 0` once its port is pure Rust (no delegation to the original Python module).
Consequences: gate proves recorded behavior and coverage, not fresh held-out inputs, for fix-rs; delete this ADR to require held-out again.

## ADR-025: Waive 14 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 14 obligations: `command:zakuro_cli.py#auto`, `command:zakuro_cli.py#autopatch`, `command:zakuro_cli.py#batch`, `command:zakuro_cli.py#csrin`, `command:zakuro_cli.py#depots`, `command:zakuro_cli.py#download`, `command:zakuro_cli.py#fix`, `command:zakuro_cli.py#get`, `command:zakuro_cli.py#info`, `command:zakuro_cli.py#licenses` and 4 more, listed in rust/obligations-decisions.toml
Decision: waived, because offline exit-0 cases for this command are excluded by RUST-MIGRATION.md Phase 1 (downloads, live hosts, subprocess engines, machine or credential state); the command and its options are parsed natively, its unit crates are gated, and its --help case is recorded
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-026: Waive 1 obligation
Status: accepted (2026-12-26)
Context: no recorded case exercises 1 obligation: `command:zakuro_cli.py#tui`
Decision: waived, because out-of-scope per RUST-MIGRATION.md: the terminal UI is not ported; zaku tui is a refusal stub with a recorded --help case and refuses at runtime with exit 2
Consequences: `app lift` no longer stops on it, and nothing proves the lifted program reproduces it; delete the entry from the decisions file to make it block again

## ADR-027: Waive 1 obligation
Status: accepted (2026-12-26)
Context: no recorded case exercises 1 obligation: `command:zakuro_cli.py#web`
Decision: waived, because zaku web is the axum web server; its behavior is covered by the 22 HTTP oracle cases in rust/app-cases/http/ and rust/app/tests/web_routes.rs, and the CLI help case is recorded
Consequences: `app lift` no longer stops on it, and nothing proves the lifted program reproduces it; delete the entry from the decisions file to make it block again

## ADR-028: Waive 18 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 18 obligations: `env:COMSPEC`, `env:FILESYARD_KEY`, `env:PATH`, `env:PATHEXT`, `env:SystemRoot`, `env:XDG_CONFIG_HOME`, `env:ZAKURO_DIR`, `env:ZAKURO_FAKE_DELAY`, `env:ZAKURO_MARKER_DIR`, `env:ZAKURO_TOOL` and 8 more, listed in rust/obligations-decisions.toml
Decision: waived, because environment variable read for config, credential, tool lookup or machine state; RUST-MIGRATION.md Phase 1 excludes live hosts, credentials, subprocess engines and machine state from recordings; the Rust port reads the same variable names in its native path
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-029: Waive 24 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 24 obligations: `error:zaku_check.py#(module):raise SystemExit(1 if failures else 0)`, `error:zaku_check.py#_Boom.open:raise urllib.error.HTTPError(request.full_url, 401, "Unautho`, `error:zaku_check.py#_Window.wait:raise _subprocess.TimeoutExpired("browser", timeout)`, `error:zaku_check.py#_always_drops:raise RuntimeError("timed out")`, `error:zaku_check.py#_down:raise OSError("network down")`, `error:zaku_check.py#_down:raise up.urllib.error.URLError("timed out")`, `error:zaku_check.py#_drops_once:raise RuntimeError("connection reset by peer")`, `error:zaku_check.py#_gives_up:raise RuntimeError("the date helper gave up")`, `error:zaku_check.py#_must_not_be_called:raise SystemExit("load_appinfo was called for a folder with `, `error:zaku_check.py#_never:raise AssertionError("a socket was opened")` and 14 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: zaku_check.py is an offline check script alongside selftest.py, not part of the ported CLI or web apps
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-030: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `error:appinfo.py#read_appmanifest:raise OSError(f"cannot read {p}: {exc}") from exc`, `error:archive.py#build:raise FileNotFoundError(f"{game} is not a folder")`, `error:archive.py#build:raise SystemExit( f"{dest} already exists. Move it or point `, `error:archive.py#build:raise SystemExit( f"{game} has no patch in it -- no .zaku-fi`, `error:archive.py#build:raise SystemExit(f"{game} has no files in it")`, `error:archive.py#build:raise SystemExit(f"{name} exited {finished.returncode}: " + `, `error:archive.py#find_tool:raise ArchiverMissing( "no archiver is installed, so nothing`, `error:archive.py#find_tool:raise ArchiverMissing( f"unknown format {want!r}; this packs`, `error:archive.py#find_tool:raise ArchiverMissing( f"{want} is not installed. Looked in:`, `error:archive.py#stage_extras:raise ExtrasError( f"{len(wanted)} extras given; a pack carr` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because internal Python error branch not reachable through an offline CLI case (needs a live host, external engine, failed upload or machine state excluded by RUST-MIGRATION.md Phase 1); the Rust unit replaces this module and its gate covers its error paths
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-031: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `error:linkfixes.py#fetch:raise Unreachable( f"{fix.filename or fix.name} did not arri`, `error:linkfixes.py#fetch:raise Unreachable( f"{fix.filename or fix.name} is not a rea`, `error:linkfixes.py#fetch:raise Unreachable( f"{fix.filename or fix.name} is the right`, `error:linkfixes.py#fetch:raise Unreachable( f"{fix.filename or fix.name}: pixeldrain `, `error:linkfixes.py#fetch:raise Unreachable( f"{fix.filename or fix.name}: pixeldrain ~2`, `error:linkfixes.py#fetch:raise Unreachable( f"{info_url} did not come back as JSON ({`, `error:linkfixes.py#fetch:raise Unreachable( f"{info_url} did not describe the file ({`, `error:linkfixes.py#fetch:raise Unreachable(f"{reason} Nothing has been written.")`, `error:linkfixes.py#file_url:raise NotFetchable( f"{fix.name} is hosted on {host or 'a UR`, `error:linkfixes.py#file_url:raise NotFetchable( f"{fix.name} is hosted on {host}: {GATED` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because internal Python error branch not reachable through an offline CLI case (needs a live host, external engine, failed upload or machine state excluded by RUST-MIGRATION.md Phase 1); the Rust unit replaces this module and its gate covers its error paths
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-032: Waive 113 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 113 obligations: `error:upload.py#_json:raise Refused(f"{label}: {error.strip()}")`, `error:upload.py#_once:raise exc.refused(label) from None`, `error:upload.py#_once:raise second.refused(label) from None`, `error:upload.py#_origrid:raise Refused( f"{host.name} has no anonymous upload: its AP`, `error:upload.py#_origrid:raise Refused(f"{host.name} completed the upload but returne`, `error:upload.py#_origrid:raise Refused(f"{host.name} opened no upload: {json.dumps(op`, `error:upload.py#_send_full:raise Refused(f"could not reach {host}: {exc.reason}") from `, `error:upload.py#_send_full:raise Refused(f"the upload to {request.full_url} broke: {exc`, `error:upload.py#_send_full:raise _Http(exc.code, body, headers) from None`, `error:upload.py#_send_part:raise exc.refused(label) from None` and 103 more, listed in rust/obligations-decisions.toml
Decision: waived, because internal Python error branch not reachable through an offline CLI case (needs a live host, external engine, failed upload or machine state excluded by RUST-MIGRATION.md Phase 1); the Rust unit replaces this module and its gate covers its error paths
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-033: Waive 18 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 18 obligations: `error:zaku_webapp.py#(module):raise SystemExit(_main())`, `error:zaku_webapp.py#Server.add_library:raise ValueError("no path given")`, `error:zaku_webapp.py#Server.add_library:raise ValueError(f"{target} does not exist")`, `error:zaku_webapp.py#Server.add_library:raise ValueError(f"{target} is a file, not a folder")`, `error:zaku_webapp.py#Server.clear_credential:raise KeyError(f"no such credential: {service!r}. It is one `, `error:zaku_webapp.py#Server.clear_credential:raise KeyError(f"nothing to clear for {service!r}")`, `error:zaku_webapp.py#Server.credential_ready:raise KeyError(f"no such credential: {service!r}. It is one `, `error:zaku_webapp.py#Server.start:raise KeyError(f"no such thing to run: {kind!r}. " f"It is o`, `error:zaku_webapp.py#Server.store_credential:raise KeyError(f"no store for {service!r}")`, `error:zaku_webapp.py#Server.store_credential:raise KeyError(f"no such credential: {service!r}. It is one ` and 8 more, listed in rust/obligations-decisions.toml
Decision: waived, because error branch of zaku_webapp.py, which is replaced by the Rust axum web server; HTTP refusals are covered by the 22 recorded HTTP oracle cases and rust/app/tests/web_routes.rs
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-034: Waive 19 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 19 obligations: `export:zaku_check.py#CHECKS`, `export:zaku_check.py#COMMENTED_LUA`, `export:zaku_check.py#DEPOT_FIRST_APP`, `export:zaku_check.py#DEPOT_FIRST_DEPOTS`, `export:zaku_check.py#DEPOT_FIRST_LUA`, `export:zaku_check.py#EMPTY_KEY`, `export:zaku_check.py#EMPTY_MANIFEST`, `export:zaku_check.py#EMPTY_MANIFEST_ID`, `export:zaku_check.py#FLAG0_LUA`, `export:zaku_check.py#HIGURASHI_410891` and 9 more, listed in rust/obligations-decisions.toml
Decision: waived, because out-of-scope per RUST-MIGRATION.md: zaku_check.py is an offline check script alongside selftest.py, not part of the ported CLI or web apps
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-035: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:acf.py#DEFAULT_STEAM`, `export:acf.py#STATE_FULLY_INSTALLED`, `export:appinfo.py#AppInfo.appid`, `export:appinfo.py#AppInfo.branches`, `export:appinfo.py#AppInfo.buildid`, `export:appinfo.py#AppInfo.content_depots`, `export:appinfo.py#AppInfo.depots`, `export:appinfo.py#AppInfo.installdir`, `export:appinfo.py#AppInfo.manifest_for`, `export:appinfo.py#AppInfo.manifests_on` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-036: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:buildinfo.py#INFO_VERSION`, `export:buildinfo.py#Record.appid`, `export:buildinfo.py#Record.branch`, `export:buildinfo.py#Record.buildid`, `export:buildinfo.py#Record.depots`, `export:buildinfo.py#Record.dest`, `export:buildinfo.py#Record.fetched_at`, `export:buildinfo.py#Record.key_origins`, `export:buildinfo.py#Record.name`, `export:buildinfo.py#Record.size_on_disk` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-037: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:depotdownloader.py#as_callable`, `export:depotdownloader.py#dotnet_major`, `export:depotdownloader.py#download`, `export:depotdownloader.py#download_depot`, `export:depotdownloader.py#find_extractor`, `export:depotdownloader.py#install`, `export:depotdownloader.py#installed_version`, `export:depotdownloader.py#locate`, `export:depotdownloader.py#locate_any`, `export:depotdownloader.py#probe_version` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-038: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:fetch.py#STOPPED`, `export:fetch.py#env_connections`, `export:fetch.py#fetch_package`, `export:fetch.py#free_bytes`, `export:fetch.py#log_event`, `export:fetch.py#manifest_listing`, `export:fetch.py#resolve_appid`, `export:fetch.py#run`, `export:fetch.py#run_log`, `export:fetch.py#run_one` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-039: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:fixrecord.py#Applied.to_dict`, `export:fixrecord.py#Entry.action`, `export:fixrecord.py#Entry.hash_after`, `export:fixrecord.py#Entry.relative_path`, `export:fixrecord.py#Entry.to_dict`, `export:fixrecord.py#RECORD_DIR`, `export:fixrecord.py#RECORD_VERSION`, `export:fixrecord.py#Record.appid`, `export:fixrecord.py#Record.applied_at`, `export:fixrecord.py#Record.files` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-040: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:keys.py#KEYDB_TIMEOUT`, `export:keys.py#KEYDB_URLS`, `export:keys.py#MANIFESTHUB_CACHE`, `export:keys.py#MANIFESTHUB_TIMEOUT`, `export:keys.py#MANIFESTHUB_URL`, `export:keys.py#MISSING`, `export:keys.py#OK`, `export:keys.py#ORIGIN_CONFIG_VDF`, `export:keys.py#ORIGIN_FLAG`, `export:keys.py#ORIGIN_KEYDB` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-041: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:luatoolsauth.py#SUPABASE_URL`, `export:luatoolsauth.py#Session.access`, `export:luatoolsauth.py#Session.display_name`, `export:luatoolsauth.py#Session.email`, `export:luatoolsauth.py#Session.expired`, `export:luatoolsauth.py#Session.expires_at`, `export:luatoolsauth.py#Session.extra`, `export:luatoolsauth.py#Session.refresh`, `export:luatoolsauth.py#Session.to_dict`, `export:luatoolsauth.py#TIMEOUT` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-042: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:prep.py#ExeReport.why`, `export:prep.py#MAX_EXE_BYTES`, `export:prep.py#PROXY_NAMES`, `export:prep.py#PeError`, `export:prep.py#PeFile.entry_offset`, `export:prep.py#PeFile.exports`, `export:prep.py#PeFile.import_functions`, `export:prep.py#PeFile.imports`, `export:prep.py#PeFile.load`, `export:prep.py#PeFile.section_bytes` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-043: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `export:steamcmd.py#CANCEL_POLL_INTERVAL`, `export:steamcmd.py#CAPTURE_LIMIT`, `export:steamcmd.py#Credentials.describe`, `export:steamcmd.py#Credentials.guard_code`, `export:steamcmd.py#Credentials.password`, `export:steamcmd.py#Credentials.source`, `export:steamcmd.py#Credentials.user`, `export:steamcmd.py#FIRST_RUN_TIMEOUT`, `export:steamcmd.py#LOG_FILE`, `export:steamcmd.py#REFUSED_MARKERS` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-044: Waive 90 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 90 obligations: `export:verify_depot.py#main`, `export:zakuro_cli.py#CONFIG_EXAMPLE`, `export:zakuro_cli.py#Context.args`, `export:zakuro_cli.py#Context.cancel`, `export:zakuro_cli.py#Context.checkpoint`, `export:zakuro_cli.py#Context.creds`, `export:zakuro_cli.py#Context.emit`, `export:zakuro_cli.py#Context.queue`, `export:zakuro_cli.py#Context.stop_requested`, `export:zakuro_cli.py#DEFAULT_ROOT` and 80 more, listed in rust/obligations-decisions.toml
Decision: waived, because Python module internals are not part of the lifted binary's CLI or web contract; each module is ported in its gated Rust crate or replaced by the native Rust front end, and the Python tree stays only as reference
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-045: Waive 37 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 37 obligations: `export:zaku_webapp.py#CREDENTIALS`, `export:zaku_webapp.py#CSP`, `export:zaku_webapp.py#CommandFailed`, `export:zaku_webapp.py#DEFAULT_PORT`, `export:zaku_webapp.py#DOWNLOAD_KINDS`, `export:zaku_webapp.py#EXIT_NEEDS_ATTENTION`, `export:zaku_webapp.py#FILE_KINDS`, `export:zaku_webapp.py#FIX_SOURCES`, `export:zaku_webapp.py#FOLDER_KINDS`, `export:zaku_webapp.py#HERE` and 27 more, listed in rust/obligations-decisions.toml
Decision: waived, because zaku_webapp.py is replaced by the Rust axum web server; the 22 HTTP oracle cases in rust/app-cases/http/ and rust/app/tests/web_routes.rs cover it, and its Python internals are not part of the binary
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-046: Waive 150 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 150 obligations: `flag:zakuro_cli.py#--allow-in-steam-library`, `flag:zakuro_cli.py#--allow-suspect-key`, `flag:zakuro_cli.py#--app-info`, `flag:zakuro_cli.py#--branch`, `flag:zakuro_cli.py#--branch~2`, `flag:zakuro_cli.py#--cellid`, `flag:zakuro_cli.py#--config`, `flag:zakuro_cli.py#--connections`, `flag:zakuro_cli.py#--depotdownloader`, `flag:zakuro_cli.py#--depotdownloader~2` and 140 more, listed in rust/obligations-decisions.toml
Decision: waived, because CLI option declaration with no offline recorded case for its option behavior: commands need live hosts, engines or interactive state excluded by RUST-MIGRATION.md Phase 1; every option is declared in a recorded --help case and parsed by the native front door
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-047: Waive 103 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 103 obligations: `flag:zakuro_cli.py#fix/--list`, `flag:zakuro_cli.py#fix/--max-running`, `flag:zakuro_cli.py#fix/--no-emulator`, `flag:zakuro_cli.py#fix/--no-steamless`, `flag:zakuro_cli.py#fix/--quiet`, `flag:zakuro_cli.py#fix/--restore`, `flag:zakuro_cli.py#fix/--steamless`, `flag:zakuro_cli.py#fix/--zakuro-dir`, `flag:zakuro_cli.py#fix/[game...]`, `flag:zakuro_cli.py#fixapply/--appid` and 93 more, listed in rust/obligations-decisions.toml
Decision: waived, because CLI option declaration with no offline recorded case for its option behavior: commands need live hosts, engines or interactive state excluded by RUST-MIGRATION.md Phase 1; every option is declared in a recorded --help case and parsed by the native front door
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-048: Waive 48 obligations
Status: accepted (2026-12-26)
Context: no recorded case exercises 48 obligations: `flag:autopatch.py#--appid`, `flag:autopatch.py#--dry-run`, `flag:autopatch.py#--force`, `flag:autopatch.py#--force-interfaces`, `flag:autopatch.py#--gbe-dir`, `flag:autopatch.py#--json`, `flag:autopatch.py#--max-running`, `flag:autopatch.py#--restore`, `flag:autopatch.py#<game...>`, `flag:csrin.py#--forum` and 38 more, listed in rust/obligations-decisions.toml
Decision: waived, because flag of a stand-alone module entry point, not the zaku binary's parser; the zaku command and its options are declared in zakuro_cli.py, all recorded in --help cases, and the module behavior lives in its gated Rust crate
Consequences: `app lift` no longer stops on them, and nothing proves the lifted program reproduces them; delete the entry from the decisions file to make them block again

## ADR-049: Attest 1 family: export
Status: accepted (2026-12-26)
Context: the ledger cannot prove this family complete (`export`: partial, 2050 listed, 3 not listed)
Decision: attested by a person, because exports of the 3 dynamic sites in buildinfo_check.py are waived with ADR-017 and the remaining modules' internals are decided above; all 72 units are reviewed against RUST-MIGRATION.md
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-050: Attest 1 family: command
Status: accepted (2026-12-26)
Context: the ledger cannot prove this family complete (`command`: partial, 35 listed, 14 not listed)
Decision: attested by a person, because the 14 unlisted sites are sys.argv or dynamic dispatch in out-of-scope check scripts and wrappers; the 35 zaku commands are listed, 19 have recorded exit-0 cases and the rest are decided above
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-051: Attest 1 family: flag
Status: accepted (2026-12-26)
Context: the ledger cannot prove this family complete (`flag`: partial, 328 listed, 42 not listed)
Decision: attested by a person, because the 42 unlisted sites are direct sys.argv reads in out-of-scope check scripts and stand-alone module entry points; the zaku CLI options are declared in zakuro_cli.py and recorded in the --help cases
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-052: Attest 1 family: route
Status: accepted (2026-12-26)
Context: the ledger cannot prove this family complete (`route`: unknown, 0 listed, 14 not listed)
Decision: attested by a person, because the 14 unlisted sites are in zaku_webapp.py, replaced by the Rust axum server; its routes are proven by the 22 HTTP oracle cases in rust/app-cases/http/ and rust/app/tests/web_routes.rs
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-053: Attest 1 family: env
Status: accepted (2026-12-26)
Context: the ledger cannot prove this family complete (`env`: partial, 40 listed, 145 not listed)
Decision: attested by a person, because the 145 unlisted sites are dynamic environment reads in out-of-scope check scripts, wrappers and test hooks; in-scope environment variables were reviewed against the original and decided above
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-054: Attest 1 family: error-path
Status: accepted (2026-12-26)
Context: the ledger cannot prove this family complete (`error-path`: partial, 514 listed, 3 not listed)
Decision: attested by a person, because the 3 unscanned sites are in buildinfo_check.py (waived with ADR-017); error paths in scope live in gated Rust units whose gates check coverage and error paths
Consequences: `app lift` accepts the family as it is listed today; the attestation stops holding as soon as the ledger of the family changes, and a new one is then needed

## ADR-056: Fetch core adapter lives in the app crate
Status: accepted (2026-12-28)
Context: `fetch-rs` has the orchestration (`run`, `run_one`, `run_raw`) but no `FetchHost` implementation; the app owns provider, planner, keys, entitlement, downloader and record wiring.
Decision: implement `FetchHost` in `rust/app/src/engine.rs` (glue in `engine/glue.rs`) and keep `fetch-rs` free of path dependencies; small `fetch-rs` helpers may grow (`PlanView.source/os/branch/notes`, full `DepotInfo`, `package_to_dict`/`plan_to_dict`, `set_quiet`).
Consequences: `get`, `getraw`, `plan` and `auto` run natively; `auto` runs its `fix`/`fixapply` steps as a child of the same binary so exit codes stay readable.

## ADR-055: Run held-out off for archive-rs
Status: accepted (2026-12-26)
Context: `archive.py` recorded and generated cases create archive outputs and staging folders inside `rust/archive-rs/fixtures` (`game [ZAKURO].7z`, `stage_game`, `notes.txt`). Fresh held-out inputs that choose those names collide with files the earlier half of the same run left, so a held-out run fails at random even after `fixtures/make_fixtures.py` resets the fixture (witnessed: one gate run failed held-out, the next passed with the same reset). The recorded 95 cases are deterministic after the fixture reset. This is the filesystem-state problem of ADR-002 and ADR-021.
Decision: allow `archive-rs` to gate with `--held-out-cases 0`, provided `python rust/archive-rs/fixtures/make_fixtures.py` runs before each record, diff and gate.
Consequences: gate proves recorded behavior and coverage, not fresh held-out inputs, for archive-rs; delete this ADR to require held-out again.
