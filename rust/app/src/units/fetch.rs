//! Glue for `zaku get`, `getraw` and `auto`: the shared fetch flags, the app
//! id list, the destination guard, and the reporting `zakuro_cli.py` does.

use std::ffi::OsString;
use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use clap::ArgMatches;
use fetch_rs::port::Options;
use serde_json::{Value, json};

use super::appinfo::{arg_error, help_for};
use super::common::{
    banner, env_str, error, expand_user, home_dir, join_path, norm_path, note, out_text, py_json,
    py_repr, rule, warn,
};
use crate::engine::Host;

const BASE_VALUE: [&str; 20] = [
    "--provider",
    "--out",
    "--os",
    "--branch",
    "--emit",
    "--only",
    "--exclude",
    "--depotkey",
    "--keys-file",
    "--entitlement",
    "--steam-root",
    "--library",
    "--connections",
    "--depotdownloader",
    "--max-threads",
    "--username",
    "--password",
    "--manifest-source",
    "--cellid",
    "--max-downloads",
];

const BASE_BOOL: [&str; 14] = [
    "--json",
    "--quiet",
    "--dry-run",
    "--allow-in-steam-library",
    "--include-language",
    "--allow-suspect-key",
    "--no-config-vdf",
    "--no-keydb",
    "--no-manifesthub",
    "--app-info",
    "--no-validate",
    "--keep-going",
    "--lancache",
    "--log-run",
];

const AUTO_VALUE: [&str; 0] = [];
const AUTO_BOOL: [&str; 3] = ["--api-emulator", "--steamless", "--game-fixes"];

const RAW_VALUE: [&str; 3] = ["--app-id", "--depot", "--depot-file"];
const RAW_BOOL: [&str; 0] = [];

/// Every `get`-family flag, parsed once for `get`, `getraw`, `auto` and `plan`.
#[derive(Clone, Debug)]
pub(super) struct CommonArgs {
    pub positional: String,
    pub quiet: bool,
    pub want_json: bool,
    pub dry_run: bool,
    pub allow: bool,
    pub provider: String,
    pub out: String,
    pub os_target: String,
    pub branch: String,
    pub emit: String,
    pub only: String,
    pub exclude: String,
    pub depotkey: String,
    pub keys_file: String,
    pub entitlement: String,
    pub steam_root: String,
    pub library: String,
    pub connections: i64,
    pub depotdownloader: String,
    pub max_threads: i64,
    pub username: String,
    pub password: String,
    pub manifest_source: String,
    pub cellid: String,
    pub max_downloads: i64,
    pub include_language: bool,
    pub allow_suspect: bool,
    pub no_config_vdf: bool,
    pub no_keydb: bool,
    pub no_manifesthub: bool,
    pub app_info: bool,
    pub no_validate: bool,
    pub keep_going: bool,
    pub lancache: bool,
    pub log_run: bool,
    pub api_emulator: bool,
    pub steamless: bool,
    pub game_fixes: bool,
    pub app_id: i64,
    pub depot_values: Vec<String>,
    pub depot_file: String,
}

impl Default for CommonArgs {
    fn default() -> Self {
        Self {
            positional: String::new(),
            quiet: false,
            want_json: false,
            dry_run: false,
            allow: false,
            provider: String::new(),
            out: String::new(),
            os_target: "windows".to_string(),
            branch: String::new(),
            emit: String::new(),
            only: String::new(),
            exclude: String::new(),
            depotkey: String::new(),
            keys_file: String::new(),
            entitlement: String::new(),
            steam_root: String::new(),
            library: String::new(),
            connections: 0,
            depotdownloader: String::new(),
            max_threads: 0,
            username: String::new(),
            password: String::new(),
            manifest_source: String::new(),
            cellid: String::new(),
            max_downloads: 0,
            include_language: false,
            allow_suspect: false,
            no_config_vdf: false,
            no_keydb: false,
            no_manifesthub: false,
            app_info: false,
            no_validate: false,
            keep_going: false,
            lancache: false,
            log_run: false,
            api_emulator: false,
            steamless: false,
            game_fixes: false,
            app_id: 0,
            depot_values: Vec::new(),
            depot_file: String::new(),
        }
    }
}

pub(super) enum Parsed {
    Args(Box<CommonArgs>),
    Exit(ExitCode),
}

fn pair_number(value: &Value) -> Option<i64> {
    match value {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.parse::<i64>().ok(),
        Value::Object(o) => o
            .get("$int")
            .and_then(Value::as_str)
            .and_then(|s| s.parse::<i64>().ok()),
        _ => None,
    }
}

fn int_value(command: &str, flag: &str, raw: &str) -> Result<i64, ExitCode> {
    raw.trim().parse::<i64>().map_err(|_| {
        arg_error(
            command,
            &format!("argument {flag}: invalid int value: '{}'", raw.trim()),
        )
    })
}

fn choice_value(
    command: &str,
    flag: &str,
    raw: &str,
    choices: &[&str],
) -> Result<String, ExitCode> {
    if choices.contains(&raw) {
        Ok(raw.to_string())
    } else {
        Err(arg_error(
            command,
            &format!(
                "argument {flag}: invalid choice: '{raw}' (choose from {})",
                choices.join(", ")
            ),
        ))
    }
}

/// Parse one command's arguments. `extra_value` and `extra_bool` name the flags
/// only that command has.
pub(super) fn parse_common(
    command: &str,
    matches: &ArgMatches,
    extra_value: &[&str],
    extra_bool: &[&str],
) -> Parsed {
    let mut a = CommonArgs::default();
    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            return Parsed::Exit(help_for(command));
        }
        if text.starts_with('-') && text != "-" {
            let name = text.split('=').next().unwrap_or("");
            let inline = text.split_once('=').map(|(_, v)| v.to_string());
            let is_bool = BASE_BOOL.contains(&name) || extra_bool.contains(&name);
            let is_value = BASE_VALUE.contains(&name) || extra_value.contains(&name);
            if !is_bool && !is_value {
                return Parsed::Exit(arg_error(
                    command,
                    &format!("unrecognized arguments: {text}"),
                ));
            }
            if is_bool {
                match name {
                    "--json" => a.want_json = true,
                    "--quiet" => a.quiet = true,
                    "--dry-run" => a.dry_run = true,
                    "--allow-in-steam-library" => a.allow = true,
                    "--include-language" => a.include_language = true,
                    "--allow-suspect-key" => a.allow_suspect = true,
                    "--no-config-vdf" => a.no_config_vdf = true,
                    "--no-keydb" => a.no_keydb = true,
                    "--no-manifesthub" => a.no_manifesthub = true,
                    "--app-info" => a.app_info = true,
                    "--no-validate" => a.no_validate = true,
                    "--keep-going" => a.keep_going = true,
                    "--lancache" => a.lancache = true,
                    "--log-run" => a.log_run = true,
                    "--api-emulator" => a.api_emulator = true,
                    "--steamless" => a.steamless = true,
                    "--game-fixes" => a.game_fixes = true,
                    _ => {}
                }
                continue;
            }
            let value = match inline {
                Some(value) => value,
                None => match iter.next() {
                    Some(next) => next.to_string_lossy().to_string(),
                    None => {
                        return Parsed::Exit(arg_error(
                            command,
                            &format!("argument {name}: expected one argument"),
                        ));
                    }
                },
            };
            match name {
                "--provider" => a.provider = value,
                "--out" => a.out = value,
                "--os" => {
                    match choice_value(command, "--os", &value, &["windows", "linux", "macos"]) {
                        Ok(v) => a.os_target = v,
                        Err(code) => return Parsed::Exit(code),
                    }
                }
                "--branch" => a.branch = value,
                "--emit" => match choice_value(command, "--emit", &value, &["files", "library"]) {
                    Ok(v) => a.emit = v,
                    Err(code) => return Parsed::Exit(code),
                },
                "--only" => a.only = value,
                "--exclude" => a.exclude = value,
                "--depotkey" => a.depotkey = value,
                "--keys-file" => a.keys_file = value,
                "--entitlement" => {
                    match choice_value(command, "--entitlement", &value, &["auto", "on", "off"]) {
                        Ok(v) => a.entitlement = v,
                        Err(code) => return Parsed::Exit(code),
                    }
                }
                "--steam-root" => a.steam_root = value,
                "--library" => a.library = value,
                "--connections" => match int_value(command, "--connections", &value) {
                    Ok(n) => a.connections = n,
                    Err(code) => return Parsed::Exit(code),
                },
                "--depotdownloader" => a.depotdownloader = value,
                "--max-threads" => match int_value(command, "--max-threads", &value) {
                    Ok(n) => a.max_threads = n,
                    Err(code) => return Parsed::Exit(code),
                },
                "--username" => a.username = value,
                "--password" => a.password = value,
                "--manifest-source" => match choice_value(
                    command,
                    "--manifest-source",
                    &value,
                    &["mirror", "archive", "cdn", "auto"],
                ) {
                    Ok(v) => a.manifest_source = v,
                    Err(code) => return Parsed::Exit(code),
                },
                "--cellid" => a.cellid = value,
                "--max-downloads" => match int_value(command, "--max-downloads", &value) {
                    Ok(n) => a.max_downloads = n,
                    Err(code) => return Parsed::Exit(code),
                },
                "--app-id" => match int_value(command, "--app-id", &value) {
                    Ok(n) => a.app_id = n,
                    Err(code) => return Parsed::Exit(code),
                },
                "--depot" => a.depot_values.push(value),
                "--depot-file" => a.depot_file = value,
                _ => {}
            }
            continue;
        }
        if a.positional.is_empty() {
            a.positional = text;
        } else {
            return Parsed::Exit(arg_error(
                command,
                &format!("unrecognized arguments: {text}"),
            ));
        }
    }
    Parsed::Args(Box::new(a))
}

fn default_root() -> String {
    home_dir()
        .map(|home| join_path(&home, "zakuro-depots"))
        .unwrap_or_else(|| "zakuro-depots".to_string())
}

/// Python `_ids_from_arg`: comma or space separated depot ids, junk warned.
fn ids_from(text: &str) -> Vec<i64> {
    let mut out = Vec::new();
    for chunk in text.replace(' ', ",").split(',') {
        let chunk = chunk.trim();
        if chunk.is_empty() {
            continue;
        }
        if chunk.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(id) = chunk.parse::<i64>() {
                out.push(id);
            }
        } else {
            warn(&format!("ignoring {}: not a depot id", py_repr(chunk)));
        }
    }
    out
}

/// Python `_appids_from`: one id, a name, a file of them, or `-` for stdin.
pub(super) fn appids_from(text: &str, _quiet: bool) -> Vec<i64> {
    let text = text.trim();
    if text.is_empty() {
        return Vec::new();
    }
    let source = if text == "-" {
        let mut buf = String::new();
        let _ = std::io::stdin().read_to_string(&mut buf);
        buf
    } else {
        let expanded = expand_user(text);
        if Path::new(&expanded).is_file() {
            std::fs::read_to_string(&expanded).unwrap_or_default()
        } else {
            text.to_string()
        }
    };
    let mut out: Vec<i64> = Vec::new();
    let mut seen: std::collections::HashSet<i64> = std::collections::HashSet::new();
    for line in source.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let appid = match fetch_rs::port::resolve_appid(line) {
            Ok(id) => id,
            Err(message) => {
                warn(message.strip_prefix("SystemExit: ").unwrap_or(&message));
                continue;
            }
        };
        if !seen.insert(appid) {
            warn(&format!("app {appid} is listed twice; fetching it once"));
            continue;
        }
        out.push(appid);
    }
    out
}

/// `_fetch_options`: the shared flags as `fetch.Options`.
pub(super) fn options_from(a: &CommonArgs) -> Options {
    let out_raw = if a.out.trim().is_empty() {
        default_root()
    } else {
        expand_user(&a.out)
    };
    let connections = if a.connections == 0 {
        fetch_rs::port::env_connections()
    } else {
        a.connections
    };
    let mut extra: Vec<String> = Vec::new();
    if !a.os_target.is_empty() {
        extra.push("-os".to_string());
        extra.push(a.os_target.clone());
    }
    let cell = a.cellid.trim();
    if !cell.is_empty() {
        extra.push("-cellid".to_string());
        extra.push(cell.to_string());
    }
    if a.lancache {
        extra.push("-use-lancache".to_string());
    }
    Options {
        provider: a.provider.trim().to_string(),
        out: norm_path(&out_raw),
        os_target: a.os_target.clone(),
        branch: if a.branch.trim().is_empty() {
            "public".to_string()
        } else {
            a.branch.trim().to_string()
        },
        emit: if a.emit.is_empty() {
            "files".to_string()
        } else {
            a.emit.clone()
        },
        only: ids_from(&a.only),
        exclude: ids_from(&a.exclude),
        include_language: a.include_language,
        include_shared: false,
        use_app_info: a.app_info,
        allow_suspect: a.allow_suspect,
        use_config_vdf: !a.no_config_vdf,
        use_keydb: !a.no_keydb,
        use_manifesthub: !a.no_manifesthub,
        config_vdf: String::new(),
        depotkey: a.depotkey.trim().to_string(),
        keys_file: a.keys_file.trim().to_string(),
        entitlement_mode: if a.entitlement.is_empty() {
            "off".to_string()
        } else {
            a.entitlement.clone()
        },
        steam_root: a.steam_root.clone(),
        library: a.library.clone(),
        connections,
        manifest_source: if a.manifest_source.is_empty() {
            "auto".to_string()
        } else {
            a.manifest_source.clone()
        },
        extra,
        dry_run: a.dry_run,
        keep_going: a.keep_going,
        validate: !a.no_validate,
        depotdownloader: a.depotdownloader.trim().to_string(),
        max_threads: a.max_threads.max(a.max_downloads),
        username: a.username.clone(),
        password: a.password.clone(),
        log_run: a.log_run,
    }
}

/// `_check_cellid`: refuse a non-numeric cell before anything else.
fn check_cellid(cellid: &str) -> Option<ExitCode> {
    let raw_cell = cellid.trim();
    if raw_cell.is_empty() || raw_cell.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    error(&format!(
        "--cellid must be a CDN cell number, not '{raw_cell}'. Leave it out to use the cell Steam suggests, which is what a run reported in its log as 'Using Steam3 suggested CellID: N'."
    ));
    Some(ExitCode::from(1))
}

fn guard_out(out: &str, allow: bool) -> Option<ExitCode> {
    if allow || out.is_empty() {
        return None;
    }
    let dest = norm_path(&expand_user(out));
    let (_, library) = crate::web::state::guard_destination(Path::new(&dest), "download")?;
    let lib = norm_path(&library.to_string_lossy());
    error(&format!(
        "{dest} is inside the Steam library at {lib}. This tool writes downloads, not installs, and putting one there makes Steam's view of the library and the disk disagree. Point --out somewhere else -- a plain empty directory is fine. If you know the existing library is not managed by Steam and you want the game beside it anyway, pass --allow-in-steam-library; nothing is written inside steamapps/ either way."
    ));
    Some(ExitCode::from(1))
}

fn emit_json(payload: &Value) {
    let mut text = String::new();
    py_json(payload, 2, 0, &mut text);
    out_text(&text);
}

fn run_get(a: CommonArgs) -> ExitCode {
    let quiet = a.quiet;
    banner(quiet);
    if let Some(code) = check_cellid(&a.cellid) {
        return code;
    }
    let appids = appids_from(&a.positional, quiet);
    if appids.is_empty() {
        error(
            "no app id given; try `zaku get 658620`, or pass a file of ids, or `-` to read stdin",
        );
        return ExitCode::from(1);
    }
    let out_path = if a.out.trim().is_empty() {
        default_root()
    } else {
        expand_user(&a.out)
    };
    if let Some(code) = guard_out(&out_path, a.allow) {
        return code;
    }
    let options = options_from(&a);
    let want_json = a.want_json;
    let mut host = Host::new().with_cli(quiet, "", "", &a.username, &a.password);
    fetch_rs::port::set_quiet(quiet);
    rule(quiet, "resolving the plan");
    let mut emit = |payload: Value| {
        if want_json {
            emit_json(&payload);
        }
    };
    let mut emit_opt: Option<&mut dyn FnMut(Value)> = Some(&mut emit);
    let (outcomes, code) = fetch_rs::port::run(&appids, &options, &mut host, &mut emit_opt, None);
    if want_json {
        return ExitCode::from(code as u8);
    }
    for outcome in &outcomes {
        if options.dry_run {
            let wanted = if outcome.would_fetch.is_empty() {
                "nothing".to_string()
            } else {
                outcome
                    .would_fetch
                    .iter()
                    .map(i64::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let blocked = if outcome.depots_blocked.is_empty() {
                String::new()
            } else {
                format!(", {} blocked", outcome.depots_blocked.len())
            };
            note(
                quiet,
                &format!("app {}: would fetch {wanted}{blocked}", outcome.appid),
            );
            continue;
        }
        if outcome.ok {
            note(
                quiet,
                &format!(
                    "app {}: {} files, {} in {}",
                    outcome.appid,
                    outcome.files,
                    fetch_rs::port::human(outcome.bytes_on_disk).unwrap_or_default(),
                    outcome.dest
                ),
            );
        } else if !outcome.error.is_empty() {
            warn(&format!("app {}: {}", outcome.appid, outcome.error));
        } else {
            warn(&format!("app {}: nothing was fetched", outcome.appid));
        }
    }
    ExitCode::from(code as u8)
}

fn run_auto(a: CommonArgs) -> ExitCode {
    let quiet = a.quiet;
    banner(quiet);
    if let Some(code) = check_cellid(&a.cellid) {
        return code;
    }
    let appids = appids_from(&a.positional, quiet);
    if appids.is_empty() {
        error(
            "no app given. `zaku auto 658620`, or `zaku auto \"Hollow Knight\"`, or a file of them, or `-` to read stdin.",
        );
        return ExitCode::from(1);
    }
    if appids.len() > 1 && !a.game_fixes && !a.api_emulator {
        note(
            quiet,
            &format!(
                "{} apps; nothing will be patched unless --api-emulator is given",
                appids.len()
            ),
        );
    }
    let out_path = if a.out.trim().is_empty() {
        default_root()
    } else {
        expand_user(&a.out)
    };
    if let Some(code) = guard_out(&out_path, a.allow) {
        return code;
    }
    let options = options_from(&a);
    let want_json = a.want_json;
    let mut host = Host::new().with_cli(quiet, "", "", &a.username, &a.password);
    fetch_rs::port::set_quiet(quiet);
    let mut emit = |payload: Value| {
        if want_json {
            emit_json(&payload);
        }
    };
    let mut emit_opt: Option<&mut dyn FnMut(Value)> = Some(&mut emit);
    let (outcomes, code) = fetch_rs::port::run(&appids, &options, &mut host, &mut emit_opt, None);
    if code != 0 {
        return ExitCode::from(code as u8);
    }
    let root = Path::new(&norm_path(&out_path)).to_path_buf();
    let dry = a.dry_run;
    let mut failed = 0;
    for outcome in &outcomes {
        if outcome.dest.is_empty() || !outcome.ok {
            let why = if !outcome.error.is_empty() {
                outcome.error.clone()
            } else {
                "nothing was fetched".to_string()
            };
            warn(&format!("app {}: {why}; it is not patched", outcome.appid));
            failed += 1;
            continue;
        }
        rule(
            quiet,
            &format!(
                "app {} {} in {}",
                outcome.appid,
                py_repr(&outcome.name),
                outcome.dest
            ),
        );
        if a.api_emulator || a.steamless {
            let mut parts: Vec<&str> = Vec::new();
            if a.api_emulator {
                parts.push("the API emulator");
            }
            if a.steamless {
                parts.push("SteamStub unpacking");
            }
            if dry {
                rule(
                    quiet,
                    &format!("would patch {}: {}", outcome.dest, parts.join(", ")),
                );
            } else {
                let mut argv: Vec<String> = vec![
                    "fix".to_string(),
                    outcome.dest.clone(),
                    "--appid".to_string(),
                    outcome.appid.to_string(),
                ];
                if a.api_emulator {
                    argv.push("--api-emulator".to_string());
                }
                if a.steamless {
                    argv.push("--steamless".to_string());
                }
                if auto_step(&argv, "patching", quiet) != 0 {
                    failed += 1;
                    continue;
                }
            }
        }
        if !a.game_fixes {
            continue;
        }
        let session = match fixauth_rs::port::load(Value::Null) {
            Ok(marker) => marker,
            Err(_) => Value::Null,
        };
        let token = session
            .get("attrs")
            .and_then(|a| a.get("value"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if token.is_empty() {
            note(
                quiet,
                "no Ryuu credential is stored, so this title's own fix was not looked up. The game is downloaded and patched.",
            );
            continue;
        }
        let game = match ryuufixes_rs::port::for_appid(&outcome.appid.to_string(), &token) {
            Ok(game) => game,
            Err(err) => {
                let detail = err.strip_prefix("ryuufixes.Unreachable: ").unwrap_or(&err);
                warn(&format!(
                    "app {}: Ryuu could not be asked ({detail}); the game is downloaded and patched",
                    outcome.appid
                ));
                continue;
            }
        };
        let fixes = ryuufixes_rs::port::game_fixes(&game);
        let usable: Vec<&Value> = fixes
            .iter()
            .filter(|fix| ryuufixes_rs::port::applicable(fix))
            .collect();
        if usable.is_empty() {
            let name = ryuufixes_rs::port::game_attrs(&game)
                .and_then(|a| a.get("name"))
                .and_then(Value::as_str)
                .unwrap_or("");
            note(
                quiet,
                &format!(
                    "app {}: {name}: Ryuu has no fix for this game, or not one this tool can apply",
                    outcome.appid
                ),
            );
            continue;
        }
        let filename = usable[0]
            .get("attrs")
            .and_then(|a| a.get("filename"))
            .and_then(Value::as_str)
            .or_else(|| usable[0].get("filename").and_then(Value::as_str))
            .unwrap_or("")
            .to_string();
        let archive = root.join("fixes").join(&filename);
        let archive_text = archive.to_string_lossy().into_owned();
        if dry {
            rule(
                quiet,
                &format!("would fetch {filename} and apply it to {}", outcome.dest),
            );
            continue;
        }
        let _downloaded = match ryuufixes_rs::port::fetch(
            usable[0],
            &archive_text,
            &token,
            false,
            "",
            false,
        ) {
            Ok(path) => path,
            Err(err) => {
                let detail = err.strip_prefix("ryuufixes.Unreachable: ").unwrap_or(&err);
                warn(&format!(
                    "app {}: the fix could not be fetched ({detail}); the game is downloaded and patched",
                    outcome.appid
                ));
                continue;
            }
        };
        let argv = vec![
            "fixapply".to_string(),
            outcome.dest.clone(),
            "--from".to_string(),
            archive_text,
            "--appid".to_string(),
            outcome.appid.to_string(),
        ];
        if auto_step(&argv, "applying the title's fix", quiet) != 0 {
            failed += 1;
        }
    }
    if failed > 0 {
        ExitCode::from(2)
    } else {
        ExitCode::SUCCESS
    }
}

/// `_auto_step`: announce a step and run the sub-command in a child process.
fn auto_step(argv: &[String], what: &str, quiet: bool) -> i32 {
    rule(quiet, what);
    let exe = match std::env::current_exe() {
        Ok(path) => path,
        Err(_) => return 1,
    };
    let status = super::common::no_window(std::process::Command::new(exe))
        .args(argv)
        .env("ZAKU_INTERNAL_BANNER_DONE", "1")
        .status();
    let code = match status {
        Ok(status) => status.code().unwrap_or(1),
        Err(_) => 1,
    };
    if code != 0 {
        error(&format!(
            "{what} failed (exit {code}); nothing after it was run"
        ));
    }
    code
}

fn run_getraw(a: CommonArgs) -> ExitCode {
    let quiet = a.quiet;
    banner(quiet);
    if let Some(code) = check_cellid(&a.cellid) {
        return code;
    }
    if a.app_id <= 0 {
        error(
            "--app-id is required; a depot id does not imply its app. `zaku getraw --app-id 4783782 --depot 4783782:2652132447606849432`",
        );
        return ExitCode::from(1);
    }
    let has_pairs = !a.depot_values.is_empty() || !a.depot_file.is_empty();
    if !has_pairs {
        error(
            "no depot:manifest pairs given; `--depot 4783782:2652132447606849432` (repeatable, or one `depot:manifest` per line in a file with --depot-file)",
        );
        return ExitCode::from(1);
    }
    let out_path = if a.out.trim().is_empty() {
        default_root()
    } else {
        expand_user(&a.out)
    };
    if let Some(code) = guard_out(&out_path, a.allow) {
        return code;
    }
    let mut text = a.depot_values.join("\n");
    if !a.depot_file.is_empty() {
        let path = expand_user(&a.depot_file);
        match std::fs::read_to_string(&path) {
            Ok(extra) => {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&extra);
            }
            Err(err) => {
                let detail = if err.kind() == std::io::ErrorKind::NotFound {
                    format!("[Errno 2] No such file or directory: '{path}'")
                } else {
                    err.to_string()
                };
                error(&format!(
                    "cannot read --depot-file {}: {detail}",
                    a.depot_file
                ));
                return ExitCode::from(1);
            }
        }
    }
    let pairs_values = match fetch_rs::port::parse_raw_depots(text) {
        Ok(pairs) => pairs,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    let mut pairs: Vec<(i64, i64)> = Vec::new();
    let mut display: Vec<String> = Vec::new();
    for pair in &pairs_values {
        let Some(items) = pair.get("$tuple").and_then(Value::as_array) else {
            error("depot pair could not be read");
            return ExitCode::from(1);
        };
        if items.len() != 2 {
            error("depot pair could not be read");
            return ExitCode::from(1);
        }
        let (Some(d), Some(m)) = (pair_number(&items[0]), pair_number(&items[1])) else {
            error("depot pair could not be read");
            return ExitCode::from(1);
        };
        display.push(format!("{d}:{m}"));
        pairs.push((d, m));
    }
    let options = options_from(&a);
    fetch_rs::port::set_quiet(quiet);
    if options.dry_run {
        note(
            quiet,
            &format!(
                "would fetch {} depot(s) for app {}: {}",
                pairs.len(),
                a.app_id,
                display.join(", ")
            ),
        );
    }
    let want_json = a.want_json;
    let mut host = Host::new().with_cli(quiet, "", "", &a.username, &a.password);
    let mut emit = |payload: Value| {
        if want_json {
            emit_json(&payload);
        }
    };
    let mut emit_opt: Option<&mut dyn FnMut(Value)> = Some(&mut emit);
    let outcome =
        fetch_rs::port::run_raw(a.app_id, &pairs, &options, &mut host, &mut emit_opt, None);
    if want_json {
        emit_json(&outcome.to_dict());
        return if outcome.ok {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(2)
        };
    }
    if outcome.cancelled {
        warn("stopped");
        return ExitCode::from(130);
    }
    if options.dry_run {
        return ExitCode::SUCCESS;
    }
    if outcome.ok {
        note(
            quiet,
            &format!(
                "app {}: {} files, {} in {}",
                a.app_id,
                outcome.files,
                fetch_rs::port::human(outcome.bytes_on_disk).unwrap_or_default(),
                outcome.dest
            ),
        );
        return ExitCode::SUCCESS;
    }
    for failure in &outcome.depots_failed {
        let refused = failure.get("refused").and_then(Value::as_str).unwrap_or("");
        let why = failure.get("why").and_then(Value::as_str).unwrap_or("");
        let reason = if !refused.is_empty() {
            refused
        } else if !why.is_empty() {
            why
        } else {
            "failed"
        };
        let depot = failure.get("depot").and_then(Value::as_i64).unwrap_or(0);
        let manifest = failure.get("manifest").and_then(Value::as_i64).unwrap_or(0);
        warn(&format!("depot {depot} (manifest {manifest}): {reason}"));
    }
    if outcome.depots_failed.is_empty() {
        warn(&format!("app {}: nothing was fetched", a.app_id));
    }
    ExitCode::from(2)
}

pub fn run(command: &str, matches: &ArgMatches) -> ExitCode {
    let (extra_value, extra_bool): (&[&str], &[&str]) = match command {
        "auto" => (&AUTO_VALUE, &AUTO_BOOL),
        "getraw" => (&RAW_VALUE, &RAW_BOOL),
        _ => (&[], &[]),
    };
    let a = match parse_common(command, matches, extra_value, extra_bool) {
        Parsed::Args(a) => *a,
        Parsed::Exit(code) => return code,
    };
    match command {
        "get" => run_get(a),
        "auto" => run_auto(a),
        "getraw" => run_getraw(a),
        _ => ExitCode::from(2),
    }
}

#[allow(dead_code)]
fn wired() {
    let _ = (env_str, json!(null));
}
