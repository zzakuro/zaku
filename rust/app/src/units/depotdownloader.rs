//! Glue for `zaku depots` and `zaku tools`: fetch depot manifests, and hash the
//! vendored RUNE payload with `tools manifest`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::ArgMatches;
use serde_json::Value;

use super::appinfo::{
    AppInfoView, arg_error, credentials, help_for, human, load_appinfo, logged_in, resolve_appid,
};
use super::common::{
    banner, error, expand_user, home_dir, join_path, norm_path, note, out_text, py_int, py_json,
    py_repr, rule, warn,
};

const PROFILES: [&str; 4] = ["Steam stub patcher", "emu", "steakclient", "steamclient"];

/// Python `f"{n:,}"` for an unsigned byte count.
fn comma_u64(value: u64) -> String {
    let digits = value.to_string();
    let mut out = String::new();
    for (index, ch) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// `Drift.describe()` from `rune.py`.
fn drift_describe(item: &rune_rs::port::Drift) -> String {
    match item.why.as_str() {
        "changed" => {
            let got: String = item.got.chars().take(16).collect();
            let expected: String = item.expected.chars().take(16).collect();
            format!(
                "{}: sha256 {} is not the pinned {} ({} bytes)",
                item.path,
                got,
                expected,
                comma_u64(item.size)
            )
        }
        "missing" => format!("{}: pinned in the manifest and not on disk", item.path),
        _ => format!(
            "{}: on disk and not in the manifest ({} bytes)",
            item.path,
            comma_u64(item.size)
        ),
    }
}

/// `zaku tools manifest`: hash the vendored RUNE payload against its pin.
fn run_manifest(quiet: bool, want_json: bool) -> ExitCode {
    rule(quiet, "vendored payload");
    let lines = match rune_rs::port::describe() {
        Ok(lines) => lines,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    for line in &lines {
        note(quiet, line);
    }
    let drift = match rune_rs::port::verify(Value::String(String::new())) {
        Ok(drift) => drift,
        Err(message) => {
            error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
            return ExitCode::from(1);
        }
    };
    note(quiet, "");
    if drift.is_empty() {
        note(quiet, "every vendored file matches its pinned sha256");
    } else {
        warn(&format!(
            "{} file(s) do not match the pinned manifest:",
            drift.len()
        ));
        for item in &drift {
            warn(&format!("  {}", drift_describe(item)));
        }
    }
    if want_json {
        let mut drift_docs = Vec::new();
        for item in &drift {
            drift_docs.push(serde_json::json!({
                "path": item.path,
                "why": item.why,
                "expected": item.expected,
                "got": item.got,
                "bytes": item.size,
            }));
        }
        let mut profiles = serde_json::Map::new();
        for name in PROFILES {
            let value =
                match rune_rs::port::complete(name.to_string(), Value::String(String::new())) {
                    Ok(value) => value,
                    Err(message) => {
                        error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
                        return ExitCode::from(1);
                    }
                };
            let reason = value
                .get("$tuple")
                .and_then(Value::as_array)
                .and_then(|items| items.get(1))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            profiles.insert(name.to_string(), Value::String(reason));
        }
        let mut payload = serde_json::Map::new();
        payload.insert("drift".to_string(), Value::Array(drift_docs));
        payload.insert("profiles".to_string(), Value::Object(profiles));
        payload.insert("ok".to_string(), Value::Bool(drift.is_empty()));
        let mut text = String::new();
        py_json(&Value::Object(payload), 2, 0, &mut text);
        out_text(&text);
    }
    if drift.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

fn run_tools(matches: &ArgMatches) -> ExitCode {
    let mut want_json = false;
    let mut quiet = false;
    let mut force = false;
    let mut no_steamcmd = false;
    let mut no_depotdownloader = false;
    let mut action = "status".to_string();
    let mut have_action = false;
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
        match text.as_str() {
            "--json" => want_json = true,
            "--quiet" => quiet = true,
            "--force" => force = true,
            "--no-steamcmd" => no_steamcmd = true,
            "--no-depotdownloader" => no_depotdownloader = true,
            "--max-running" => {
                let Some(value) = take("--max-running") else {
                    return arg_error("tools", "argument --max-running: expected one argument");
                };
                if value.trim().parse::<i64>().is_err() {
                    return arg_error(
                        "tools",
                        &format!("argument --max-running: invalid int value: '{value}'"),
                    );
                }
            }
            "--out" => {
                if take("--out").is_none() {
                    return arg_error("tools", "argument --out: expected one argument");
                }
            }
            other if other.starts_with("--max-running=") => {
                let value = &other["--max-running=".len()..];
                if value.trim().parse::<i64>().is_err() {
                    return arg_error(
                        "tools",
                        &format!("argument --max-running: invalid int value: '{value}'"),
                    );
                }
            }
            other if other.starts_with("--out=") => {}
            "-h" | "--help" => return help_for("tools"),
            other if other.starts_with('-') => {
                return arg_error("tools", &format!("unrecognized arguments: {other}"));
            }
            other => {
                if have_action {
                    return arg_error("tools", &format!("unrecognized arguments: {other}"));
                }
                if !matches!(other, "status" | "install" | "manifest") {
                    return arg_error(
                        "tools",
                        &format!(
                            "argument action: invalid choice: '{}' (choose from 'status', 'install', 'manifest')",
                            other
                        ),
                    );
                }
                have_action = true;
                action = other.to_string();
            }
        }
    }
    banner(quiet);
    if action == "manifest" {
        return run_manifest(quiet, want_json);
    }
    let st = if action == "install" {
        rule(quiet, "installing");
        match depotdownloader_rs::port::install_all("", !no_steamcmd, !no_depotdownloader, force) {
            Ok(st) => st,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        }
    } else {
        rule(quiet, "checking");
        depotdownloader_rs::port::status("", false)
    };
    note(quiet, &format!("platform   {}", st.platform));
    note(quiet, &format!("python     {}", st.python));
    let steamcmd_suffix = if st.steamcmd_path.is_empty() {
        String::new()
    } else {
        format!("  ({})", st.steamcmd_path)
    };
    note(
        quiet,
        &format!("steamcmd   {}{steamcmd_suffix}", st.steamcmd),
    );
    let depotdl_suffix = if st.depotdownloader_path.is_empty() {
        String::new()
    } else {
        format!("  ({})", st.depotdownloader_path)
    };
    note(
        quiet,
        &format!("depotdl    {}{depotdl_suffix}", st.depotdownloader),
    );
    note(quiet, &format!("dotnet     {}", st.dotnet));
    for problem in &st.problems {
        warn(problem);
    }
    if want_json {
        let mut text = String::new();
        py_json(&st.to_dict(), 2, 0, &mut text);
        out_text(&text);
    }
    if st.problems.is_empty() {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    }
}

pub fn run(command: &str, matches: &ArgMatches) -> ExitCode {
    if command == "tools" {
        return run_tools(matches);
    }
    run_depots(matches)
}

fn as_i64(value: &Value) -> i64 {
    match value {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().and_then(|u| i64::try_from(u).ok()))
            .unwrap_or(0),
        Value::String(text) => text.trim().parse().unwrap_or(0),
        Value::Object(map) => map
            .get("$int")
            .and_then(Value::as_str)
            .and_then(|text| text.parse().ok())
            .unwrap_or(0),
        _ => 0,
    }
}

fn marker_attrs<'a>(value: &'a Value, class: &str) -> Option<&'a serde_json::Map<String, Value>> {
    let object = value.as_object()?;
    if object.get("$object").and_then(Value::as_str) == Some(class) {
        object.get("attrs").and_then(Value::as_object)
    } else {
        None
    }
}

fn text_attr(attrs: &serde_json::Map<String, Value>, key: &str) -> String {
    attrs
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn int_list(raw: &str) -> Vec<i64> {
    let mut out = Vec::new();
    for piece in raw.replace(' ', "").split(',') {
        if piece.is_empty() {
            continue;
        }
        if piece.chars().all(|c| c.is_ascii_digit()) {
            if let Ok(n) = piece.parse::<i64>() {
                out.push(n);
            }
        } else {
            warn(&format!(
                "{} is not a depot id; ignoring it",
                py_repr(piece)
            ));
        }
    }
    out
}

fn looks_like_language(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    [
        "language",
        "languages",
        "lang",
        "localization",
        "localisation",
        "english",
        "french",
        "german",
        "spanish",
        "italian",
        "portuguese",
        "russian",
        "polish",
        "japanese",
        "korean",
        "chinese",
        "dutch",
        "swedish",
        "norwegian",
        "danish",
        "finnish",
        "czech",
        "hungarian",
        "turkish",
        "arabic",
        "brazilian",
        "latam",
        "latino",
        "schinese",
        "tchinese",
    ]
    .iter()
    .any(|word| low.contains(word))
}

fn depot_plan_dict(marker: &Value) -> Value {
    let attrs = marker_attrs(marker, "Depot");
    let (depot_id, manifest_id, branch, index, name, maxsize, oslist, osarch, language, below) =
        match attrs {
            Some(a) => (
                as_i64(a.get("depot_id").unwrap_or(&Value::Null)),
                as_i64(a.get("manifest_id").unwrap_or(&Value::Null)),
                text_attr(a, "branch"),
                as_i64(a.get("index").unwrap_or(&Value::Null)),
                text_attr(a, "name"),
                as_i64(a.get("maxsize").unwrap_or(&Value::Null)),
                text_attr(a, "oslist"),
                text_attr(a, "osarch"),
                text_attr(a, "language"),
                a.get("content_below_threshold")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
            ),
            None => (
                0,
                0,
                String::new(),
                0,
                String::new(),
                0,
                String::new(),
                String::new(),
                String::new(),
                false,
            ),
        };
    let role = if (1..=6).contains(&depot_id) {
        "runtime"
    } else if !language.is_empty() || looks_like_language(&name) {
        "language"
    } else if depot_id < 1000 {
        if below { "content" } else { "config" }
    } else if !oslist.is_empty() || !name.is_empty() {
        "content"
    } else {
        "unknown"
    };
    let mut map = serde_json::Map::new();
    map.insert("depot".to_string(), Value::from(depot_id));
    map.insert("manifest".to_string(), Value::from(manifest_id));
    map.insert("branch".to_string(), Value::String(branch));
    map.insert("index".to_string(), Value::from(index));
    map.insert("name".to_string(), Value::String(name));
    map.insert("maxsize".to_string(), Value::from(maxsize));
    map.insert("oslist".to_string(), Value::String(oslist));
    map.insert("osarch".to_string(), Value::String(osarch));
    map.insert("language".to_string(), Value::String(language));
    map.insert("content".to_string(), Value::Bool(role == "content"));
    map.insert("known".to_string(), Value::Bool(manifest_id > 0));
    Value::Object(map)
}

fn depot_marker(depot_id: i64, manifest_id: i64, branch: &str, index: i64, name: &str) -> Value {
    let mut attrs = serde_json::Map::new();
    attrs.insert("depot_id".to_string(), Value::from(depot_id));
    attrs.insert("manifest_id".to_string(), Value::from(manifest_id));
    attrs.insert("branch".to_string(), Value::String(branch.to_string()));
    attrs.insert("index".to_string(), Value::from(index));
    attrs.insert("name".to_string(), Value::String(name.to_string()));
    attrs.insert("maxsize".to_string(), Value::from(0));
    attrs.insert("oslist".to_string(), Value::String(String::new()));
    attrs.insert("osarch".to_string(), Value::String(String::new()));
    attrs.insert("language".to_string(), Value::String(String::new()));
    attrs.insert("encrypted".to_string(), Value::Bool(false));
    attrs.insert("language_source".to_string(), Value::String(String::new()));
    attrs.insert("content_below_threshold".to_string(), Value::Bool(false));
    Value::Object(serde_json::Map::from_iter([
        ("$object".to_string(), Value::String("Depot".to_string())),
        ("attrs".to_string(), Value::Object(attrs)),
    ]))
}

fn depot_maxsize(marker: &Value) -> i64 {
    marker_attrs(marker, "Depot")
        .map(|a| as_i64(a.get("maxsize").unwrap_or(&Value::Null)))
        .unwrap_or(0)
}

fn guard_root(root: &str, allow: bool) -> Option<ExitCode> {
    if allow {
        return None;
    }
    let (_, library) = crate::web::state::guard_destination(Path::new(root), "download")?;
    error(&format!(
        "{} is inside the Steam library at {}. This tool writes downloads, not installs, and putting one there makes Steam's view of the library and the disk disagree. Point --out somewhere else -- a plain empty directory is fine. If you know the existing library is not managed by Steam and you want the game beside it anyway, pass --allow-in-steam-library; nothing is written inside steamapps/ either way.",
        norm_path(root),
        norm_path(&library.to_string_lossy())
    ));
    Some(ExitCode::from(1))
}

fn free_space_check(dest: &str, needed: i64, quiet: bool) -> Result<(), String> {
    if needed <= 0 {
        return Ok(());
    }
    let Some(free) = steamcmd_rs::port::free_bytes(Path::new(dest)) else {
        warn("could not read free space; going ahead anyway");
        return Ok(());
    };
    if free < needed.max(2 << 30) {
        return Err(format!(
            "{dest} has {} free and this wants about {}. Free some up, or point --out somewhere with room.",
            human(free),
            human(needed)
        ));
    }
    note(
        quiet,
        &format!(
            "{} free at {dest}, needing about {}",
            human(free),
            human(needed)
        ),
    );
    Ok(())
}

fn parse_pair(raw: &str, flag: &str) -> Result<(i64, i64), String> {
    let replaced = raw.replace(':', " ");
    let parts: Vec<&str> = replaced.split_whitespace().collect();
    if parts.len() != 2 || !parts.iter().all(|p| p.chars().all(|c| c.is_ascii_digit())) {
        return Err(format!("{flag} wants DEPOT:MANIFEST, got {}", py_repr(raw)));
    }
    let depot = parts[0]
        .parse::<i64>()
        .map_err(|_| format!("{flag} wants DEPOT:MANIFEST, got {}", py_repr(raw)))?;
    let manifest = parts[1]
        .parse::<i64>()
        .map_err(|_| format!("{flag} wants DEPOT:MANIFEST, got {}", py_repr(raw)))?;
    Ok((depot, manifest))
}

struct DepotsArgs {
    app: String,
    folder: String,
    branch: String,
    out: String,
    source: String,
    cellid: String,
    depots: Vec<String>,
    manifests: Vec<String>,
    filelist: String,
    language: String,
    depot_ids: String,
    skip_depot: String,
    manifest_source: String,
    max_threads: i64,
    max_downloads: i64,
    os: String,
    osarch: String,
    all_platforms: bool,
    all_languages: bool,
    all_archs: bool,
    manifest_only: bool,
    verify_all: bool,
    branch_password: String,
    beta_password: String,
    package_token: String,
    lancache: bool,
    include_shared: bool,
    include_language: bool,
    validate: bool,
    dry_run: bool,
    allow_in_steam_library: bool,
    quiet: bool,
    want_json: bool,
    steam_user: String,
    steam_pass: Option<String>,
    steamcmd_exe: String,
    depotdownloader_exe: String,
    steam_home: String,
}

fn run_depots(matches: &ArgMatches) -> ExitCode {
    let mut a = DepotsArgs {
        app: String::new(),
        folder: String::new(),
        branch: String::new(),
        out: String::new(),
        source: String::new(),
        cellid: String::new(),
        depots: Vec::new(),
        manifests: Vec::new(),
        filelist: String::new(),
        language: String::new(),
        depot_ids: String::new(),
        skip_depot: String::new(),
        manifest_source: String::new(),
        max_threads: 0,
        max_downloads: 0,
        os: String::new(),
        osarch: String::new(),
        all_platforms: false,
        all_languages: false,
        all_archs: false,
        manifest_only: false,
        verify_all: false,
        branch_password: String::new(),
        beta_password: String::new(),
        package_token: String::new(),
        lancache: false,
        include_shared: false,
        include_language: false,
        validate: false,
        dry_run: false,
        allow_in_steam_library: false,
        quiet: false,
        want_json: false,
        steam_user: String::new(),
        steam_pass: None,
        steamcmd_exe: String::new(),
        depotdownloader_exe: String::new(),
        steam_home: String::new(),
    };
    let bool_flags = [
        "--json",
        "--quiet",
        "--include-shared",
        "--include-language",
        "--validate",
        "--dry-run",
        "--lancache",
        "--all-platforms",
        "--all-languages",
        "--all-archs",
        "--manifest-only",
        "--verify-all",
        "--allow-in-steam-library",
        "--login",
    ];
    let value_flags = [
        "--source",
        "--folder",
        "--branch",
        "--out",
        "--manifest-source",
        "--provider",
        "--os",
        "--osarch",
        "--max-running",
        "--max-threads",
        "--max-downloads",
        "--connections",
        "--depot",
        "--manifest",
        "--filelist",
        "--language",
        "--depot-ids",
        "--skip-depot",
        "--steam-user",
        "--steam-pass",
        "--steamcmd",
        "--depotdownloader",
        "--steam-home",
        "--cellid",
        "--config-vdf",
        "--branch-password",
        "--beta-password",
        "--package-token",
    ];
    let mut have_app = false;
    let mut iter = matches.get_many::<OsString>("args").into_iter().flatten();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            return help_for("depots");
        }
        if boolean_flag(&text, &bool_flags) {
            match text.split('=').next().unwrap_or("") {
                "--quiet" => a.quiet = true,
                "--json" => a.want_json = true,
                "--include-shared" => a.include_shared = true,
                "--include-language" => a.include_language = true,
                "--validate" => a.validate = true,
                "--dry-run" => a.dry_run = true,
                "--lancache" => a.lancache = true,
                "--all-platforms" => a.all_platforms = true,
                "--all-languages" => a.all_languages = true,
                "--all-archs" => a.all_archs = true,
                "--manifest-only" => a.manifest_only = true,
                "--verify-all" => a.verify_all = true,
                "--allow-in-steam-library" => a.allow_in_steam_library = true,
                _ => {}
            }
            continue;
        }
        if text.starts_with('-') {
            let name = text.split('=').next().unwrap_or("");
            let inline = text.split_once('=').map(|(_, v)| v.to_string());
            if !value_flags.contains(&name) {
                return arg_error("depots", &format!("unrecognized arguments: {text}"));
            }
            let Some(value) = (if let Some(v) = inline {
                Some(v)
            } else {
                iter.next().map(|v| v.to_string_lossy().to_string())
            }) else {
                return arg_error("depots", &format!("argument {name}: expected one argument"));
            };
            match name {
                "--source" => a.source = value,
                "--folder" => a.folder = value,
                "--branch" => a.branch = value,
                "--out" => a.out = value,
                "--manifest-source" => a.manifest_source = value,
                "--provider" => {
                    if !matches!(value.as_str(), "mirror" | "archive" | "cdn" | "auto") {
                        return arg_error(
                            "depots",
                            &format!(
                                "argument --provider: invalid choice: '{}' (choose from 'mirror', 'archive', 'cdn', 'auto')",
                                value
                            ),
                        );
                    }
                }
                "--os" => a.os = value,
                "--osarch" => a.osarch = value,
                "--max-threads" | "--max-downloads" | "--connections" | "--max-running" => {
                    let Some(n) = py_int(&value) else {
                        return arg_error(
                            "depots",
                            &format!("argument {name}: invalid int value: '{value}'"),
                        );
                    };
                    match name {
                        "--max-threads" => a.max_threads = n,
                        "--max-downloads" => a.max_downloads = n,
                        _ => {}
                    }
                }
                "--depot" => a.depots.push(value),
                "--manifest" => a.manifests.push(value),
                "--filelist" => a.filelist = value,
                "--language" => a.language = value,
                "--depot-ids" => a.depot_ids = value,
                "--skip-depot" => a.skip_depot = value,
                "--steam-user" => a.steam_user = value,
                "--steam-pass" => a.steam_pass = Some(value),
                "--steamcmd" => a.steamcmd_exe = value,
                "--depotdownloader" => a.depotdownloader_exe = value,
                "--steam-home" => a.steam_home = value,
                "--cellid" => a.cellid = value,
                "--branch-password" => a.branch_password = value,
                "--beta-password" => a.beta_password = value,
                "--package-token" => a.package_token = value,
                _ => {}
            }
            continue;
        }
        if have_app {
            return arg_error("depots", &format!("unrecognized arguments: {text}"));
        }
        have_app = true;
        a.app = text;
    }

    let Some(home) = home_dir() else {
        error("cannot determine the home directory");
        return ExitCode::from(1);
    };
    let root = if a.out.is_empty() {
        join_path(&home, "zakuro-depots")
    } else {
        norm_path(&expand_user(&a.out))
    };
    if let Some(code) = guard_root(&root, a.allow_in_steam_library) {
        return code;
    }
    let creds = credentials(&a.steam_user, a.steam_pass.as_deref());
    banner(a.quiet);
    logged_in(&creds, a.quiet);

    let raw_cell = a.cellid.trim();
    if !raw_cell.is_empty() && !raw_cell.chars().all(|c| c.is_ascii_digit()) {
        error(&format!(
            "--cellid must be a CDN cell number, not {}. Leave it out to use the cell Steam suggests, which is what a run reported in its log as 'Using Steam3 suggested CellID: N'.",
            py_repr(raw_cell)
        ));
        return ExitCode::from(1);
    }
    let branch = if a.branch.is_empty() {
        "public".to_string()
    } else {
        a.branch.clone()
    };

    let mut chosen: Vec<Value> = Vec::new();
    let mut manifest_files = serde_json::Map::new();
    let mut keys_path: Option<PathBuf> = None;
    let mut token = String::new();
    let mut info: Option<AppInfoView> = None;
    let appid: i64;
    let fallback_name: String;

    if !a.source.is_empty() {
        note(a.quiet, "reading the lua");
        let lua_expanded = expand_user(&a.source);
        let lua_display = norm_path(&lua_expanded);
        let lua_path = PathBuf::from(&lua_expanded);
        if !lua_path.is_file() {
            error(&format!("no such file: {lua_display}"));
            return ExitCode::from(1);
        }
        let parsed = match luatools_rs::port::read_lua(Value::String(lua_expanded.clone()), 0) {
            Ok(value) => value,
            Err(message) => {
                error(message.strip_prefix("SystemExit: ").unwrap_or(&message));
                return ExitCode::from(1);
            }
        };
        let attrs = parsed.get("attrs").cloned().unwrap_or(Value::Null);
        appid = as_i64(attrs.get("appid").unwrap_or(&Value::Null));
        if appid == 0 {
            error(&format!("{lua_display} names no app; nothing to fetch"));
            return ExitCode::from(1);
        }
        let depots_map = attrs
            .get("depots")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        if depots_map.is_empty() {
            let unpinned = attrs
                .get("unpinned")
                .and_then(Value::as_array)
                .map(|items| items.len())
                .unwrap_or(0);
            error(&format!(
                "{lua_display} pins no depot to a manifest. It has {unpinned} unpinned depot(s), which means the current build rather than a specific one -- use `zaku depots {appid}` for that."
            ));
            return ExitCode::from(1);
        }
        let mut pairs: Vec<(i64, i64)> = depots_map
            .iter()
            .filter_map(|(k, v)| Some((k.parse::<i64>().ok()?, as_i64(v))))
            .collect();
        pairs.sort_by_key(|(d, _)| *d);
        let lua_parent = lua_path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."));
        let manifest_source = if a.manifest_source.is_empty() {
            "auto".to_string()
        } else {
            a.manifest_source.clone()
        };
        for (index, (depot_id, manifest_id)) in pairs.iter().enumerate() {
            chosen.push(depot_marker(
                *depot_id,
                *manifest_id,
                &branch,
                index as i64,
                "(from a lua file)",
            ));
            let name = format!("{depot_id}_{manifest_id}.manifest");
            let beside = lua_parent.join(&name);
            if beside.is_file() {
                manifest_files.insert(
                    depot_id.to_string(),
                    Value::String(norm_path(&beside.to_string_lossy())),
                );
                continue;
            }
            let target = PathBuf::from(&root)
                .join(".zaku")
                .join("depotcache")
                .join(&name);
            note(
                a.quiet,
                &format!(
                    "no {name} beside the lua; fetching the manifest listing for depot {depot_id} manifest {manifest_id} rather than asking Steam for it, which needs an entitlement this session may not have"
                ),
            );
            let fetched = fetch_rs::port::fetch_manifest(
                *depot_id,
                *manifest_id,
                root.clone(),
                manifest_source.clone(),
                appid,
            );
            let (raw, where_from) = match fetched {
                Ok(value) => {
                    let tuple = value.get("$tuple").and_then(Value::as_array);
                    let raw: Option<Vec<u8>> = tuple
                        .and_then(|t| t.first())
                        .and_then(|v| v.get("$bytes"))
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(Value::as_u64)
                                .map(|n| n as u8)
                                .collect()
                        });
                    let where_from = tuple
                        .and_then(|t| t.get(1))
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_string();
                    (raw, where_from)
                }
                Err(_) => (None, String::new()),
            };
            let Some(raw) = raw else {
                warn(&format!(
                    "could not fetch the manifest listing for depot {depot_id} manifest {manifest_id} ({}); the download will have to ask Steam for it, which fails with HTTP 401 on a build this session does not own",
                    if where_from.is_empty() {
                        "no source answered"
                    } else {
                        &where_from
                    }
                ));
                continue;
            };
            if let Some(parent) = target.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            if let Err(exc) = std::fs::write(&target, &raw) {
                error(&format!("could not write {name}: {exc}"));
                return ExitCode::from(1);
            }
            note(
                a.quiet,
                &format!(
                    "manifest listing: {} bytes from {where_from}",
                    comma_u64(raw.len() as u64)
                ),
            );
            manifest_files.insert(
                depot_id.to_string(),
                Value::String(norm_path(&target.to_string_lossy())),
            );
        }
        let keys_map = attrs
            .get("keys")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let mut key_lines: Vec<String> = Vec::new();
        let mut keyed: Vec<(i64, String)> = Vec::new();
        for (depot, marker) in &keys_map {
            let Ok(depot_id) = depot.parse::<i64>() else {
                continue;
            };
            let key = marker_attrs(marker, "DepotKey")
                .map(|attrs| text_attr(attrs, "key"))
                .unwrap_or_default();
            if !key.is_empty() {
                keyed.push((depot_id, key));
            }
        }
        keyed.sort_by_key(|(d, _)| *d);
        for (depot_id, key) in keyed {
            key_lines.push(format!("{depot_id};{key}"));
        }
        if !key_lines.is_empty() {
            let target = lua_parent.join(format!("{appid}-depotkeys.txt"));
            match depotdownloader_rs::port::write_keys_file(target, key_lines) {
                Ok(path) => keys_path = Some(path),
                Err(message) => {
                    error(&message);
                    return ExitCode::from(1);
                }
            }
        } else {
            let hashes = attrs
                .get("hashes")
                .and_then(Value::as_object)
                .map(|m| m.len())
                .unwrap_or(0);
            if hashes > 0 {
                note(
                    a.quiet,
                    &format!(
                        "{hashes} hex value(s) in the lua are content hashes, not depot keys (the flag is 0, not 1), so no keys file is written"
                    ),
                );
            }
        }
        let tokens_map = attrs
            .get("tokens")
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        token = tokens_map
            .get(&appid.to_string())
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if token.is_empty() && !tokens_map.is_empty() {
            let mut ids: Vec<i64> = tokens_map
                .keys()
                .filter_map(|k| k.parse::<i64>().ok())
                .collect();
            ids.sort();
            let listed: Vec<String> = ids.iter().map(|i| i.to_string()).collect();
            warn(&format!(
                "the lua carries a token for app {}, not for {appid}; if this title needs one the download will fail",
                listed.join(", ")
            ));
        }
        fallback_name = format!("app {appid}");
    } else {
        if a.app.trim().is_empty() && a.folder.is_empty() {
            error(
                "cannot work out which app '' is. Pass a numeric app id, or --folder with a directory the game is in.",
            );
            return ExitCode::from(1);
        }
        rule(a.quiet, "resolving");
        let (resolved, _name) = match resolve_appid(a.app.trim(), &a.folder, a.quiet) {
            Ok(found) => found,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        appid = resolved;
        fallback_name = _name;
        rule(a.quiet, "app info");
        let value = match load_appinfo(appid, &a.steamcmd_exe, &a.steam_home, &creds, a.quiet) {
            Ok(value) => value,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let Some(view) = AppInfoView::from_value(&value) else {
            error("steamcmd returned no app info");
            return ExitCode::from(1);
        };
        if !view.branches.contains(&branch) {
            error(&format!(
                "app {appid} has no branch {}. It has: {}",
                py_repr(&branch),
                view.branches.join(", ")
            ));
            return ExitCode::from(1);
        }
        let markers: Vec<Value> = view.depots.iter().map(|d| d.to_marker()).collect();
        let plan = match depotdownloader_rs::port::build_plan(
            appid,
            markers,
            PathBuf::from(&root),
            Some(branch.clone()),
            a.include_shared,
            a.include_language,
            Some(int_list(&a.depot_ids)),
            Some(int_list(&a.skip_depot)),
        ) {
            Ok(plan) => plan,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let tuple = plan.get("$tuple").and_then(Value::as_array);
        chosen = tuple
            .and_then(|t| t.first())
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let skipped = tuple
            .and_then(|t| t.get(1))
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for reason in skipped {
            if let Some(text) = reason.as_str() {
                note(a.quiet, &format!("skipping {text}"));
            }
        }
        if chosen.is_empty() {
            error(&format!(
                "nothing to download for {appid} on branch {}. `zaku info {appid} --all` shows what it has.",
                py_repr(&branch)
            ));
            return ExitCode::from(1);
        }
        info = Some(view);
    }

    for pair in &a.depots {
        let (depot_id, manifest_id) = match parse_pair(pair, "--depot") {
            Ok(parsed) => parsed,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        chosen.push(depot_marker(
            depot_id,
            manifest_id,
            &branch,
            0,
            "(requested by hand)",
        ));
    }
    for pair in &a.manifests {
        let (depot_id, manifest_id) = match parse_pair(pair, "--manifest") {
            Ok(parsed) => parsed,
            Err(message) => {
                error(&message);
                return ExitCode::from(1);
            }
        };
        let mut replaced = false;
        for marker in chosen.iter_mut() {
            let matches_depot = marker_attrs(marker, "Depot")
                .map(|attrs| as_i64(attrs.get("depot_id").unwrap_or(&Value::Null)) == depot_id)
                .unwrap_or(false);
            if matches_depot {
                if let Some(obj) = marker.as_object_mut()
                    && let Some(Value::Object(attrs)) = obj.get_mut("attrs")
                {
                    attrs.insert("manifest_id".to_string(), Value::from(manifest_id));
                }
                replaced = true;
                break;
            }
        }
        if !replaced {
            chosen.push(depot_marker(
                depot_id,
                manifest_id,
                &branch,
                0,
                "(requested by hand)",
            ));
        }
    }

    let (installdir, info_name) = match info.as_ref() {
        Some(view) => (view.installdir.clone(), view.name.clone()),
        None => (String::new(), fallback_name.clone()),
    };
    let folder_name = match appinfo_rs::port::destination(
        Value::String(root.clone()),
        appid,
        installdir,
        info_name,
    ) {
        Ok(Value::String(folder)) => folder,
        _ => format!("app_{appid}"),
    };
    let dest = join_path(&root, &folder_name);
    let total: i64 = chosen.iter().map(depot_maxsize).sum();
    note(
        a.quiet,
        &format!(
            "{} depot(s), {branch} branch, about {}",
            chosen.len(),
            human(total)
        ),
    );
    if a.want_json {
        let mut sorted = chosen.clone();
        sorted.sort_by_key(|marker| {
            marker_attrs(marker, "Depot")
                .map(|attrs| as_i64(attrs.get("depot_id").unwrap_or(&Value::Null)))
                .unwrap_or(0)
        });
        let mut plan = serde_json::Map::new();
        plan.insert("appid".to_string(), Value::from(appid));
        plan.insert("branch".to_string(), Value::String(branch.clone()));
        plan.insert("dest".to_string(), Value::String(dest.clone()));
        plan.insert(
            "depots".to_string(),
            Value::Array(sorted.iter().map(depot_plan_dict).collect()),
        );
        plan.insert("estimated_bytes".to_string(), Value::from(total));
        let mut doc = serde_json::Map::new();
        doc.insert("plan".to_string(), Value::Object(plan));
        let mut text = String::new();
        py_json(&Value::Object(doc), 2, 0, &mut text);
        out_text(&text);
    }
    if a.dry_run {
        note(a.quiet, "--dry-run: stopping before the download");
        return ExitCode::SUCCESS;
    }
    if let Err(message) = free_space_check(&dest, total, a.quiet) {
        error(&message);
        return ExitCode::from(1);
    }

    let mut threads = a.max_threads;
    let downloads = a.max_downloads;
    if threads > 0 && downloads > 0 && threads != downloads {
        warn(&format!(
            "--max-threads {threads} and --max-downloads {downloads} are the same setting; using --max-threads {threads}"
        ));
    }
    if threads == 0 {
        threads = downloads;
    }
    let mut extra: Vec<String> = Vec::new();
    if !a.os.is_empty() {
        extra.push("-os".to_string());
        extra.push(a.os.clone());
    }
    if !a.osarch.is_empty() {
        extra.push("-osarch".to_string());
        extra.push(a.osarch.clone());
    }
    for (flag, on) in [
        ("-all-platforms", a.all_platforms),
        ("-all-languages", a.all_languages),
        ("-all-archs", a.all_archs),
        ("-manifest-only", a.manifest_only),
        ("-verify-all", a.verify_all),
    ] {
        if on {
            extra.push(flag.to_string());
        }
    }
    if !a.branch_password.is_empty() {
        extra.push("-branchpassword".to_string());
        extra.push(a.branch_password.clone());
    }
    if !a.beta_password.is_empty() {
        extra.push("-betapassword".to_string());
        extra.push(a.beta_password.clone());
    }
    if !raw_cell.is_empty() {
        extra.push("-cellid".to_string());
        extra.push(raw_cell.to_string());
    }
    if a.lancache {
        extra.push("-use-lancache".to_string());
    }
    if !a.package_token.is_empty() {
        extra.push("-packagetoken".to_string());
        extra.push(a.package_token.clone());
    }
    let exe = if a.depotdownloader_exe.is_empty() {
        None
    } else {
        Some(vec![expand_user(&a.depotdownloader_exe)])
    };
    let manifest_eval = if manifest_files.is_empty() {
        None
    } else {
        Some(Value::Object(manifest_files))
    };
    let log_to = join_path(&join_path(&root, "logs"), &format!("depots-{appid}.log"));
    note(a.quiet, "downloading");
    let result = match depotdownloader_rs::port::download(
        appid,
        chosen.clone(),
        PathBuf::from(&dest),
        depotdownloader_rs::port::DownloadOptions {
            branch: branch.clone(),
            exe,
            max_threads: threads,
            validate: a.validate,
            filelist: a.filelist.clone(),
            language: a.language.clone(),
            log_to,
            estimate: total,
            manifest_files: manifest_eval,
            keys_file: keys_path,
            app_token: token.clone(),
            extra,
        },
        None,
        None,
    ) {
        Ok(result) => result,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    if !result.ok {
        if !result.refused.is_empty() {
            error(&format!("refused: {}", result.refused));
        } else {
            error(&format!("DepotDownloader exited {}", result.code));
        }
        let lines: Vec<&str> = result.tail.lines().collect();
        let start = lines.len().saturating_sub(8);
        for line in &lines[start..] {
            note(a.quiet, &format!("  {line}"));
        }
        if a.want_json {
            let mut text = String::new();
            py_json(&result.to_dict(), 2, 0, &mut text);
            out_text(&text);
        }
        return ExitCode::from(1);
    }
    note(
        a.quiet,
        &format!("done: {} in {dest}", human(result.bytes_on_disk)),
    );
    if a.want_json {
        let mut text = String::new();
        py_json(&result.to_dict(), 2, 0, &mut text);
        out_text(&text);
    }
    ExitCode::SUCCESS
}

fn boolean_flag(text: &str, bool_flags: &[&str]) -> bool {
    let name = text.split('=').next().unwrap_or("");
    bool_flags.contains(&name)
}
