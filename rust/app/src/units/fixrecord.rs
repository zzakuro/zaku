//! Glue from the front door to `gamefixes-rs`, `ryuufixes-rs`, `linkfixes-rs` and
//! `fixrecord-rs`: every `zaku fixes` shape, including `--applied`.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Component, Path};
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use clap::ArgMatches;
use serde_json::{Map, Value, json};

use super::common::{env_str, py_json, py_repr};
use super::fix::{show_help, unrecognized, usage_error};

const LINE_END: &str = if cfg!(windows) { "\r\n" } else { "\n" };
const STATE_APPLIED: &str = "applied";
const STATE_DRIFTED: &str = "drifted";
const ENV_TOKEN: &str = "ZY_FIXES_TOKEN";
const RYUU_KEY_ENV: &str = "ZY_RYUU_KEY";
const KEY_HEADER: &str = "X-Auth-Key";
const RYUU_BASE: &str = "https://generator.ryuu.lol";
const DAILY_LIMIT: i64 = 25;
const SLOT_MANIFEST: &str = "manifest";
const SLOT_FIX: &str = "fix";
const SLOTS: [&str; 2] = [SLOT_MANIFEST, SLOT_FIX];

fn err_line(text: &str) {
    let mut out = std::io::stderr().lock();
    let body = text.replace("\r\n", "\n").replace('\n', LINE_END);
    let _ = out.write_all(body.as_bytes());
    let _ = out.write_all(LINE_END.as_bytes());
    let _ = out.flush();
}

fn note(quiet: bool, text: &str) {
    if !quiet {
        err_line(&format!("  .. {text}"));
    }
}

fn warn(text: &str) {
    err_line(&format!("  !! {text}"));
}

fn error(text: &str) {
    err_line(&format!("  XX {text}"));
}

fn rule(quiet: bool, title: &str) {
    if !quiet {
        let dashes = 58usize.saturating_sub(title.chars().count());
        err_line(&format!("  .. -- {title} {}", "-".repeat(dashes)));
    }
}

fn step(quiet: bool, text: &str) {
    rule(quiet, text);
}

fn out_text(text: &str) {
    let mut out = std::io::stdout().lock();
    let body = if cfg!(windows) {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    };
    let _ = out.write_all(body.as_bytes());
    if !body.ends_with(LINE_END) {
        let _ = out.write_all(LINE_END.as_bytes());
    }
    let _ = out.flush();
}

fn print_json(value: &Value, indent: usize) {
    let mut text = String::new();
    py_json(value, indent, 0, &mut text);
    out_text(&text);
}

/// `str(pathlib.Path(raw))`: empty is `.`, trailing separators go, components
/// join with the host separator.
fn path_display(raw: &str) -> String {
    let mut out = String::new();
    for part in Path::new(raw).components() {
        match part {
            Component::Prefix(prefix) => {
                out.push_str(&prefix.as_os_str().to_string_lossy());
            }
            Component::RootDir => out.push(std::path::MAIN_SEPARATOR),
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.is_empty() && !out.ends_with(std::path::MAIN_SEPARATOR) {
                    out.push(std::path::MAIN_SEPARATOR);
                }
                out.push_str("..");
            }
            Component::Normal(name) => {
                if !out.is_empty() && !out.ends_with(std::path::MAIN_SEPARATOR) {
                    out.push(std::path::MAIN_SEPARATOR);
                }
                out.push_str(&name.to_string_lossy());
            }
        }
    }
    if out.is_empty() { ".".to_string() } else { out }
}

fn expand_user(raw: &str) -> String {
    if raw == "~" {
        return super::common::home_dir().unwrap_or_else(|| raw.to_string());
    }
    if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\"))
        && let Some(home) = super::common::home_dir()
    {
        return format!("{home}/{rest}");
    }
    raw.to_string()
}

/// The marker attributes of a `$object`/`attrs` value.
fn marker_attrs<'a>(item: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let map = item.as_object()?;
    if map.get("$object").and_then(Value::as_str) != Some(class) {
        return None;
    }
    match map.get("attrs") {
        Some(Value::Object(attrs)) => Some(attrs),
        _ => None,
    }
}

/// `Applied.to_dict()` from the port's `Applied` marker.
fn applied_dict(item: &Value) -> Option<Value> {
    let attrs = marker_attrs(item, "Applied")?;
    let record = attrs.get("record")?;
    let rec = marker_attrs(record, "Record")?;
    let files_len = rec
        .get("files")
        .and_then(Value::as_array)
        .map(|files| files.len())
        .unwrap_or(0);
    let fix_id = rec.get("fix_id").cloned().unwrap_or(Value::Null);
    let title = rec.get("title").cloned().unwrap_or(Value::Null);
    let appid = rec.get("appid").cloned().unwrap_or(Value::Null);
    let applied_at = rec.get("applied_at").cloned().unwrap_or(Value::Null);
    let state = attrs.get("state").cloned().unwrap_or(Value::Null);
    let present = attrs.get("present").cloned().unwrap_or(Value::Null);
    let drifted = attrs.get("drifted").cloned().unwrap_or(Value::Null);
    let missing = attrs.get("missing").cloned().unwrap_or(Value::Null);

    let mut manifests: Vec<i64> = rec
        .get("manifests")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|v| {
                    v.as_i64()
                        .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
                        .unwrap_or(0)
                })
                .collect()
        })
        .unwrap_or_default();
    manifests.sort_unstable();
    manifests.dedup();

    let mut out = Map::new();
    out.insert("fix_id".to_string(), fix_id);
    out.insert("title".to_string(), title);
    out.insert("appid".to_string(), appid);
    out.insert("applied_at".to_string(), applied_at);
    out.insert("state".to_string(), state);
    out.insert("files".to_string(), Value::from(files_len));
    out.insert("present".to_string(), present);
    out.insert("drifted".to_string(), drifted);
    out.insert("missing".to_string(), missing);
    out.insert(
        "manifests".to_string(),
        Value::Array(manifests.into_iter().map(Value::from).collect()),
    );
    Some(Value::Object(out))
}

fn plain_message(message: &str) -> String {
    for prefix in [
        "gamefixes.Unreachable: ",
        "ryuufixes.Unreachable: ",
        "ryuufixes.Unauthenticated: ",
        "linkfixes.Unreachable: ",
        "linkfixes.NotFetchable: ",
    ] {
        if let Some(rest) = message.strip_prefix(prefix) {
            return rest.to_string();
        }
    }
    message.to_string()
}

fn print_error(message: &str, want_json: bool, code: u8) -> ExitCode {
    let text = plain_message(message);
    if want_json {
        print_json(&json!({"ok": false, "error": text}), 1);
    } else {
        err_line(&text);
    }
    ExitCode::from(code)
}

fn report_system_exit(message: &str) -> ExitCode {
    error(message);
    ExitCode::from(1)
}

fn auth_dir() -> Value {
    Value::String(String::new())
}

fn ryuu_session() -> String {
    match fixauth_rs::port::load(auth_dir()) {
        Ok(value) => value
            .get("attrs")
            .and_then(|attrs| attrs.get("value"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .trim()
            .to_string(),
        Err(_) => String::new(),
    }
}

fn ryuu_key(flag: &str) -> String {
    let flag_trimmed = flag.trim();
    if !flag_trimmed.is_empty() {
        return flag_trimmed.to_string();
    }
    let from_env = env_str(RYUU_KEY_ENV).trim().to_string();
    if !from_env.is_empty() {
        return from_env;
    }
    fixauth_rs::port::load_ryuu_key(auth_dir())
        .unwrap_or_default()
        .trim()
        .to_string()
}

fn number_value(value: Option<&Value>) -> f64 {
    match value {
        Some(Value::Number(number)) => number.as_f64().unwrap_or(0.0),
        Some(Value::Object(map)) => {
            if let Some(Value::String(text)) = map.get("$float") {
                return text.parse().unwrap_or(0.0);
            }
            if let Some(Value::String(text)) = map.get("$int") {
                return text.parse().unwrap_or(0.0);
            }
            0.0
        }
        Some(Value::String(text)) => text.parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs_f64())
        .unwrap_or(0.0)
}

pub(super) fn lua_token() -> String {
    let from_env = env_str(ENV_TOKEN).trim().to_string();
    if !from_env.is_empty() {
        return from_env;
    }
    let pasted = fixauth_rs::port::load_lua_token(auth_dir())
        .unwrap_or_default()
        .trim()
        .to_string();
    if !pasted.is_empty() {
        return pasted;
    }
    let session = match fixauth_rs::port::load_lua(auth_dir()) {
        Ok(value) => value,
        Err(_) => return String::new(),
    };
    let attrs = session
        .get("attrs")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default();
    let access = attrs
        .get("access")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if access.is_empty() {
        return String::new();
    }
    let expires_at = number_value(attrs.get("expires_at"));
    let margin = 120.0;
    if now_secs() < expires_at - margin {
        return access;
    }
    let refresh = attrs
        .get("refresh")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_string();
    if refresh.is_empty() {
        warn(
            "the stored lua.tools session has no refresh token, and it has expired. Browsing still works; downloading a fix needs a new one -- run `zaku auth luatools --code` again.",
        );
        return String::new();
    }
    match luatoolsauth_rs::port::refresh(session) {
        Ok(renewed) => {
            let _ = fixauth_rs::port::store_lua(renewed.clone(), auth_dir());
            renewed
                .get("attrs")
                .and_then(|a| a.get("access"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        }
        Err(message) => {
            warn(&format!(
                "the stored lua.tools session could not be renewed ({message}). Browsing still works; downloading a fix needs a new one -- run `zaku auth luatools --code` again."
            ));
            String::new()
        }
    }
}

fn default_root() -> String {
    match super::common::home_dir() {
        Some(home) => super::common::join_path(&home, "zakuro-depots"),
        None => "zakuro-depots".to_string(),
    }
}

fn display_path(path: &str) -> String {
    path_display(&expand_user(path))
}

fn current_dir_display() -> String {
    std::env::current_dir()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|_| ".".to_string())
}

fn joined(base: &str, name: &str) -> String {
    path_display(&Path::new(base).join(name).to_string_lossy())
}

fn run_subcommand(argv: &[String]) -> Option<ExitCode> {
    let cli_args: Vec<OsString> = std::iter::once("zaku".to_string())
        .chain(argv.iter().cloned())
        .map(OsString::from)
        .collect();
    let matches = crate::cli::command().try_get_matches_from(&cli_args).ok()?;
    let (command, sub) = matches.subcommand()?;
    match command {
        "fixapply" => Some(super::fixapply::run(command, sub)),
        "luatools" => Some(super::luatools::run(command, sub)),
        _ => None,
    }
}

fn tag_name_of(tag: &Value) -> String {
    tag.get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn game_tag_names(game: &Value) -> String {
    game.get("tags")
        .and_then(Value::as_array)
        .map(|tags| tags.iter().map(tag_name_of).collect::<Vec<_>>().join(", "))
        .unwrap_or_default()
}

fn str_of(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn named_steam_root(steam_root: &str) -> Option<String> {
    let named = if !steam_root.trim().is_empty() {
        steam_root.trim().to_string()
    } else {
        env_str("ZY_STEAM_ROOT").trim().to_string()
    };
    if named.is_empty() {
        return None;
    }
    let root = expand_user(&named);
    let path = Path::new(&root);
    if path.join("steamapps").is_dir() || path.join("config").is_dir() {
        Some(root)
    } else {
        None
    }
}

fn display_int(value: &Value) -> String {
    match value {
        Value::Number(number) => number.to_string(),
        Value::Object(map) => {
            if let Some(Value::String(text)) = map.get("$int") {
                return text.clone();
            }
            if let Some(Value::String(text)) = map.get("$float") {
                return text.clone();
            }
            String::new()
        }
        Value::String(text) => text.clone(),
        _ => String::new(),
    }
}

fn say_local_pinning_lua(steam_root: &str, appid: i64) {
    let Some(root) = named_steam_root(steam_root) else {
        err_line(
            "  this fix ships a lua pinning the build it was made for; name your Steam install to see whether you have it:",
        );
        err_line("      ZY_STEAM_ROOT=C:\\Steam   (or --steam-root)");
        return;
    };
    let plan = match probe_rs::port::stplugin_plan(Value::String(root), appid) {
        Ok(plan) => plan,
        Err(message) => {
            err_line(&format!(
                "  this fix ships a lua pinning the build it was made for, and you do not have it: {message}"
            ));
            return;
        }
    };
    let found = plan.get("found").and_then(Value::as_bool).unwrap_or(false);
    if !found {
        let note_text = plan.get("note").and_then(Value::as_str).unwrap_or("");
        err_line(&format!(
            "  this fix ships a lua pinning the build it was made for, and you do not have it: {note_text}"
        ));
        err_line(&format!(
            "      fetching it needs a lua.tools token ({ENV_TOKEN}); without one, `zaku luatools` will fetch whatever manifest whatever lua you use pins --"
        ));
        err_line("      so use the fix's own lua, not a freshly generated download package.");
        return;
    }
    let path = plan.get("path").and_then(Value::as_str).unwrap_or("");
    err_line(&format!(
        "  this fix ships a lua pinning the build it was made for, and you have it: {path}"
    ));
    let mut pinned: Vec<(i64, String)> = Vec::new();
    if let Some(depots) = plan.get("depots").and_then(Value::as_object) {
        for (depot, manifest) in depots {
            pinned.push((depot.parse().unwrap_or(0), display_int(manifest)));
        }
    }
    pinned.sort_by_key(|(depot, _)| *depot);
    if !pinned.is_empty() {
        let text = pinned
            .iter()
            .map(|(depot, manifest)| format!("depot {depot} manifest {manifest}"))
            .collect::<Vec<_>>()
            .join(", ");
        err_line(&format!("      pins {text}"));
    }
    let note_text = plan.get("note").and_then(Value::as_str).unwrap_or("");
    if !note_text.is_empty() {
        err_line(&format!("      {note_text}"));
    }
    err_line(&format!(
        "      download that build with:  zaku luatools \"{path}\""
    ));
}

fn pick_fix(found: &[Value]) -> Value {
    for item in found {
        if gamefixes_rs::port::fix_has_slot(item, SLOT_FIX) {
            return item.clone();
        }
    }
    found
        .first()
        .cloned()
        .unwrap_or_else(|| Value::Object(Map::new()))
}

#[allow(clippy::too_many_arguments)]
fn fetch_one_fix(
    target: &Value,
    found: &[Value],
    out_dir: &str,
    slot: &str,
    for_lua: &str,
    from_zip: &str,
    steam_root: &str,
    os: &str,
    all_platforms: bool,
    login: bool,
    dry_run: bool,
    want_json: bool,
    quiet: bool,
) -> ExitCode {
    let resolved = gamefixes_rs::port::resolved_to_dict(target);
    let appid_text = str_of(&resolved, "appid");
    let appid: i64 = appid_text.parse().unwrap_or(0);
    if found.is_empty() {
        let name = str_of(&resolved, "name");
        let shown = if name.is_empty() {
            appid.to_string()
        } else {
            name
        };
        return report_system_exit(&format!("no fix is published for {shown}"));
    }
    let fix = pick_fix(found);
    let only = slot.trim().to_lowercase();
    if !only.is_empty() && !SLOTS.contains(&only.as_str()) {
        return report_system_exit(&format!(
            "--slot {} is not a slot. It is 'manifest' or 'fix'.",
            py_repr(&only)
        ));
    }
    if !only.is_empty() && !gamefixes_rs::port::fix_has_slot(&fix, &only) {
        let carried: Vec<&str> = SLOTS
            .iter()
            .filter(|s| gamefixes_rs::port::fix_has_slot(&fix, s))
            .copied()
            .collect();
        let listing = if carried.is_empty() {
            "neither slot".to_string()
        } else {
            carried.join(", ")
        };
        return report_system_exit(&format!(
            "this fix has no {only} slot. It carries {listing}."
        ));
    }
    let token = lua_token();
    let out = path_display(&expand_user(out_dir));
    let fix_id = gamefixes_rs::port::fix_str(&fix, "id");
    let fix_title = gamefixes_rs::port::fix_str(&fix, "title");

    if only == SLOT_MANIFEST {
        let named = match fixapply_rs::port::manifest_slot_name(fix.clone()) {
            Ok(name) => joined(&out, &name),
            Err(message) => return report_system_exit(&plain_message(&message)),
        };
        if dry_run {
            step(
                quiet,
                &format!(
                    "would fetch the lua pinning the build: {named} (1 of {DAILY_LIMIT} today)"
                ),
            );
            return ExitCode::SUCCESS;
        }
        if token.is_empty() {
            return report_system_exit(&format!(
                "the lua is fetched with a lua.tools token and none is set. Either set {ENV_TOKEN}, run `zaku auth luatools --token <TOKEN>`, or point at a lua you have with --for-lua."
            ));
        }
        step(quiet, "fetching the lua pinning the build");
        if let Err(message) = gamefixes_rs::port::download(&fix_id, SLOT_MANIFEST, &named, &token) {
            return report_system_exit(&plain_message(&message));
        }
        note(
            quiet,
            &format!("  it names the build: pass it on with --for-lua \"{named}\""),
        );
        return ExitCode::SUCCESS;
    }
    if only == SLOT_FIX {
        let given = from_zip.trim();
        let archive = if given.is_empty() {
            joined(&out, &gamefixes_rs::port::fix_filename(&fix, SLOT_FIX))
        } else {
            path_display(&expand_user(given))
        };
        if !given.is_empty() {
            step(quiet, &format!("using the fix you named: {archive}"));
        } else if dry_run {
            step(
                quiet,
                &format!("would fetch the fix: {archive} (1 of {DAILY_LIMIT} today)"),
            );
            return ExitCode::SUCCESS;
        } else if token.is_empty() {
            return report_system_exit(&format!(
                "fetching the fix's own zip needs a lua.tools token, and none is set. Either set {ENV_TOKEN}, store one with `zaku auth luatools --token <TOKEN>`, or point at a zip you already have with --from."
            ));
        } else {
            step(quiet, "fetching the fix");
            if let Err(message) = gamefixes_rs::port::download(&fix_id, SLOT_FIX, &archive, &token)
            {
                return report_system_exit(&plain_message(&message));
            }
        }
        note(quiet, "  apply it with:");
        note(
            quiet,
            &format!(
                "    zaku fixapply \"<game dir>\" --from \"{archive}\" --fix-id {fix_id}{}",
                if fix_title.is_empty() {
                    String::new()
                } else {
                    format!(" --title {fix_title}")
                }
            ),
        );
        return ExitCode::SUCCESS;
    }

    // ---- 1. the lua ----
    let mut lua: Option<String> = if !for_lua.trim().is_empty() {
        Some(path_display(&expand_user(for_lua.trim())))
    } else {
        None
    };
    if lua.is_none()
        && let Some(root) = named_steam_root(steam_root)
        && let Ok(local) = probe_rs::port::stplugin_plan(Value::String(root), appid)
    {
        let found_local = local.get("found").and_then(Value::as_bool).unwrap_or(false);
        if found_local {
            let path = local
                .get("path")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            step(quiet, &format!("using the lua already installed: {path}"));
            lua = Some(path);
        } else if gamefixes_rs::port::fix_has_slot(&fix, SLOT_MANIFEST) {
            let note_text = local.get("note").and_then(Value::as_str).unwrap_or("");
            note(
                quiet,
                &format!("{note_text}, so the build cannot be pinned from what is on this machine"),
            );
        }
    }
    if lua.is_none() && gamefixes_rs::port::fix_has_slot(&fix, SLOT_MANIFEST) {
        if token.is_empty() {
            return report_system_exit(&format!(
                "this fix pins the build it was made for in a lua, and this machine has neither that lua nor a lua.tools token. Point at it with --for-lua, or set {ENV_TOKEN} to fetch it. Applying the fix without it is what crashed app 3768760."
            ));
        }
        if dry_run {
            let named = match fixapply_rs::port::manifest_slot_name(fix.clone()) {
                Ok(name) => joined(&out, &name),
                Err(message) => return report_system_exit(&plain_message(&message)),
            };
            step(
                quiet,
                &format!(
                    "would fetch the lua pinning the build: {named} (1 of {DAILY_LIMIT} today)"
                ),
            );
            let manifest_filename = gamefixes_rs::port::fix_str(&fix, "manifest_filename");
            note(
                quiet,
                &format!(
                    "    its name comes from the catalogue: {manifest_filename}. The build it pins is inside it, so a rehearsal cannot say which build that is without fetching it -- point at one with --for-lua, or accept that the real run is where the build gets named."
                ),
            );
            lua = Some(named);
        } else {
            step(quiet, "fetching the lua pinning the build");
            let named = match fixapply_rs::port::manifest_slot_name(fix.clone()) {
                Ok(name) => joined(&out, &name),
                Err(message) => return report_system_exit(&plain_message(&message)),
            };
            if let Err(message) =
                gamefixes_rs::port::download(&fix_id, SLOT_MANIFEST, &named, &token)
            {
                return report_system_exit(&plain_message(&message));
            }
            lua = Some(named);
        }
    }
    if lua.is_none() {
        warn(
            "this fix ships no lua, so the build it wants is unknown. It will be applied to whatever is there -- which is what Ryuu's archives require, and cannot be checked.",
        );
    } else if let Some(lua_path) = lua.as_deref()
        && Path::new(lua_path).is_file()
    {
        match luatools_rs::port::read_lua(Value::String(lua_path.to_string()), appid) {
            Err(message) => {
                return report_system_exit(&format!("{lua_path} could not be read: {message}"));
            }
            Ok(plan) => {
                let mut pairs: Vec<(i64, String)> = Vec::new();
                if let Some(depots) = plan
                    .get("attrs")
                    .and_then(|attrs| attrs.get("depots"))
                    .and_then(Value::as_object)
                {
                    for (depot, manifest) in depots {
                        pairs.push((depot.parse().unwrap_or(0), display_int(manifest)));
                    }
                }
                if !pairs.is_empty() {
                    pairs.sort_by_key(|(depot, _)| *depot);
                    let text = pairs
                        .iter()
                        .map(|(depot, manifest)| format!("depot {depot} manifest {manifest}"))
                        .collect::<Vec<_>>()
                        .join(", ");
                    step(quiet, &format!("this fix is for {text}"));
                }
            }
        }
    }

    // ---- 2. the zip ----
    let mut archive: Option<String> = if !from_zip.trim().is_empty() {
        Some(path_display(&expand_user(from_zip.trim())))
    } else {
        None
    };
    if archive.is_none() {
        if token.is_empty() {
            return report_system_exit(&format!(
                "fetching the fix's own zip needs a lua.tools token, and none is set. Either set {ENV_TOKEN}, or point at a zip you already have with --from."
            ));
        }
        let path = joined(&out, &gamefixes_rs::port::fix_filename(&fix, SLOT_FIX));
        if dry_run {
            step(
                quiet,
                &format!("would fetch the fix: {path} (1 of {DAILY_LIMIT} today)"),
            );
        } else {
            step(quiet, "fetching the fix");
            if let Err(message) = gamefixes_rs::port::download(&fix_id, SLOT_FIX, &path, &token) {
                return report_system_exit(&plain_message(&message));
            }
        }
        archive = Some(path);
    }
    let archive = archive.unwrap_or_default();

    // ---- 3. the build, from the lua ----
    if let Some(lua_path) = lua.as_deref()
        && Path::new(lua_path).is_file()
    {
        step(
            quiet,
            &format!("downloading the build it names, via {lua_path}"),
        );
        let mut argv: Vec<String> = vec![
            "luatools".to_string(),
            lua_path.to_string(),
            "--out".to_string(),
            out.to_string(),
            "--app".to_string(),
            appid.to_string(),
        ];
        if !os.trim().is_empty() {
            argv.push("--os".to_string());
            argv.push(os.trim().to_string());
        }
        if all_platforms {
            argv.push("--all-platforms".to_string());
        }
        if login {
            argv.push("--login".to_string());
        }
        if dry_run {
            argv.push("--dry-run".to_string());
        }
        if let Some(code) = run_subcommand(&argv) {
            let numeric = match code {
                ExitCode::SUCCESS => 0u8,
                _ => 1u8,
            };
            if numeric != 0 {
                error(&format!(
                    "the download failed (exit {numeric}); nothing was applied"
                ));
                return code;
            }
        }
    }

    // ---- 4. apply ----
    let dest_folder = match appinfo_rs::port::destination(
        Value::String(out.clone()),
        appid,
        String::new(),
        format!("app {appid}"),
    ) {
        Ok(value) => value.as_str().unwrap_or("").to_string(),
        Err(message) => return report_system_exit(&plain_message(&message)),
    };
    let dest = joined(&out, &dest_folder);
    let mut argv: Vec<String> = vec![
        "fixapply".to_string(),
        dest.clone(),
        "--from".to_string(),
        archive.clone(),
        "--appid".to_string(),
        appid.to_string(),
        "--fix-id".to_string(),
        fix_id.clone(),
    ];
    if !fix_title.is_empty() {
        argv.push("--title".to_string());
        argv.push(fix_title);
    }
    if let Some(lua_path) = lua.as_deref() {
        argv.push("--for-lua".to_string());
        argv.push(lua_path.to_string());
    }
    if dry_run {
        argv.push("--dry-run".to_string());
        let archive_name = Path::new(&archive)
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| archive.clone());
        step(quiet, &format!("applying {archive_name} to {dest}"));
        let mut applied: u8 = 0;
        if Path::new(&dest).is_dir() {
            if let Some(code) = run_subcommand(&argv) {
                applied = if code == ExitCode::SUCCESS { 0 } else { 1 };
            }
        } else {
            note(
                quiet,
                &format!(
                    "{dest} does not exist -- nothing was downloaded, because this was a dry run. Without --dry-run it is created by the step above."
                ),
            );
        }
        if want_json {
            let lua_text = lua.clone().unwrap_or_default();
            print_json(
                &json!({"fetched": false, "dry_run": true, "appid": appid,
                        "lua": lua_text, "archive": archive, "dest": dest,
                        "ok": applied == 0}),
                2,
            );
        }
        return if applied == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::from(applied)
        };
    }
    run_subcommand(&argv).unwrap_or(ExitCode::from(1))
}

#[allow(clippy::too_many_arguments)]
fn ryuu_request(
    query: &str,
    kind: &str,
    branch: &str,
    key_flag: &str,
    dry_run: bool,
    want_json: bool,
    quiet: bool,
) -> ExitCode {
    let kind = kind.trim();
    let wanted = query.trim();
    let branch = branch.trim();
    let url = match ryuufixes_rs::port::request_url(kind, wanted, branch) {
        Ok(url) => url,
        Err(message) => return report_system_exit(&plain_message(&message)),
    };
    let key = ryuu_key(key_flag);
    let session = ryuu_session();
    if !dry_run && session.is_empty() && key.is_empty() {
        return report_system_exit(&format!(
            "no Ryuu credential is stored. These endpoints take an API key, sent as the {KEY_HEADER} header -- set `{RYUU_KEY_ENV}`, pass `--ryuu-key`, or store one with `zaku auth ryuu --key`. A session cookie is not accepted here: measured 2026-10-26, a live cookie that downloads archives answers 403 on `/requestupdate`. Nothing was sent."
        ));
    }
    if dry_run {
        step(quiet, &format!("would ask Ryuu ({kind}): {url}"));
        note(
            quiet,
            "  A dry run sends nothing. Each of the three requests is rate limited, and none of them is called automatically.",
        );
        return ExitCode::SUCCESS;
    }
    note(
        quiet,
        &format!(
            "  credential: {}",
            if !session.is_empty() && !key.is_empty() {
                "session cookie and API key"
            } else if !session.is_empty() {
                "session cookie"
            } else {
                "API key (X-Auth-Key)"
            }
        ),
    );
    if !session.is_empty() && key.is_empty() {
        warn(
            "  there is no API key here, and these endpoints ignore the session cookie: measured 2026-10-26, a live cookie that downloads archives answers 403 on `/requestupdate`. Each request is rate limited, so this one is likely to be spent on that refusal. `zaku auth ryuu --key` is the route.",
        );
    }
    let (status, said) = match ryuufixes_rs::port::request(kind, wanted, branch, &session, &key) {
        Ok(value) => value,
        Err(message) => return print_error(&message, want_json, 2),
    };
    let accepted = (200..300).contains(&status);
    if want_json {
        print_json(
            &json!({"ok": accepted, "appid": wanted, "request": kind,
                    "status": status, "detail": said}),
            1,
        );
    } else {
        let shown = if said.is_empty() {
            format!("HTTP {status} with no body")
        } else {
            said
        };
        if accepted {
            step(quiet, &shown);
        } else {
            warn(&format!("Ryuu answered HTTP {status}: {shown}"));
        }
    }
    if accepted && (kind == "update" || kind == "game") {
        note(
            quiet,
            &format!("  what it produces is collected with: zaku fixes {wanted} --ryuu"),
        );
    }
    if accepted {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(2)
    }
}

#[allow(clippy::too_many_arguments)]
fn ryuu_for_appid(
    query: &str,
    out: &str,
    dry_run: bool,
    slot: &str,
    key_flag: &str,
    want_json: bool,
    quiet: bool,
) -> ExitCode {
    let destination = if out.trim().is_empty() {
        current_dir_display()
    } else {
        display_path(out.trim())
    };
    let wanted_slot = slot.trim().to_lowercase();
    if !wanted_slot.is_empty() && !SLOTS.contains(&wanted_slot.as_str()) {
        return report_system_exit(&format!(
            "--slot {} is not a slot. It is 'manifest' or 'fix'.",
            py_repr(&wanted_slot)
        ));
    }
    if wanted_slot == SLOT_MANIFEST {
        return report_system_exit(
            "Ryuu publishes no `manifest` slot. Its fixes are archives with no lua pinning a build, so there is no manifest to fetch -- which also means the build a Ryuu fix was made for is unknown, and `fixapply` will say so rather than guess. Use `--slot fix`, or nothing, to fetch the archive.",
        );
    }
    let key = ryuu_key(key_flag);
    let session = ryuu_session();
    let game = match ryuufixes_rs::port::for_appid(query.trim(), &session) {
        Ok(game) => game,
        Err(message) => return print_error(&message, false, 2),
    };
    let game_dict = ryuufixes_rs::port::game_to_dict(&game);
    let game_appid = str_of(&game_dict, "appid");
    let game_name = str_of(&game_dict, "name");
    let fixes = ryuufixes_rs::port::game_fixes(&game);
    if fixes.is_empty() {
        if want_json {
            print_json(
                &json!({"ok": true, "appid": game_appid, "game": game_name, "fixes": []}),
                1,
            );
        } else {
            step(
                quiet,
                &format!("{game_name} (app {game_appid}): Ryuu has no fix for this game"),
            );
        }
        return ExitCode::from(1);
    }
    let usable: Vec<Value> = fixes
        .iter()
        .filter(|fix| ryuufixes_rs::port::applicable(fix))
        .cloned()
        .collect();
    let skipped: Vec<Value> = fixes
        .iter()
        .filter(|fix| !ryuufixes_rs::port::applicable(fix))
        .cloned()
        .collect();
    if want_json {
        print_json(
            &json!({"ok": true, "appid": game_appid, "game": game_name,
                    "fixes": fixes.iter().map(ryuufixes_rs::port::fix_to_dict).collect::<Vec<_>>()}),
            1,
        );
    }
    if usable.is_empty() {
        step(
            quiet,
            &format!(
                "{game_name} (app {game_appid}): {} fix(es), all of them archives this tool cannot apply",
                skipped.len()
            ),
        );
        for fix in &skipped {
            warn(&format!("  {}", ryuufixes_rs::port::refusal(fix)));
        }
        return ExitCode::from(2);
    }
    if !dry_run && session.is_empty() && key.is_empty() {
        return report_system_exit(&format!(
            "no Ryuu credential is stored. Either log in at {RYUU_BASE} once and run `zaku auth ryuu --cookie` (a session cookie), or set `{RYUU_KEY_ENV}` (or pass `--ryuu-key`) with an API key, which goes out as the {KEY_HEADER} header. Either one downloads an archive, and both are measured; the key needs no browser."
        ));
    }
    let mut written: Vec<String> = Vec::new();
    if !dry_run {
        note(
            quiet,
            &format!(
                "  credential: {}",
                if !session.is_empty() && !key.is_empty() {
                    "session cookie and API key"
                } else if !session.is_empty() {
                    "session cookie"
                } else {
                    "API key (X-Auth-Key)"
                }
            ),
        );
    }
    for fix in &usable {
        let filename = ryuufixes_rs::port::fix_to_dict(fix)
            .get("filename")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if dry_run {
            step(quiet, &format!("would fetch {filename} to {destination}"));
            continue;
        }
        match ryuufixes_rs::port::fetch_report(fix, &destination, &session, false, &key, true) {
            Ok((path, bytes, members)) => {
                note(
                    quiet,
                    &format!("  {filename}: {bytes} bytes, {members} member(s)"),
                );
                written.push(path);
            }
            Err(message) => return print_error(&message, false, 2),
        }
    }
    for fix in &skipped {
        warn(&format!(
            "  not fetched: {} Nothing else was left out.",
            ryuufixes_rs::port::refusal(fix)
        ));
    }
    if !dry_run && !written.is_empty() {
        step(
            quiet,
            &format!("{} fix archive(s) in {destination}", written.len()),
        );
        note(quiet, "  apply one with:");
        for path in &written {
            note(
                quiet,
                &format!(
                    "    zaku fixapply \"<game dir>\" --from \"{path}\" --fix-id ryuu:{game_appid}"
                ),
            );
        }
    }
    ExitCode::SUCCESS
}

fn unfetchable(fix: &Value) -> String {
    match linkfixes_rs::port::file_url(fix.clone()) {
        Ok(_) => String::new(),
        Err(message) => plain_message(&message),
    }
}

fn blocked_reason(fix: &Value) -> String {
    let refusal = linkfixes_rs::port::refusal(fix);
    if !refusal.is_empty() {
        refusal
    } else {
        unfetchable(fix)
    }
}

#[allow(clippy::too_many_arguments)]
fn link_for_appid(
    query: &str,
    source: &str,
    out: &str,
    dry_run: bool,
    slot: &str,
    want_json: bool,
    quiet: bool,
) -> ExitCode {
    let destination = if out.trim().is_empty() {
        current_dir_display()
    } else {
        display_path(out.trim())
    };
    let wanted_slot = slot.trim().to_lowercase();
    let label = match source {
        "hvauto" => "HVAuto".to_string(),
        "crakfiles" => "CrakFiles".to_string(),
        other => other.to_string(),
    };
    if !wanted_slot.is_empty() && !SLOTS.contains(&wanted_slot.as_str()) {
        return report_system_exit(&format!(
            "--slot {} is not a slot. It is 'manifest' or 'fix'.",
            py_repr(&wanted_slot)
        ));
    }
    if wanted_slot == SLOT_MANIFEST {
        return report_system_exit(&format!(
            "{label} publishes no `manifest` slot. Its entries are archives with a build id and no lua, so there is no manifest to fetch -- the build id is what `fixapply` compares against, and it is reported rather than downloaded. Use `--slot fix`, or nothing, to fetch the archive."
        ));
    }
    let target = match gamefixes_rs::port::resolve(query) {
        Ok(target) => target,
        Err(message) => return print_error(&message, false, 2),
    };
    let resolved = gamefixes_rs::port::resolved_to_dict(&target);
    let appid = str_of(&resolved, "appid");
    if appid.is_empty() {
        let note_text = str_of(&resolved, "note");
        let shown = if note_text.is_empty() {
            format!("could not resolve {}", py_repr(query.trim()))
        } else {
            note_text
        };
        err_line(&shown);
        return ExitCode::from(1);
    }
    let target_name = str_of(&resolved, "name");
    if target_name.is_empty() {
        err_line(&format!(
            "app {appid} has no title from the store, and {label} is keyed by title -- there is no app id in it to look up instead. Try the title: zaku fixes \"<game name>\" --{source}"
        ));
        return ExitCode::from(1);
    }
    let entries = match linkfixes_rs::port::for_name(source, &target_name) {
        Ok(entries) => entries,
        Err(message) => return print_error(&message, false, 2),
    };
    let fixes: Vec<Value> = entries
        .iter()
        .flat_map(linkfixes_rs::port::entry_fixes)
        .collect();
    let usable: Vec<Value> = fixes
        .iter()
        .filter(|fix| blocked_reason(fix).is_empty())
        .cloned()
        .collect();
    let blocked_fixes: Vec<Value> = fixes
        .iter()
        .filter(|fix| !blocked_reason(fix).is_empty())
        .cloned()
        .collect();
    if want_json {
        let first_buildid = fixes
            .first()
            .map(|fix| linkfixes_rs::port::fix_string_field(fix, "buildid"))
            .unwrap_or_default();
        let mut rows: Vec<Value> = Vec::new();
        for fix in &fixes {
            let mut dict = linkfixes_rs::port::fix_to_dict(fix);
            if let Value::Object(map) = &mut dict {
                map.insert("obstacle".to_string(), Value::String(blocked_reason(fix)));
            }
            rows.push(dict);
        }
        print_json(
            &json!({"ok": true, "source": source, "game": target_name, "appid": appid,
                    "buildid": first_buildid, "fixes": rows}),
            1,
        );
    }
    if fixes.is_empty() {
        step(
            quiet,
            &format!("{target_name} (app {appid}): {label} has an entry and no fix in it"),
        );
        return ExitCode::from(1);
    }
    if !dry_run {
        step(
            quiet,
            &format!(
                "{target_name} (app {appid}): {} fix(es) on {label}, {} usable here",
                fixes.len(),
                usable.len()
            ),
        );
    }
    for fix in &blocked_fixes {
        let line = linkfixes_rs::port::describe(fix.clone()).unwrap_or_default();
        warn(&format!("  {line}"));
        warn(&format!("    {}", blocked_reason(fix)));
    }
    if usable.is_empty() {
        step(
            quiet,
            &format!(
                "{target_name}: nothing on {label} can be applied from here. Every entry above names its own obstacle -- open the link in a browser, or try another source."
            ),
        );
        return ExitCode::from(2);
    }
    let mut written: Vec<(String, Value)> = Vec::new();
    for fix in &usable {
        let filename = linkfixes_rs::port::fix_string_field(fix, "filename");
        let fix_name = linkfixes_rs::port::fix_string_field(fix, "name");
        let shown = if filename.is_empty() {
            fix_name
        } else {
            filename
        };
        if dry_run {
            step(quiet, &format!("would fetch {shown} to {destination}"));
            continue;
        }
        match linkfixes_rs::port::fetch_report(fix, &destination, false, true) {
            Ok((path, bytes, members)) => {
                let out_name = Path::new(&path)
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.clone());
                note(
                    quiet,
                    &format!("  {out_name}: {bytes} bytes, {members} member(s), sha256 verified"),
                );
                written.push((path, fix.clone()));
            }
            Err(message) => return print_error(&message, false, 2),
        }
    }
    if !dry_run && !written.is_empty() {
        step(
            quiet,
            &format!("{} fix archive(s) in {destination}", written.len()),
        );
        note(quiet, "  apply one with:");
        for (path, fix) in &written {
            let buildid = linkfixes_rs::port::fix_string_field(fix, "buildid");
            let fix_name = linkfixes_rs::port::fix_string_field(fix, "name");
            let id = if buildid.is_empty() {
                fix_name
            } else {
                buildid
            };
            note(
                quiet,
                &format!(
                    "    zaku fixapply \"<game dir>\" --from \"{path}\" --fix-id {source}:{id}"
                ),
            );
        }
    }
    ExitCode::SUCCESS
}

#[allow(clippy::too_many_arguments)]
fn lua_fixes(
    query: &str,
    tag: &str,
    search_text: &str,
    out: &str,
    slot: &str,
    for_lua: &str,
    from_zip: &str,
    steam_root: &str,
    os: &str,
    all_platforms: bool,
    login: bool,
    fetch: bool,
    dry_run: bool,
    want_json: bool,
    quiet: bool,
) -> ExitCode {
    if !tag.is_empty() || !search_text.is_empty() || query.is_empty() {
        let catalogue = match gamefixes_rs::port::listings() {
            Ok(value) => value,
            Err(message) => return print_error(&message, want_json, 2),
        };
        let tags = gamefixes_rs::port::catalogue_tags(&catalogue);
        let rows = if !tag.is_empty() {
            let rows = gamefixes_rs::port::with_slug(&catalogue, tag);
            if rows.is_empty() {
                let known = tags
                    .iter()
                    .map(gamefixes_rs::port::tag_slug_name)
                    .collect::<Vec<_>>()
                    .join(", ");
                let message = format!("no game carries the tag {}. Known: {known}", py_repr(tag));
                if want_json {
                    print_json(
                        &json!({"ok": true, "tag": tag, "games": [],
                                "tags": tags.iter().map(gamefixes_rs::port::tag_to_dict).collect::<Vec<_>>()}),
                        1,
                    );
                } else {
                    err_line(&message);
                }
                return ExitCode::SUCCESS;
            }
            rows
        } else if !search_text.is_empty() {
            gamefixes_rs::port::search(&catalogue, search_text)
        } else {
            gamefixes_rs::port::catalogue_games(&catalogue)
        };
        let all_games = gamefixes_rs::port::catalogue_games(&catalogue);
        if want_json {
            print_json(
                &json!({"ok": true,
                        "games": rows.iter().map(gamefixes_rs::port::game_to_dict).collect::<Vec<_>>(),
                        "tags": tags.iter().map(gamefixes_rs::port::tag_to_dict).collect::<Vec<_>>()}),
                1,
            );
        } else if !quiet {
            step(
                quiet,
                &format!(
                    "{} game(s) of {} in the fix catalogue",
                    rows.len(),
                    all_games.len()
                ),
            );
            for game in &rows {
                let dict = gamefixes_rs::port::game_to_dict(game);
                let appid = str_of(&dict, "appid");
                let name = str_of(&dict, "name");
                let fix_count = dict.get("fix_count").map(display_int).unwrap_or_default();
                let names = game_tag_names(&dict);
                err_line(&format!(
                    "  {:>8}  {name}  [{names}]  {fix_count} fix(es)",
                    appid
                ));
            }
        }
        return if rows.is_empty() {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        };
    }

    let target = match gamefixes_rs::port::resolve(query) {
        Ok(target) => target,
        Err(message) => return print_error(&message, want_json, 2),
    };
    let resolved = gamefixes_rs::port::resolved_to_dict(&target);
    let appid = str_of(&resolved, "appid");
    if appid.is_empty() {
        let note_text = str_of(&resolved, "note");
        let shown = if note_text.is_empty() {
            format!("could not resolve {}", py_repr(query))
        } else {
            note_text
        };
        err_line(&shown);
        return ExitCode::from(1);
    }
    let found = match gamefixes_rs::port::fixes(&appid) {
        Ok(found) => found,
        Err(message) => return print_error(&message, want_json, 2),
    };
    let name = str_of(&resolved, "name");
    let label = if name.is_empty() {
        format!("app {appid}")
    } else {
        format!("{name} (app {appid})")
    };
    if fetch {
        let out_dir = if out.trim().is_empty() {
            default_root()
        } else {
            out.trim().to_string()
        };
        return fetch_one_fix(
            &target,
            &found,
            &out_dir,
            slot,
            for_lua,
            from_zip,
            steam_root,
            os,
            all_platforms,
            login,
            dry_run,
            want_json,
            quiet,
        );
    }
    if want_json {
        print_json(
            &json!({"ok": true, "resolved": resolved, "game": name, "appid": appid,
                    "fixes": found.iter().map(gamefixes_rs::port::fix_to_dict).collect::<Vec<_>>()}),
            1,
        );
    } else if !quiet {
        if found.is_empty() {
            step(quiet, &format!("{label}: no fixes published"));
            let note_text = str_of(&resolved, "note");
            if !note_text.is_empty() {
                step(quiet, &note_text);
            }
            step(
                quiet,
                "a fix is applied with `zaku fixapply`, and needs a zip you already have -- see README for the token",
            );
        } else {
            step(quiet, &format!("{label}: {} fix(es)", found.len()));
            for item in &found {
                match gamefixes_rs::port::describe(item.clone()) {
                    Ok(line) => err_line(&format!("  {line}")),
                    Err(message) => {
                        error(&plain_message(&message));
                        return ExitCode::from(1);
                    }
                }
                let description = gamefixes_rs::port::fix_str(item, "description");
                if !description.is_empty() {
                    let trimmed = description.trim();
                    let first_line = trimmed.lines().next().unwrap_or("");
                    let first = first_line
                        .trim_start_matches(['#', ' '])
                        .trim()
                        .chars()
                        .take(110)
                        .collect::<String>();
                    if !first.is_empty() {
                        err_line(&format!("      {first}"));
                    }
                }
                if gamefixes_rs::port::fix_has_slot(item, SLOT_MANIFEST) {
                    let numeric: i64 = appid.parse().unwrap_or(0);
                    say_local_pinning_lua(steam_root, numeric);
                }
            }
        }
    }
    if found.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut applied = matches.get_count("applied") > 0;
    let mut want_json = matches.get_count("json") > 0;
    let mut quiet = false;
    let mut help = matches.get_count("help") > 0;
    let mut game: Option<OsString> = None;
    let mut sources: Vec<&'static str> = Vec::new();
    let mut ryuu_request_kind = String::new();
    let mut ryuu_branch = String::new();
    let mut ryuu_key_flag = String::new();
    let mut dry_run = false;
    let mut fetch = false;
    let mut login = false;
    let mut all_platforms = false;
    let mut tag = String::new();
    let mut search_text = String::new();
    let mut out = String::new();
    let mut slot = String::new();
    let mut for_lua = String::new();
    let mut steam_root = String::new();
    let mut os = String::new();
    let mut from_zip = String::new();
    let mut unknown: Vec<String> = Vec::new();
    let ignored_value_flags = [
        "--steam-user",
        "--steam-pass",
        "--steamcmd",
        "--depotdownloader",
        "--steam-home",
        "--config-vdf",
    ];
    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        let mut take = |flag: &str| -> Option<String> {
            if let Some(rest) = text.strip_prefix(&format!("{flag}=")) {
                return Some(rest.to_string());
            }
            iter.next().map(|v| v.to_string_lossy().to_string())
        };
        let mut take_flag = |flag: &str| -> Result<Option<String>, ExitCode> {
            if text == flag {
                match take(flag) {
                    Some(value) => Ok(Some(value)),
                    None => Err(usage_error(
                        "fixes",
                        "zaku fixes",
                        &format!("argument {flag}: expected one argument"),
                    )),
                }
            } else if text.starts_with(&format!("{flag}=")) {
                Ok(Some(text[flag.len() + 1..].to_string()))
            } else {
                Ok(None)
            }
        };
        if text == "--applied" {
            applied = true;
        } else if text == "--json" {
            want_json = true;
        } else if text == "--quiet" {
            quiet = true;
        } else if text == "--ryuu" {
            sources.push("ryuu");
        } else if text == "--hvauto" {
            sources.push("hvauto");
        } else if text == "--crakfiles" {
            sources.push("crakfiles");
        } else if text == "--dry-run" {
            dry_run = true;
        } else if text == "--fetch" {
            fetch = true;
        } else if text == "--login" {
            login = true;
        } else if text == "--all-platforms" {
            all_platforms = true;
        } else if text == "-h" || text == "--help" {
            help = true;
        } else if let Some(value) = match take_flag("--ryuu-request") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            ryuu_request_kind = value;
        } else if let Some(value) = match take_flag("--ryuu-branch") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            ryuu_branch = value;
        } else if let Some(value) = match take_flag("--ryuu-key") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            ryuu_key_flag = value;
        } else if let Some(value) = match take_flag("--tag") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            tag = value.trim().to_string();
        } else if let Some(value) = match take_flag("--search") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            search_text = value.trim().to_string();
        } else if let Some(value) = match take_flag("--out") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            out = value;
        } else if let Some(value) = match take_flag("--slot") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            slot = value;
        } else if let Some(value) = match take_flag("--for-lua") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            for_lua = value;
        } else if let Some(value) = match take_flag("--from") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            from_zip = value;
        } else if let Some(value) = match take_flag("--steam-root") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            steam_root = value;
        } else if let Some(value) = match take_flag("--os") {
            Ok(value) => value,
            Err(code) => return code,
        } {
            os = value;
        } else if ignored_value_flags
            .iter()
            .any(|flag| text == *flag || text.starts_with(&format!("{flag}=")))
        {
            let flag = text.split('=').next().unwrap_or("");
            if text == flag && take(flag).is_none() {
                return usage_error(
                    "fixes",
                    "zaku fixes",
                    &format!("argument {flag}: expected one argument"),
                );
            }
        } else if text.starts_with('-') {
            unknown.push(text);
        } else if game.is_none() {
            game = Some(arg.clone());
        } else {
            unknown.push(text);
        }
    }

    if help {
        return show_help("fixes");
    }
    if !unknown.is_empty() {
        return unrecognized(&unknown.join(" "));
    }

    let mut picked: Vec<&str> = Vec::new();
    for flag in ["ryuu", "hvauto", "crakfiles"] {
        if sources.contains(&flag) {
            picked.push(flag);
        }
    }
    let asked = ryuu_request_kind.trim().to_string();
    let query = game
        .as_ref()
        .map(|g| g.to_string_lossy().trim().to_string())
        .unwrap_or_default();
    let refusal = if picked.len() > 1 {
        let names: Vec<String> = picked.iter().map(|p| format!("--{p}")).collect();
        Some(format!(
            "{} ask two different catalogues. Pick one: --ryuu, --hvauto, --crakfiles.",
            names.join(" and ")
        ))
    } else if !asked.is_empty() && !picked.contains(&"ryuu") {
        Some(format!(
            "--ryuu-request asks Ryuu, so it needs --ryuu with it: zaku fixes <appid> --ryuu --ryuu-request {asked}."
        ))
    } else if !ryuu_branch.trim().is_empty() && asked.is_empty() {
        Some(
            "--ryuu-branch names the branch `--ryuu-request branch` asks for and means nothing without it. Nothing was sent."
                .to_string(),
        )
    } else if !picked.is_empty() && query.is_empty() {
        Some(format!(
            "`--{}` needs a game: zaku fixes <appid> --{}",
            picked[0], picked[0]
        ))
    } else {
        None
    };
    if let Some(message) = refusal {
        note(quiet, "zaku 0.1.0 -- 0s");
        error(&message);
        return ExitCode::from(1);
    }

    if !applied {
        note(quiet, "zaku 0.1.0 -- 0s");
        if !picked.is_empty() {
            if picked[0] == "ryuu" {
                if !asked.is_empty() {
                    return ryuu_request(
                        &query,
                        &asked,
                        &ryuu_branch,
                        &ryuu_key_flag,
                        dry_run,
                        want_json,
                        quiet,
                    );
                }
                return ryuu_for_appid(
                    &query,
                    &out,
                    dry_run,
                    &slot,
                    &ryuu_key_flag,
                    want_json,
                    quiet,
                );
            }
            return link_for_appid(&query, picked[0], &out, dry_run, &slot, want_json, quiet);
        }
        return lua_fixes(
            &query,
            &tag,
            &search_text,
            &out,
            &slot,
            &for_lua,
            &from_zip,
            &steam_root,
            &os,
            all_platforms,
            login,
            fetch,
            dry_run,
            want_json,
            quiet,
        );
    }
    note(quiet, "zaku 0.1.0 -- 0s");
    let lookup = if query.is_empty() {
        "."
    } else {
        query.as_str()
    };
    let display = if query.is_empty() {
        ".".to_string()
    } else {
        path_display(lookup)
    };

    if !Path::new(lookup).is_dir() {
        err_line(&format!("{display} is not a directory"));
        return ExitCode::from(2);
    }

    let found = match fixrecord_rs::port::applied(Value::String(display.clone())) {
        Ok(found) => found,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };

    let lines: Vec<String> = if want_json {
        Vec::new()
    } else {
        let mut lines = Vec::new();
        for item in &found {
            match fixrecord_rs::port::describe_one(item.clone()) {
                Ok(line) => lines.push(line),
                Err(message) => {
                    error(&message);
                    return ExitCode::from(1);
                }
            }
        }
        lines
    };

    let mut stop = false;
    for item in &found {
        if marker_attrs(item, "Applied")
            .and_then(|attrs| attrs.get("state"))
            .and_then(Value::as_str)
            .is_some_and(|state| state == STATE_APPLIED || state == STATE_DRIFTED)
        {
            stop = true;
        }
    }

    if want_json {
        let mut applied_rows = Vec::with_capacity(found.len());
        for item in &found {
            match applied_dict(item) {
                Some(row) => applied_rows.push(row),
                None => {
                    error("TypeError: applied returned no Applied marker");
                    return ExitCode::from(1);
                }
            }
        }
        let mut root = Map::new();
        root.insert("game".to_string(), Value::String(display.clone()));
        root.insert("applied".to_string(), Value::Array(applied_rows));
        print_json(&Value::Object(root), 1);
    } else if found.is_empty() {
        rule(
            quiet,
            &format!("no fix has been applied to {display} by this tool"),
        );
    } else {
        rule(
            quiet,
            &format!("{} fix record(s) in {display}", found.len()),
        );
        for line in &lines {
            err_line(line);
        }
    }

    if stop {
        ExitCode::from(1)
    } else {
        ExitCode::SUCCESS
    }
}
