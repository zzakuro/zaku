//! Glue for `zaku fix`: act on what `zaku scan` detected, or undo it.

use std::ffi::OsString;
use std::path::Path;
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::{Map, Number, Value, json};

use super::common::{
    banner, env_str, err_line, error, expand_user, note, out_line, out_text, py_json, rule, warn,
};

/// Print one subcommand's `--help` text, as argparse does.
pub(crate) fn show_help(command: &str) -> ExitCode {
    match crate::help_text::subcommand(command) {
        Some(text) => {
            out_text(&text);
            ExitCode::SUCCESS
        }
        None => {
            error(&format!("unknown command: {command}"));
            ExitCode::from(2)
        }
    }
}

/// argparse's usage error: the usage block, then `<prog>: error: <message>`.
pub(crate) fn usage_error(command: &str, prog: &str, message: &str) -> ExitCode {
    let text = crate::help_text::subcommand(command).unwrap_or_default();
    let usage = text.split("\n\n").next().unwrap_or("").to_string();
    err_line(&usage);
    err_line(&format!("{prog}: error: {message}"));
    ExitCode::from(2)
}

/// The root parser's `unrecognized arguments` error.
pub(crate) fn unrecognized(message: &str) -> ExitCode {
    let usage = crate::help_text::TOP
        .split("\n\n")
        .next()
        .unwrap_or("")
        .to_string();
    err_line(&usage);
    err_line(&format!("zaku: error: unrecognized arguments: {message}"));
    ExitCode::from(2)
}

pub(crate) fn parse_int_arg(
    command: &str,
    prog: &str,
    flag: &str,
    raw: &str,
) -> Result<i64, ExitCode> {
    raw.trim().parse::<i64>().map_err(|_| {
        usage_error(
            command,
            prog,
            &format!("argument {flag}: invalid int value: '{raw}'"),
        )
    })
}

/// `str(Path(raw))` for the paths this command prints.
pub(crate) fn path_display(raw: &str) -> String {
    let expanded = expand_user(raw);
    super::common::norm_path(&expanded)
}

/// `guard_destination(..., what="fix")`: refuse a directory inside a Steam library.
pub(crate) fn guard_fix_destination(raw: &str, allow: bool) -> Result<(), String> {
    if allow {
        return Ok(());
    }
    let expanded = expand_user(raw);
    let dest = path_display(&expanded);
    let path = Path::new(&expanded);
    let mut current: Option<&Path> = Some(path);
    while let Some(candidate) = current {
        if !candidate.as_os_str().is_empty() && candidate.join("steamapps").is_dir() {
            let shown = path_display(&candidate.to_string_lossy());
            return Err(format!(
                "{dest} is inside the Steam library at {shown}, so that is an install Steam manages rather than a folder this tool put there. `zaku fix` edits the game it is pointed at, and that is not a copy: Steam can reinstall over it, verify reports it as modified, and nothing here will undo what Steam does next. Copy the game folder somewhere outside the library and patch the copy -- a download is the usual way. If you know this library is not managed by Steam and you want the game patched in place anyway, pass --allow-in-steam-library."
            ));
        }
        current = candidate.parent();
    }
    Ok(())
}

/// `_game_dirs`: explicit arguments, a list file, and a library walk, resolved
/// through `gamedirs.resolve` rules (skip non-directories, duplicates, nesting).
pub(crate) fn collect_game_dirs(
    games: Vec<String>,
    list: Option<String>,
    all_under: Option<String>,
    quiet: bool,
    restore: bool,
) -> Result<Vec<String>, ExitCode> {
    let mut candidates: Vec<(String, String)> = Vec::new();
    for raw in games {
        candidates.push((path_display(&raw), "command line".to_string()));
    }
    if let Some(list) = list.filter(|value| !value.is_empty()) {
        candidates.extend(super::prep::read_list(&list)?);
    }
    if let Some(root) = all_under.filter(|value| !value.is_empty()) {
        candidates.extend(super::prep::dirs_under(&root)?);
    }
    if candidates.is_empty() {
        error(
            "no game directory given: pass one as an argument, or --list FILE, or --all-under DIR",
        );
        return Err(ExitCode::from(1));
    }

    let mut kept: Vec<(String, String)> = Vec::new();
    let mut keys: Vec<String> = Vec::new();
    let mut notes_list: Vec<String> = Vec::new();
    for (path, origin) in &candidates {
        let listed = super::prep::listed_text(path, origin);
        if !Path::new(path).is_dir() {
            let text = format!("{listed}: not a directory, skipped");
            note(quiet, &format!("  {text}"));
            notes_list.push(text);
            continue;
        }
        let key = super::prep::resolved_key(path);
        if keys.contains(&key) {
            let text = format!(
                "{listed}: the same directory is already in the list, skipped (two jobs writing one directory corrupts it)"
            );
            note(quiet, &format!("  {text}"));
            notes_list.push(text);
            continue;
        }
        kept.push((path.clone(), origin.clone()));
        keys.push(key);
    }

    let mut final_dirs: Vec<String> = Vec::new();
    let mut final_keys: Vec<String> = Vec::new();
    let sep = if cfg!(windows) { "\\" } else { "/" };
    for (i, (path, _)) in kept.iter().enumerate() {
        let key = &keys[i];
        let inside = final_keys
            .iter()
            .find(|other| {
                let trimmed = other.trim_end_matches(['\\', '/']);
                key.starts_with(&format!("{trimmed}{sep}"))
            })
            .cloned();
        if let Some(other) = inside {
            let parent = final_dirs
                .get(final_keys.iter().position(|k| *k == other).unwrap_or(0))
                .cloned()
                .unwrap_or_default();
            let text = format!(
                "{path}: inside {parent}, which is already in the list, skipped (both would write the same files)"
            );
            note(quiet, &format!("  {text}"));
            notes_list.push(text);
            continue;
        }
        final_dirs.push(path.clone());
        final_keys.push(key.clone());
    }

    if final_dirs.is_empty() {
        let message = format!(
            "none of the given paths is a directory:\n  {}",
            notes_list.join("\n  ")
        );
        error(message.trim());
        return Err(ExitCode::from(1));
    }
    if final_dirs.len() > 1 && restore {
        warn(
            "restoring several directories at once: each is undone from its own journal, and only what those journals record will be touched",
        );
    }
    Ok(final_dirs)
}

fn plain(value: &Value) -> Value {
    match value {
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get("$float")
                && let Ok(number) = text.parse::<f64>()
            {
                return Value::Number(Number::from_f64(number).unwrap_or_else(|| Number::from(0)));
            }
            Value::Object(map.clone())
        }
        other => other.clone(),
    }
}

fn marker_attrs<'a>(item: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let map = item.as_object()?;
    if map.get("$object").and_then(Value::as_str) != Some(class) {
        return None;
    }
    map.get("attrs")?.as_object()
}

fn outcome_dict(item: &Value) -> Option<Value> {
    let attrs = marker_attrs(item, "Outcome")?;
    let mut out = Map::new();
    for key in [
        "game",
        "state",
        "ok",
        "detected",
        "unpacked",
        "emulated",
        "journal",
        "appid",
        "journal_state",
        "journal_note",
        "seconds",
        "unverified",
        "notes",
        "foreign",
        "detail",
        "reason",
        "log",
    ] {
        out.insert(
            key.to_string(),
            attrs.get(key).map(plain).unwrap_or(Value::Null),
        );
    }
    Some(Value::Object(out))
}

fn text_attr(attrs: &Map<String, Value>, key: &str) -> String {
    attrs
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut quiet = false;
    let mut as_json = false;
    let mut restore = false;
    let mut dry_run = false;
    let mut force = false;
    let mut force_interfaces = false;
    let mut no_emulator = false;
    let mut no_steamless = false;
    let mut allow_in_library = false;
    let mut drm = String::from("steamless");
    let mut gbe_dir = String::new();
    let mut engine_dir = String::new();
    let mut appid: i64 = 0;
    let mut zakuro_dir = String::new();
    let mut max_running: i64 = 0;
    let mut list: Option<String> = None;
    let mut all_under: Option<String> = None;
    let mut games: Vec<String> = Vec::new();
    let mut help = matches.get_count("help") > 0;
    let mut unknown: Vec<String> = Vec::new();

    let value_flags = [
        "--list",
        "--all-under",
        "--max-running",
        "--drm",
        "--gbe-dir",
        "--engine-dir",
        "--appid",
        "--zakuro-dir",
    ];
    let bool_flags = [
        "--no-emulator",
        "--no-api-emulator",
        "--no-steamless",
        "--force-interfaces",
        "--api-emulator",
        "--steamless",
        "--restore",
        "--dry-run",
        "--allow-in-steam-library",
        "--force",
        "--quiet",
        "--json",
    ];

    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            help = true;
            continue;
        }
        if bool_flags.contains(&text.as_str()) {
            match text.as_str() {
                "--no-emulator" | "--no-api-emulator" => no_emulator = true,
                "--no-steamless" => no_steamless = true,
                "--force-interfaces" => force_interfaces = true,
                "--restore" => restore = true,
                "--dry-run" => dry_run = true,
                "--allow-in-steam-library" => allow_in_library = true,
                "--force" => force = true,
                "--quiet" => quiet = true,
                "--json" => as_json = true,
                _ => {}
            }
            continue;
        }
        let mut name = text.as_str();
        let mut inline: Option<String> = None;
        if text.starts_with("--")
            && let Some((flag, rest)) = text.split_once('=')
        {
            name = flag;
            inline = Some(rest.to_string());
        }
        if value_flags.contains(&name) {
            let value = match inline {
                Some(value) => value,
                None => match iter.next() {
                    Some(value) => value.to_string_lossy().to_string(),
                    None => {
                        return usage_error(
                            "fix",
                            "zaku fix",
                            &format!("argument {name}: expected one argument"),
                        );
                    }
                },
            };
            match name {
                "--list" => list = Some(value),
                "--all-under" => all_under = Some(value),
                "--max-running" => match parse_int_arg("fix", "zaku fix", name, &value) {
                    Ok(parsed) => max_running = parsed,
                    Err(code) => return code,
                },
                "--drm" => {
                    if !matches!(value.as_str(), "steamless" | "steamstub") {
                        return usage_error(
                            "fix",
                            "zaku fix",
                            &format!(
                                "argument --drm: invalid choice: '{value}' (choose from 'steamless', 'steamstub')"
                            ),
                        );
                    }
                    drm = value;
                }
                "--gbe-dir" => gbe_dir = value,
                "--engine-dir" => engine_dir = value,
                "--appid" => match parse_int_arg("fix", "zaku fix", name, &value) {
                    Ok(parsed) => appid = parsed,
                    Err(code) => return code,
                },
                "--zakuro-dir" => zakuro_dir = value,
                _ => {}
            }
            continue;
        }
        if text.starts_with('-') {
            unknown.push(text);
        } else {
            games.push(text);
        }
    }

    if help {
        return show_help("fix");
    }
    if !unknown.is_empty() {
        return unrecognized(&unknown.join(" "));
    }

    banner(quiet);

    let directories = match collect_game_dirs(games, list, all_under, quiet, restore) {
        Ok(dirs) => dirs,
        Err(code) => return code,
    };

    for one in &directories {
        if let Err(message) = guard_fix_destination(one, allow_in_library) {
            if as_json {
                let doc = json!({
                    "error": "refused",
                    "code": "steam_library_fix",
                    "what": "fix",
                    "dest": path_display(one),
                    "library": "",
                    "message": message,
                });
                let mut text = String::new();
                py_json(&doc, 2, 0, &mut text);
                out_text(&text);
            }
            error(&message);
            return ExitCode::from(1);
        }
    }

    rule(quiet, "fixing");

    let zakuro_dir = if zakuro_dir.is_empty() {
        env_str("ZAKURO_DIR")
    } else {
        zakuro_dir
    };
    let mut attrs = Map::new();
    attrs.insert("api_emulator".into(), json!(!no_emulator));
    attrs.insert("steamless".into(), json!(!no_steamless));
    attrs.insert("drm".into(), json!(drm));
    attrs.insert("restore".into(), json!(restore));
    attrs.insert("dry_run".into(), json!(dry_run));
    attrs.insert("gbe_dir".into(), json!(gbe_dir));
    attrs.insert("engine_dir".into(), json!(engine_dir));
    attrs.insert("zakuro_dir".into(), json!(zakuro_dir));
    attrs.insert("force".into(), json!(force));
    attrs.insert("appid".into(), json!(appid));
    attrs.insert("force_interfaces".into(), json!(force_interfaces));
    let options = json!({"$object": "Options", "attrs": Value::Object(attrs)});

    let dir_values: Vec<Value> = directories
        .iter()
        .map(|d| Value::String(d.clone()))
        .collect();
    let outcomes = match fix_rs::port::many(dir_values, Some(options), None, max_running, None) {
        Ok(Value::Array(items)) => items,
        Ok(other) => vec![other],
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };

    if as_json {
        let mut rows = Vec::with_capacity(outcomes.len());
        for item in &outcomes {
            match outcome_dict(item) {
                Some(row) => rows.push(row),
                None => return ExitCode::from(1),
            }
        }
        let mut text = String::new();
        py_json(&Value::Array(rows), 1, 0, &mut text);
        out_text(&text);
    } else if quiet {
        for item in &outcomes {
            if let Some(attrs) = marker_attrs(item, "Outcome") {
                let detail = text_attr(attrs, "detail");
                let reason = text_attr(attrs, "reason");
                let line = if !detail.is_empty() { detail } else { reason };
                if !line.is_empty() {
                    out_line(&line);
                } else {
                    out_line("");
                }
            }
        }
    } else {
        for item in &outcomes {
            if let Some(attrs) = marker_attrs(item, "Outcome")
                && let Some(lines) = attrs.get("log").and_then(Value::as_array)
            {
                for line in lines.iter().filter_map(Value::as_str) {
                    note(false, line);
                }
            }
        }
        note(false, "");
        for item in &outcomes {
            let Some(attrs) = marker_attrs(item, "Outcome") else {
                continue;
            };
            let label = if outcomes.len() > 1 {
                text_attr(attrs, "game")
            } else {
                String::new()
            };
            let appid = attrs.get("appid").and_then(Value::as_i64).unwrap_or(0);
            if appid != 0 {
                let prefix = if label.is_empty() {
                    String::new()
                } else {
                    format!("{label}  ")
                };
                note(false, &format!("{prefix}appid {appid}"));
            }
            let ok = attrs.get("ok").and_then(Value::as_bool).unwrap_or(false);
            let reason = text_attr(attrs, "reason");
            if !ok && !reason.is_empty() {
                warn(&reason);
            }
        }
        if let Some(first) = outcomes.first().and_then(|v| marker_attrs(v, "Outcome")) {
            let state = text_attr(first, "state");
            let emulated = first
                .get("emulated")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
            let unpacked = first
                .get("unpacked")
                .and_then(Value::as_array)
                .is_some_and(|a| !a.is_empty());
            if state == "patched" && (emulated || unpacked) {
                note(
                    false,
                    "Launch it. `zaku fix <dir> --restore` undoes everything above.",
                );
            }
        }
    }

    match fix_rs::port::summarise(Value::Array(outcomes)) {
        Ok(code) => ExitCode::from((code & 0xff) as u8),
        Err(message) => {
            error(&message);
            ExitCode::from(1)
        }
    }
}
