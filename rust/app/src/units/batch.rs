//! `zaku batch`: run a list of apps through a small worker pool (port of
//! `batch.py` and `cmd_batch` in `zakuro_cli.py`).

use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use clap::ArgMatches;
use serde_json::{Map, Value, json};

use super::appinfo::{
    AppInfoView, arg_error, credentials, effective_home, help_for, human, load_appinfo,
    resolve_appid,
};
use super::common::{
    banner, env_str, err_line, error, expand_user, home_dir, join_path, norm_path, note, out_text,
    py_json, rule, warn,
};

const STATE_QUEUED: &str = "queued";
const STATE_RUNNING: &str = "running";
const STATE_DONE: &str = "done";
const STATE_FAILED: &str = "failed";
const STATE_CANCELLED: &str = "cancelled";
const STATE_WIDTH: usize = 9;
const FAILURE_LOG_LINES: usize = 12;
const MAX_LOG_LINES: usize = 500;
const REDRAW_INTERVAL: Duration = Duration::from_millis(120);

fn take_value<'a, I: Iterator<Item = &'a OsString>>(
    iter: &mut I,
    inline: Option<String>,
) -> Option<String> {
    if let Some(v) = inline {
        return Some(v);
    }
    iter.next().map(|v| v.to_string_lossy().to_string())
}

fn parse_int(value: &str, flag: &str) -> Result<i64, ExitCode> {
    value.trim().parse::<i64>().map_err(|_| {
        arg_error(
            "batch",
            &format!("argument {flag}: invalid int value: '{value}'"),
        )
    })
}

struct BatchArgs {
    list: String,
    via: String,
    branch: String,
    folder: String,
    out: String,
    include_shared: bool,
    validate: bool,
    dry_run: bool,
    max_threads: i64,
    max_downloads: i64,
    max_running: Option<i64>,
    fix: bool,
    api_emulator: bool,
    steamless: bool,
    game_fixes: bool,
    json: bool,
    quiet: bool,
    steam_user: String,
    steam_pass: Option<String>,
    steamcmd: String,
    depotdownloader: String,
    steam_home: String,
    allow_in_steam_library: bool,
    os: String,
    osarch: String,
    all_platforms: bool,
    all_languages: bool,
    all_archs: bool,
    manifest_only: bool,
    verify_all: bool,
    branch_password: String,
    beta_password: String,
    cellid: String,
    lancache: bool,
    package_token: String,
}

fn parse_args(matches: &ArgMatches) -> Result<BatchArgs, ExitCode> {
    let mut positionals: Vec<String> = Vec::new();
    let mut a = BatchArgs {
        list: String::new(),
        via: "depots".into(),
        branch: String::new(),
        folder: String::new(),
        out: String::new(),
        include_shared: false,
        validate: false,
        dry_run: false,
        max_threads: 0,
        max_downloads: 0,
        max_running: None,
        fix: false,
        api_emulator: false,
        steamless: false,
        game_fixes: false,
        json: false,
        quiet: false,
        steam_user: String::new(),
        steam_pass: None,
        steamcmd: String::new(),
        depotdownloader: String::new(),
        steam_home: String::new(),
        allow_in_steam_library: false,
        os: String::new(),
        osarch: String::new(),
        all_platforms: false,
        all_languages: false,
        all_archs: false,
        manifest_only: false,
        verify_all: false,
        branch_password: String::new(),
        beta_password: String::new(),
        cellid: String::new(),
        lancache: false,
        package_token: String::new(),
    };

    let mut iter = matches.get_many::<OsString>("args").into_iter().flatten();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            return Err(help_for("batch"));
        }
        if text.starts_with('-') && text != "-" {
            let name = text.split('=').next().unwrap_or("");
            let inline = text.split_once('=').map(|(_, v)| v.to_string());
            let mut value = |flag: &str| -> Result<String, ExitCode> {
                take_value(&mut iter, inline.clone()).ok_or_else(|| {
                    arg_error("batch", &format!("argument {flag}: expected one argument"))
                })
            };
            match name {
                "--quiet" => a.quiet = true,
                "--dry-run" => a.dry_run = true,
                "--json" => a.json = true,
                "--include-shared" => a.include_shared = true,
                "--validate" => a.validate = true,
                "--fix" => a.fix = true,
                "--api-emulator" => a.api_emulator = true,
                "--steamless" => a.steamless = true,
                "--game-fixes" => a.game_fixes = true,
                "--allow-in-steam-library" => a.allow_in_steam_library = true,
                "--lancache" => a.lancache = true,
                "--all-platforms" => a.all_platforms = true,
                "--all-languages" => a.all_languages = true,
                "--all-archs" => a.all_archs = true,
                "--manifest-only" => a.manifest_only = true,
                "--verify-all" => a.verify_all = true,
                "--via" => a.via = value("--via")?,
                "--branch" => a.branch = value("--branch")?,
                "--folder" => a.folder = value("--folder")?,
                "--out" => a.out = value("--out")?,
                "--cellid" => a.cellid = value("--cellid")?,
                "--os" => a.os = value("--os")?,
                "--osarch" => a.osarch = value("--osarch")?,
                "--branch-password" => a.branch_password = value("--branch-password")?,
                "--beta-password" => a.beta_password = value("--beta-password")?,
                "--package-token" => a.package_token = value("--package-token")?,
                "--steam-user" => a.steam_user = value("--steam-user")?,
                "--steam-pass" => a.steam_pass = Some(value("--steam-pass")?),
                "--steamcmd" => a.steamcmd = value("--steamcmd")?,
                "--depotdownloader" => a.depotdownloader = value("--depotdownloader")?,
                "--steam-home" => a.steam_home = value("--steam-home")?,
                "--max-running" => {
                    let v = value("--max-running")?;
                    a.max_running = Some(parse_int(&v, "--max-running")?);
                }
                "--max-threads" => {
                    let v = value("--max-threads")?;
                    a.max_threads = parse_int(&v, "--max-threads")?;
                }
                "--max-downloads" => {
                    let v = value("--max-downloads")?;
                    a.max_downloads = parse_int(&v, "--max-downloads")?;
                }
                "--manifest-source" | "--provider" | "--connections" | "--depotkey"
                | "--keys-file" | "--entitlement" | "--steam-root" | "--library" => {
                    let _ = value(name)?;
                }
                _ => {
                    return Err(arg_error(
                        "batch",
                        &format!("unrecognized arguments: {text}"),
                    ));
                }
            }
            continue;
        }
        if positionals.len() >= 2 {
            return Err(arg_error(
                "batch",
                &format!("unrecognized arguments: {text}"),
            ));
        }
        positionals.push(text);
    }

    // `zaku batch list` or `zaku batch <app> list`; the optional leading app
    // is legacy and unused, exactly as in the Python parser.
    a.list = match positionals.len() {
        0 => String::new(),
        1 => positionals.remove(0),
        _ => positionals.remove(1),
    };
    if a.list.is_empty() {
        return Err(arg_error(
            "batch",
            "the following arguments are required: list",
        ));
    }
    if !matches!(a.via.as_str(), "depots" | "app") {
        return Err(arg_error(
            "batch",
            &format!(
                "argument --via: invalid choice: '{}' (choose from 'depots', 'app')",
                a.via
            ),
        ));
    }
    Ok(a)
}

fn guard_root(root: &str, allow: bool) -> Option<ExitCode> {
    if allow {
        return None;
    }
    let path = Path::new(root);
    let (dest, library) = crate::web::state::guard_destination(path, "download")?;
    let dest_text = norm_path(dest);
    let lib_text = norm_path(&library.to_string_lossy());
    error(&format!(
        "{dest_text} is inside the Steam library at {lib_text}. This tool writes downloads, not installs, and putting one there makes Steam's view of the library and the disk disagree. Point --out somewhere else -- a plain empty directory is fine. If you know the existing library is not managed by Steam and you want the game beside it anyway, pass --allow-in-steam-library; nothing is written inside steamapps/ either way."
    ));
    Some(ExitCode::from(1))
}

fn depots_extra_flags(a: &BatchArgs) -> Vec<String> {
    let mut extra: Vec<String> = Vec::new();
    if !a.os.is_empty() {
        extra.push("-os".into());
        extra.push(a.os.clone());
    }
    if !a.osarch.is_empty() {
        extra.push("-osarch".into());
        extra.push(a.osarch.clone());
    }
    if a.all_platforms {
        extra.push("-all-platforms".into());
    }
    if a.all_languages {
        extra.push("-all-languages".into());
    }
    if a.all_archs {
        extra.push("-all-archs".into());
    }
    if a.manifest_only {
        extra.push("-manifest-only".into());
    }
    if a.verify_all {
        extra.push("-verify-all".into());
    }
    if !a.branch_password.is_empty() {
        extra.push("-branchpassword".into());
        extra.push(a.branch_password.clone());
    }
    if !a.beta_password.is_empty() {
        extra.push("-betapassword".into());
        extra.push(a.beta_password.clone());
    }
    if !a.cellid.is_empty() {
        extra.push("-cellid".into());
        extra.push(a.cellid.clone());
    }
    if a.lancache {
        extra.push("-use-lancache".into());
    }
    if !a.package_token.is_empty() {
        extra.push("-packagetoken".into());
        extra.push(a.package_token.clone());
    }
    extra
}

struct Options {
    via: String,
    branch: String,
    root: String,
    folder: String,
    include_shared: bool,
    validate: bool,
    max_threads: i64,
    extra: Vec<String>,
    dry_run: bool,
    steamcmd_exe: String,
    depotdownloader_exe: String,
    steam_home: String,
    quiet: bool,
    fix: bool,
    api_emulator: bool,
    steamless: bool,
    game_fixes: bool,
}

struct Inner {
    state: String,
    phase: String,
    done: i64,
    total: i64,
    result: String,
    error: String,
    seconds: f64,
    appid: i64,
    payload: Map<String, Value>,
    log: Vec<String>,
}

struct Job {
    id: usize,
    title: String,
    inner: Mutex<Inner>,
}

impl Job {
    fn new(id: usize, title: String) -> Self {
        Self {
            id,
            title,
            inner: Mutex::new(Inner {
                state: STATE_QUEUED.into(),
                phase: String::new(),
                done: 0,
                total: 0,
                result: String::new(),
                error: String::new(),
                seconds: 0.0,
                appid: 0,
                payload: Map::new(),
                log: Vec::new(),
            }),
        }
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_state(&self, state: &str) {
        self.lock().state = state.to_string();
    }

    fn set_phase(&self, phase: &str) {
        let mut inner = self.lock();
        inner.phase = phase.to_string();
    }

    fn set_progress(&self, done: i64, total: i64) {
        let mut inner = self.lock();
        inner.done = done;
        if total > 0 {
            inner.total = total;
        }
    }

    fn payload_set(&self, key: &str, value: Value) {
        self.lock().payload.insert(key.to_string(), value);
    }

    fn payload_str(&self, key: &str) -> String {
        match self.lock().payload.get(key) {
            Some(Value::String(text)) => text.clone(),
            _ => String::new(),
        }
    }

    fn payload_value(&self, key: &str) -> Value {
        self.lock().payload.get(key).cloned().unwrap_or(Value::Null)
    }

    fn append(&self, line: String) {
        let mut inner = self.lock();
        inner.log.push(line);
        if inner.log.len() > MAX_LOG_LINES {
            let cut = inner.log.len() / 2;
            inner.log.drain(..cut);
        }
    }

    fn note(&self, message: &str) {
        self.append(format!("  .. {message}"));
    }

    fn warn(&self, message: &str) {
        self.append(format!("  !! {message}"));
    }
}

fn marker_attrs(value: &Value) -> Option<&Map<String, Value>> {
    value.get("attrs").and_then(Value::as_object)
}

fn value_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn value_bool(value: Option<&Value>, default: bool) -> bool {
    match value {
        Some(Value::Bool(b)) => *b,
        Some(Value::Null) | None => default,
        Some(other) => other.as_bool().unwrap_or(default),
    }
}

fn quickly_strip(message: &str) -> String {
    message
        .strip_prefix("SystemExit: ")
        .unwrap_or(message)
        .to_string()
}

fn depot_maxsize(depot: &Value) -> i64 {
    let attrs = marker_attrs(depot);
    let holder = attrs.unwrap_or_else(|| depot.as_object().expect("depot value is an object"));
    holder.get("maxsize").and_then(Value::as_i64).unwrap_or(0)
}

fn free_space_for(dest: &str, needed: i64) -> Result<(), String> {
    if needed <= 0 {
        return Ok(());
    }
    let Some(free) = steamcmd_rs::port::free_bytes(Path::new(dest)) else {
        return Ok(());
    };
    if free < needed {
        return Err(format!(
            "{dest} has {} free and this wants about {}",
            human(free),
            human(needed)
        ));
    }
    Ok(())
}

fn fix_label(item: &Value) -> String {
    let title = gamefixes_rs::port::fix_str(item, "title");
    if !title.is_empty() {
        return title;
    }
    let id = gamefixes_rs::port::fix_str(item, "id");
    id.chars().take(8).collect()
}

fn fix_options_value(options: &Options, appid: i64) -> Value {
    let mut attrs = Map::new();
    attrs.insert("api_emulator".into(), json!(options.api_emulator));
    attrs.insert("steamless".into(), json!(options.steamless));
    attrs.insert("drm".into(), json!("steamless"));
    attrs.insert("restore".into(), json!(false));
    attrs.insert("dry_run".into(), json!(false));
    attrs.insert("gbe_dir".into(), json!(""));
    attrs.insert("engine_dir".into(), json!(""));
    attrs.insert("zakuro_dir".into(), json!(env_str("ZAKURO_DIR")));
    attrs.insert("force".into(), json!(false));
    attrs.insert("appid".into(), json!(appid));
    attrs.insert("force_interfaces".into(), json!(false));
    attrs.insert("check_engines".into(), json!(true));
    json!({"$object": "Options", "attrs": Value::Object(attrs)})
}

fn work_depots(
    job: &Arc<Job>,
    options: &Options,
    info: &AppInfoView,
    raw_depots: &[Value],
    started: Instant,
) -> Result<String, String> {
    let branch = if options.branch.is_empty() {
        "public".to_string()
    } else {
        options.branch.clone()
    };
    if !info.branches.iter().any(|b| b == &branch) {
        return Err(format!(
            "app {} has no branch '{}'. It has: {}",
            info.appid,
            branch,
            info.branches.join(", ")
        ));
    }

    let plan = depotdownloader_rs::port::build_plan(
        info.appid,
        raw_depots.to_vec(),
        PathBuf::from(&options.root),
        Some(branch.clone()),
        options.include_shared,
        false,
        None,
        None,
    )?;
    let tuple = plan
        .get("$tuple")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let chosen = tuple
        .first()
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let skipped = tuple
        .get(1)
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for reason in &skipped {
        job.append(format!("  skipping {}", value_text(Some(reason))));
    }
    if chosen.is_empty() {
        return Err(format!(
            "nothing to download for {} on branch '{}'. `zaku info {} --all` shows what it has.",
            info.appid, branch, info.appid
        ));
    }

    let folder = appinfo_rs::port::destination(
        Value::String(options.root.clone()),
        info.appid,
        info.installdir.clone(),
        info.name.clone(),
    )?;
    let folder = value_text(Some(&folder));
    let dest = join_path(&options.root, &folder);
    let total: i64 = chosen.iter().map(depot_maxsize).sum();
    job.set_progress(0, total);
    job.set_phase(&format!("{} depot(s) on {branch}", chosen.len()));

    if options.dry_run {
        return Ok(format!(
            "would fetch {} depot(s), about {}",
            chosen.len(),
            human(total)
        ));
    }

    free_space_for(&dest, total)?;

    let exe = if options.depotdownloader_exe.is_empty() {
        None
    } else {
        Some(vec![expand_user(&options.depotdownloader_exe)])
    };
    let log_to = join_path(
        &join_path(&options.root, "logs"),
        &format!("depots-{}.log", info.appid),
    );
    let progress_job = Arc::clone(job);
    let mut report = move |size: i64| {
        progress_job.set_progress(size, total);
    };
    let result = depotdownloader_rs::port::download(
        info.appid,
        chosen,
        PathBuf::from(&dest),
        depotdownloader_rs::port::DownloadOptions {
            branch: branch.clone(),
            exe,
            max_threads: options.max_threads,
            validate: options.validate,
            filelist: String::new(),
            language: String::new(),
            log_to,
            estimate: total,
            manifest_files: None,
            keys_file: None,
            app_token: String::new(),
            extra: options.extra.clone(),
        },
        None,
        Some(&mut report),
    )?;

    job.payload_set(
        "depots",
        Value::Array(result.depots.iter().map(|d| Value::from(*d)).collect()),
    );
    job.payload_set("dest", Value::String(dest.clone()));
    let denominator = if total > 0 {
        total
    } else {
        result.bytes_on_disk
    };
    job.set_progress(result.bytes_on_disk, denominator);

    if result.cancelled {
        return Ok(String::new());
    }
    if !result.ok {
        return Err(if !result.refused.is_empty() {
            result.refused.clone()
        } else {
            format!("DepotDownloader exited {}", result.code)
        });
    }
    Ok(format!(
        "{} depot(s), {} in {:.0}s",
        result.depots.len(),
        human(result.bytes_on_disk),
        started.elapsed().as_secs_f64()
    ))
}

fn work_app(
    job: &Arc<Job>,
    options: &Options,
    creds: &steamcmd_rs::port::Credentials,
    info: &AppInfoView,
    started: Instant,
) -> Result<String, String> {
    let appid = job.lock().appid;
    let payload_name = job.payload_str("name");
    let name = if !info.name.is_empty() {
        info.name.clone()
    } else {
        payload_name
    };
    let folder = appinfo_rs::port::destination(
        Value::String(options.root.clone()),
        appid,
        info.installdir.clone(),
        name,
    )?;
    let folder = value_text(Some(&folder));
    let dest = join_path(&options.root, &folder);
    job.set_phase("app_update");
    job.payload_set("dest", Value::String(dest.clone()));

    if options.dry_run {
        return Ok(format!("would app_update {appid} into {folder}"));
    }

    free_space_for(&dest, info.total_size(None))?;

    let exe_path = if options.steamcmd_exe.is_empty() {
        None
    } else {
        Some(PathBuf::from(expand_user(&options.steamcmd_exe)))
    };
    let home = effective_home(&options.steam_home);
    let log_to = join_path(
        &join_path(&options.root, "logs"),
        &format!("app-{appid}.log"),
    );
    let progress_job = Arc::clone(job);
    let report_fn: steamcmd_rs::port::ReportFn = Arc::new(Mutex::new(move |size: i64| {
        let total = progress_job.lock().total;
        progress_job.set_progress(size, total);
    }));
    let result = steamcmd_rs::port::app_update(
        appid,
        Path::new(&dest),
        steamcmd_rs::port::UpdateOptions {
            branch: &options.branch,
            validate: options.validate,
            creds: Some(creds),
            exe: exe_path.as_deref(),
            home: &home,
            log_to: &log_to,
            cancel: None,
            report: Some(report_fn),
        },
    )
    .map_err(|err| err.message().to_string())?;

    job.set_progress(result.bytes_on_disk, result.bytes_on_disk);
    if result.cancelled {
        return Ok(String::new());
    }
    if !result.ok {
        return Err(if !result.refused.is_empty() {
            result.refused.clone()
        } else {
            format!("steamcmd exited {}", result.code)
        });
    }
    Ok(format!(
        "{} in {:.0}s",
        human(result.bytes_on_disk),
        started.elapsed().as_secs_f64()
    ))
}

fn chain_fix(job: &Arc<Job>, options: &Options, download_line: String) -> String {
    if !options.fix {
        return chain_fixes(job, options, None, download_line);
    }
    let dest = job.payload_str("dest");
    if dest.is_empty() {
        return chain_fixes(job, options, None, download_line);
    }
    job.set_phase("patching");
    let appid = job.lock().appid;
    let fix_options = fix_options_value(options, appid);
    let outcome = fix_rs::port::many(
        vec![Value::String(dest)],
        Some(fix_options.clone()),
        None,
        1,
        None,
    );
    let outcome = match outcome {
        Ok(value) => value,
        Err(message) => {
            job.payload_set("fix_state", Value::String("failed".into()));
            job.payload_set("fix_reason", Value::String(message));
            return chain_fixes(
                job,
                options,
                Some(fix_options),
                format!("{download_line}; patching failed"),
            );
        }
    };
    let first = match &outcome {
        Value::Array(items) => items.first().cloned().unwrap_or(Value::Null),
        other => other.clone(),
    };
    let attrs = marker_attrs(&first).cloned().unwrap_or_default();
    let state = value_text(attrs.get("state"));
    let detail = value_text(attrs.get("detail"));
    let reason = value_text(attrs.get("reason"));
    let detected = value_text(attrs.get("detected"));
    let unpacked = attrs
        .get("unpacked")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let emulated = attrs
        .get("emulated")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    job.payload_set("fix_state", Value::String(state));
    job.payload_set("fix_detail", Value::String(detail.clone()));
    job.payload_set("fix_reason", Value::String(reason.clone()));
    job.payload_set("detected", Value::String(detected));
    job.payload_set("unpacked", Value::Array(unpacked));
    job.payload_set("emulated", Value::Array(emulated));
    if !value_bool(attrs.get("ok"), true) {
        return format!("{download_line}; patching did not finish ({reason})");
    }
    let phrase = if detail.is_empty() {
        "nothing to patch".to_string()
    } else {
        detail
    };
    chain_fixes(
        job,
        options,
        Some(fix_options),
        format!("{download_line}; {phrase}"),
    )
}

fn chain_fixes(
    job: &Arc<Job>,
    options: &Options,
    fix_options: Option<Value>,
    line: String,
) -> String {
    if !options.game_fixes {
        return line;
    }
    let available = match job.payload_value("fixes") {
        Value::Array(items) => items,
        _ => Vec::new(),
    };
    if available.is_empty() {
        return line;
    }
    let dest = job.payload_str("dest");
    if dest.is_empty() {
        return line;
    }
    let fix_appid = fix_options
        .as_ref()
        .and_then(|value| value.get("attrs"))
        .and_then(|attrs| attrs.get("appid"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let token = super::fixrecord::lua_token();
    let mut done: Vec<(String, String)> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    for item in &available {
        let label = fix_label(item);
        if !gamefixes_rs::port::fix_has_slot(item, "fix") {
            skipped.push(format!("{label} (no fix slot)"));
            continue;
        }
        let outcome = fixapply_rs::port::from_download(
            Value::String(dest.clone()),
            item.clone(),
            fix_appid,
            Value::Null,
            token.clone(),
            Value::Null,
            String::new(),
        );
        let outcome = match outcome {
            Ok(value) => value,
            Err(message) => {
                job.payload_set("fixes_reason", Value::String(message));
                return format!("{line}; no fix applied");
            }
        };
        let attrs = marker_attrs(&outcome).cloned().unwrap_or_default();
        let ok = value_bool(attrs.get("ok"), false);
        let detail = value_text(attrs.get("detail"));
        let reason = value_text(attrs.get("reason"));
        if ok {
            done.push((
                gamefixes_rs::port::fix_str(item, "id"),
                format!("{label}: {detail}"),
            ));
        } else {
            skipped.push(format!("{label}: {reason}"));
        }
    }
    for (_, line) in &done {
        job.note(&format!("  fix applied -- {line}"));
    }
    for item in &skipped {
        job.warn(&format!("  fix not applied -- {item}"));
    }
    if done.is_empty() {
        job.payload_set("fixes_applied", Value::Array(Vec::new()));
        let has_reason = job.lock().payload.contains_key("fixes_reason");
        if !has_reason {
            job.payload_set("fixes_reason", Value::String("no fix applied".into()));
        }
        return format!("{line}; no fix applied");
    }
    let applied: Vec<Value> = done
        .iter()
        .map(|(id, _)| Value::String(id.clone()))
        .collect();
    job.payload_set("fixes_applied", Value::Array(applied));
    let phrase = format!(
        "{} fix(es) applied: {}",
        done.len(),
        done.iter()
            .map(|(_, line)| line.as_str())
            .collect::<Vec<_>>()
            .join("; ")
    );
    format!("{line}; {phrase}")
}

fn work(
    job: &Arc<Job>,
    options: &Options,
    creds: &steamcmd_rs::port::Credentials,
) -> Result<String, String> {
    let started = Instant::now();
    let app = job.title.clone();
    let (appid, name) =
        resolve_appid(&app, &options.folder, options.quiet).map_err(|e| quickly_strip(&e))?;
    if appid == 0 {
        return Err(format!(
            "'{app}' does not resolve to an app id. Pass a numeric id, or give the game name the store knows it by."
        ));
    }
    job.lock().appid = appid;
    job.payload_set("name", Value::String(name.clone()));
    job.set_phase("app info");

    match gamefixes_rs::port::fixes(&appid.to_string()) {
        Err(message) => {
            job.payload_set("fixes", Value::Array(Vec::new()));
            job.payload_set("fixes_reason", Value::String(message.clone()));
            job.note(&format!("{appid}: could not ask about fixes ({message})"));
        }
        Ok(found) => {
            let count = found.len();
            job.payload_set("fixes", Value::Array(found));
            if count > 0 {
                job.payload_set("fixes_found", Value::from(count));
                job.note(&format!("{appid}: {count} published fix(es)"));
            }
        }
    }

    let info_value = load_appinfo(
        appid,
        &options.steamcmd_exe,
        &options.steam_home,
        creds,
        options.quiet,
    )
    .map_err(|e| quickly_strip(&e))?;
    let mut info = AppInfoView::from_value(&info_value)
        .ok_or_else(|| "steamcmd returned no app info".to_string())?;
    if !name.is_empty() && info.name.is_empty() {
        info.name = name;
    }
    let raw_depots: Vec<Value> = info_value
        .get("attrs")
        .and_then(|attrs| attrs.get("depots"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();

    let line = if options.via == "depots" {
        work_depots(job, options, &info, &raw_depots, started)?
    } else {
        work_app(job, options, creds, &info, started)?
    };
    let line = chain_fix(job, options, line);
    let mut inner = job.lock();
    inner.seconds = started.elapsed().as_secs_f64();
    Ok(line)
}

fn run_job(job: &Arc<Job>, options: &Options, creds: &steamcmd_rs::port::Credentials) {
    job.set_state(STATE_RUNNING);
    let sink_job = Arc::clone(job);
    let _sink = super::common::using_sink(Box::new(move |line: &str| {
        sink_job.append(line.to_string());
    }));
    match work(job, options, creds) {
        Ok(line) => {
            let mut inner = job.lock();
            inner.state = STATE_DONE.into();
            inner.result = line;
        }
        Err(message) => {
            let mut inner = job.lock();
            inner.state = STATE_FAILED.into();
            let text = message.trim();
            inner.error = if text.is_empty() {
                "stopped with no message".to_string()
            } else {
                text.to_string()
            };
            let error = inner.error.clone();
            inner.log.push(error);
            if inner.log.len() > MAX_LOG_LINES {
                let cut = inner.log.len() / 2;
                inner.log.drain(..cut);
            }
        }
    }
}

// ---------------------------------------------------------------- rendering

fn bar(fraction: f64, width: usize) -> String {
    if fraction < 0.0 {
        let spin = ['|', '/', '-', '\\'];
        let index = ((unix_now() * 8.0) as i64).rem_euclid(4) as usize;
        let ch = spin[index].to_string();
        let pad = width.saturating_sub(1) / 2;
        let right = width.saturating_sub(1) - pad;
        return format!("{}{}{}", " ".repeat(pad), ch, " ".repeat(right));
    }
    let clamped = fraction.clamp(0.0, 1.0);
    let filled = (clamped * width as f64) as usize;
    format!("{}{}", "#".repeat(filled), "-".repeat(width - filled))
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn job_fraction(inner: &Inner) -> f64 {
    match inner.state.as_str() {
        STATE_DONE => 1.0,
        STATE_FAILED | STATE_CANCELLED => {
            if inner.phase.contains("download") && inner.total > 0 && inner.done > 0 {
                (inner.done as f64 / inner.total as f64).clamp(0.0, 0.99)
            } else {
                0.04
            }
        }
        STATE_RUNNING => {
            if inner.phase.contains("download") && inner.total > 0 {
                (inner.done as f64 / inner.total as f64).clamp(0.04, 0.99)
            } else {
                0.04
            }
        }
        _ => 0.0,
    }
}

fn job_title(job: &Job, inner: &Inner) -> String {
    let name = match inner.payload.get("name") {
        Some(Value::String(text)) if !text.is_empty() => text.clone(),
        _ => String::new(),
    };
    (if name.is_empty() {
        job.title.clone()
    } else {
        name
    })
    .chars()
    .take(32)
    .collect()
}

fn job_detail(inner: &Inner) -> String {
    match inner.state.as_str() {
        STATE_RUNNING => {
            let phase = if inner.phase.is_empty() {
                "working"
            } else {
                inner.phase.as_str()
            };
            if inner.total > 0 {
                format!("{phase}  {}/{}", human(inner.done), human(inner.total))
            } else {
                format!("{phase}  {}", human(inner.done))
            }
        }
        STATE_DONE => {
            if inner.result.is_empty() {
                "done".to_string()
            } else {
                inner.result.clone()
            }
        }
        STATE_FAILED => {
            let err = if inner.error.is_empty() {
                "failed"
            } else {
                inner.error.as_str()
            };
            err.chars().take(80).collect()
        }
        STATE_CANCELLED => "stopped".to_string(),
        _ => inner.phase.clone(),
    }
}

struct Snapshot {
    state: String,
    phase: String,
    fraction: f64,
    title: String,
    detail: String,
}

fn snapshot_all(jobs: &[Arc<Job>]) -> Vec<Snapshot> {
    jobs.iter()
        .map(|job| {
            let inner = job.lock();
            Snapshot {
                state: inner.state.clone(),
                phase: inner.phase.clone(),
                fraction: job_fraction(&inner),
                title: job_title(job, &inner),
                detail: job_detail(&inner),
            }
        })
        .collect()
}

fn render_table(rows: &[Snapshot]) -> String {
    let lines: Vec<String> = rows
        .iter()
        .map(|row| {
            let state: String = row.state.chars().take(STATE_WIDTH).collect();
            format!(
                "  {state:<STATE_WIDTH$}  {}  {}  {}",
                bar(row.fraction, 18),
                row.title,
                row.detail
            )
        })
        .collect();
    let done = rows
        .iter()
        .filter(|r| r.state != STATE_QUEUED && r.state != STATE_RUNNING)
        .count();
    let header = format!("  {done}/{} finished", rows.len());
    let mut all = vec![header];
    all.extend(lines);
    all.join("\n")
}

struct Display {
    tty: bool,
    painted: usize,
    seen: HashMap<usize, String>,
}

impl Display {
    fn new() -> Self {
        Self {
            tty: std::io::stderr().is_terminal(),
            painted: 0,
            seen: HashMap::new(),
        }
    }

    fn update(&mut self, jobs: &[Arc<Job>]) {
        let rows = snapshot_all(jobs);
        if self.tty {
            let block = render_table(&rows);
            let pad_len = self.painted.saturating_sub(block.len()) + 1;
            let pad = if self.painted > 0 {
                " ".repeat(pad_len)
            } else {
                String::new()
            };
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r{block}{pad}");
            let _ = err.flush();
            self.painted = block.matches('\n').count() + 1;
        } else {
            let mut out = String::new();
            for (job, row) in jobs.iter().zip(rows.iter()) {
                let key = format!("{}:{}", row.state, row.phase);
                if self.seen.get(&job.id) == Some(&key) {
                    continue;
                }
                self.seen.insert(job.id, key);
                let suffix = if row.state == STATE_QUEUED {
                    String::new()
                } else {
                    format!("  {}", row.detail)
                };
                out.push_str(&format!("{:>9}  {}{}\n", row.state, row.title, suffix));
            }
            if !out.is_empty() {
                let mut err = std::io::stderr().lock();
                let _ = err.write_all(out.replace('\n', "\r\n").as_bytes());
                let _ = err.flush();
            }
        }
    }

    fn clear(&mut self) {
        if self.tty && self.painted > 0 {
            let mut err = std::io::stderr().lock();
            let _ = write!(err, "\r{}\r", " ".repeat(200));
            let _ = err.flush();
            self.painted = 0;
        }
    }
}

// ------------------------------------------------------------------ outcome

struct Outcome {
    app: String,
    appid: i64,
    name: String,
    state: String,
    dest: String,
    depots: Vec<Value>,
    bytes_on_disk: i64,
    seconds: f64,
    detail: String,
    reason: String,
    fix_state: String,
    fix_detail: String,
    fix_reason: String,
    fixes_found: i64,
    fixes_applied: Vec<Value>,
    fixes_reason: String,
    detected: String,
    unpacked: Vec<Value>,
    emulated: Vec<Value>,
    log: Vec<String>,
}

impl Outcome {
    fn to_dict(&self) -> Value {
        let mut map = Map::new();
        map.insert("app".into(), Value::String(self.app.clone()));
        map.insert("appid".into(), Value::from(self.appid));
        map.insert("name".into(), Value::String(self.name.clone()));
        map.insert("state".into(), Value::String(self.state.clone()));
        map.insert("dest".into(), Value::String(self.dest.clone()));
        map.insert("depots".into(), Value::Array(self.depots.clone()));
        map.insert("bytes_on_disk".into(), Value::from(self.bytes_on_disk));
        let rounded = (self.seconds * 10.0).round() / 10.0;
        map.insert(
            "seconds".into(),
            Value::Number(serde_json::Number::from_f64(rounded).unwrap_or_else(|| 0.into())),
        );
        map.insert("detail".into(), Value::String(self.detail.clone()));
        map.insert("reason".into(), Value::String(self.reason.clone()));
        map.insert("fix_state".into(), Value::String(self.fix_state.clone()));
        map.insert("fix_detail".into(), Value::String(self.fix_detail.clone()));
        map.insert("fix_reason".into(), Value::String(self.fix_reason.clone()));
        map.insert("detected".into(), Value::String(self.detected.clone()));
        map.insert("unpacked".into(), Value::Array(self.unpacked.clone()));
        map.insert("emulated".into(), Value::Array(self.emulated.clone()));
        map.insert("fixes_found".into(), Value::from(self.fixes_found));
        map.insert(
            "fixes_applied".into(),
            Value::Array(self.fixes_applied.clone()),
        );
        map.insert(
            "fixes_reason".into(),
            Value::String(self.fixes_reason.clone()),
        );
        map.insert(
            "log".into(),
            Value::Array(self.log.iter().cloned().map(Value::String).collect()),
        );
        Value::Object(map)
    }
}

fn outcome_for(job: &Arc<Job>, app: &str) -> Outcome {
    let inner = job.lock();
    let payload = &inner.payload;
    let payload_array = |key: &str| -> Vec<Value> {
        match payload.get(key) {
            Some(Value::Array(items)) => items.clone(),
            _ => Vec::new(),
        }
    };
    let log = if inner.state != STATE_DONE {
        let start = inner.log.len().saturating_sub(FAILURE_LOG_LINES);
        inner.log[start..].to_vec()
    } else {
        Vec::new()
    };
    Outcome {
        app: app.to_string(),
        appid: inner.appid,
        name: value_text(payload.get("name")),
        state: inner.state.clone(),
        dest: value_text(payload.get("dest")),
        depots: payload_array("depots"),
        bytes_on_disk: inner.done,
        seconds: inner.seconds,
        detail: inner.result.clone(),
        reason: inner.error.clone(),
        fix_state: value_text(payload.get("fix_state")),
        fix_detail: value_text(payload.get("fix_detail")),
        fix_reason: value_text(payload.get("fix_reason")),
        fixes_found: payload
            .get("fixes_found")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        fixes_applied: payload_array("fixes_applied"),
        fixes_reason: value_text(payload.get("fixes_reason")),
        detected: value_text(payload.get("detected")),
        unpacked: payload_array("unpacked"),
        emulated: payload_array("emulated"),
        log,
    }
}

fn summarise(outcomes: &[Outcome]) -> Map<String, Value> {
    let mut counts: Map<String, Value> = Map::new();
    for state in [
        STATE_DONE,
        STATE_FAILED,
        STATE_CANCELLED,
        STATE_QUEUED,
        STATE_RUNNING,
    ] {
        counts.insert(state.to_string(), Value::from(0));
    }
    for outcome in outcomes {
        let entry = counts
            .entry(outcome.state.clone())
            .or_insert_with(|| Value::from(0));
        if let Some(n) = entry.as_i64() {
            *entry = Value::from(n + 1);
        }
    }
    counts
}

fn print_report(outcomes: &[Outcome]) {
    let counts = summarise(outcomes);
    let count = |key: &str| -> i64 { counts.get(key).and_then(Value::as_i64).unwrap_or(0) };
    for outcome in outcomes {
        let (mark, detail): (&str, String) = match outcome.state.as_str() {
            STATE_DONE => (
                "ok",
                if outcome.detail.is_empty() {
                    human(outcome.bytes_on_disk)
                } else {
                    outcome.detail.clone()
                },
            ),
            STATE_FAILED => ("FAIL", outcome.reason.clone()),
            STATE_CANCELLED => ("stopped", outcome.detail.clone()),
            other => (other, outcome.reason.clone()),
        };
        let mut label = if outcome.appid != 0 {
            outcome.appid.to_string()
        } else {
            outcome.app.clone()
        };
        if !outcome.name.is_empty() {
            label.push_str("  ");
            label.push_str(&outcome.name);
        }
        err_line(&format!("{mark:>9}  {label}"));
        if !detail.is_empty() {
            let short: String = detail.chars().take(100).collect();
            err_line(&format!("{:>9}  {short}", ""));
        }
    }

    for outcome in outcomes {
        if outcome.state != STATE_FAILED || outcome.log.is_empty() {
            continue;
        }
        let app_text = if outcome.appid != 0 {
            outcome.appid.to_string()
        } else {
            outcome.app.clone()
        };
        let head = format!("--- {app_text} {}", outcome.name);
        err_line("");
        err_line(&format!("{}{}", head.trim_end(), "-".repeat(20)));
        for line in &outcome.log {
            err_line(&format!("  {line}"));
        }
    }

    err_line("");
    err_line(&format!(
        "{} ok, {} failed, {} stopped, {} total",
        count(STATE_DONE),
        count(STATE_FAILED),
        count(STATE_CANCELLED),
        outcomes.len()
    ));

    let patched: Vec<&Outcome> = outcomes
        .iter()
        .filter(|o| !o.fix_state.is_empty())
        .collect();
    if !patched.is_empty() {
        let unfixed: Vec<&&Outcome> = patched
            .iter()
            .filter(|o| o.fix_state != "patched")
            .collect();
        err_line(&format!(
            "{} patched, {} not patched, of {} total",
            patched.len() - unfixed.len(),
            unfixed.len(),
            outcomes.len()
        ));
        for outcome in unfixed {
            let app_text = if outcome.appid != 0 {
                outcome.appid.to_string()
            } else {
                outcome.app.clone()
            };
            let shown = if outcome.detected.is_empty() {
                outcome.fix_state.clone()
            } else {
                outcome.detected.clone()
            };
            let suffix = if outcome.fix_reason.is_empty() {
                String::new()
            } else {
                format!("  {}", outcome.fix_reason)
            };
            err_line(&format!("{:>9}  {app_text}  {shown}{suffix}", ""));
        }
    }

    let applied: Vec<&Outcome> = outcomes
        .iter()
        .filter(|o| !o.fixes_applied.is_empty())
        .collect();
    if !applied.is_empty() {
        let missed: Vec<&&Outcome> = applied
            .iter()
            .filter(|o| !o.fixes_reason.is_empty())
            .collect();
        err_line(&format!(
            "{} with a fix applied, {} not, of {} total",
            applied.len() - missed.len(),
            missed.len(),
            outcomes.len()
        ));
        for outcome in missed {
            let app_text = if outcome.appid != 0 {
                outcome.appid.to_string()
            } else {
                outcome.app.clone()
            };
            err_line(&format!("{:>9}  {app_text}  {}", "", outcome.fixes_reason));
        }
    }
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let a = match parse_args(matches) {
        Ok(a) => a,
        Err(code) => return code,
    };

    banner(a.quiet);
    rule(a.quiet, "reading the list");
    let raw_cell = a.cellid.trim();
    if !raw_cell.is_empty() && !raw_cell.chars().all(|c| c.is_ascii_digit()) {
        error(&format!(
            "--cellid must be a CDN cell number, not '{raw_cell}'. Leave it out to use the cell Steam suggests, which is what a run reported in its log as 'Using Steam3 suggested CellID: N'."
        ));
        return ExitCode::from(1);
    }
    if a.list != "-" {
        let path = expand_user(&a.list);
        if !Path::new(&path).is_file() {
            error(&format!(
                "cannot read the app list {}: No such file or directory",
                norm_path(&path)
            ));
            return ExitCode::from(1);
        }
    }
    let apps = match batch_rs::port::read_apps(a.list.clone()) {
        Ok(apps) => apps,
        Err(message) => {
            error(quickly_strip(&message).as_str());
            return ExitCode::from(1);
        }
    };
    if apps.is_empty() {
        error(&format!(
            "{} lists no apps. One app id or game name per line; `#` starts a comment.",
            a.list
        ));
        return ExitCode::from(1);
    }
    note(a.quiet, &format!("{} app(s) from {}", apps.len(), a.list));

    if a.dry_run {
        note(a.quiet, "--dry-run: nothing will be downloaded");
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

    let mut max_threads = a.max_threads;
    let downloads = a.max_downloads;
    if max_threads > 0 && downloads > 0 && max_threads != downloads {
        warn(&format!(
            "--max-threads {max_threads} and --max-downloads {downloads} are the same setting; using --max-threads {max_threads}"
        ));
    }
    if max_threads <= 0 {
        max_threads = downloads;
    }

    let options = Arc::new(Options {
        via: a.via.clone(),
        branch: a.branch.clone(),
        root: root.clone(),
        folder: a.folder.clone(),
        include_shared: a.include_shared,
        validate: a.validate,
        max_threads,
        extra: depots_extra_flags(&a),
        dry_run: a.dry_run,
        steamcmd_exe: a.steamcmd.clone(),
        depotdownloader_exe: a.depotdownloader.clone(),
        steam_home: a.steam_home.clone(),
        quiet: a.quiet,
        fix: a.fix,
        api_emulator: a.api_emulator,
        steamless: a.steamless,
        game_fixes: a.game_fixes,
    });
    let creds = credentials(&a.steam_user, a.steam_pass.as_deref());

    rule(a.quiet, "downloading");

    let max_running = match a.max_running.filter(|v| *v > 0) {
        Some(value) => value,
        None => {
            let from_env = env_str("ZC_MAX_RUNNING");
            from_env
                .trim()
                .parse::<i64>()
                .ok()
                .filter(|v| *v > 0)
                .unwrap_or(2)
        }
    };
    let limit = max_running.max(1) as usize;

    let jobs: Arc<Mutex<Vec<Arc<Job>>>> = Arc::new(Mutex::new(Vec::new()));
    let active = Arc::new(AtomicUsize::new(0));
    let mut display = Display::new();
    let mut index = 0;

    while index < apps.len() {
        loop {
            if active.load(Ordering::SeqCst) < limit {
                break;
            }
            let snapshot = jobs.lock().unwrap_or_else(|e| e.into_inner()).clone();
            display.update(&snapshot);
            std::thread::sleep(REDRAW_INTERVAL);
        }
        let job = Arc::new(Job::new(index + 1, apps[index].clone()));
        jobs.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(Arc::clone(&job));
        active.fetch_add(1, Ordering::SeqCst);
        let worker_options = Arc::clone(&options);
        let worker_creds = creds.clone();
        let worker_active = Arc::clone(&active);
        std::thread::spawn(move || {
            run_job(&job, &worker_options, &worker_creds);
            worker_active.fetch_sub(1, Ordering::SeqCst);
        });
        index += 1;
        let snapshot = jobs.lock().unwrap_or_else(|e| e.into_inner()).clone();
        display.update(&snapshot);
    }

    while active.load(Ordering::SeqCst) > 0 {
        let snapshot = jobs.lock().unwrap_or_else(|e| e.into_inner()).clone();
        display.update(&snapshot);
        std::thread::sleep(REDRAW_INTERVAL);
    }
    let snapshot = jobs.lock().unwrap_or_else(|e| e.into_inner()).clone();
    display.update(&snapshot);
    display.clear();

    let outcomes: Vec<Outcome> = snapshot
        .iter()
        .zip(apps.iter())
        .map(|(job, app)| outcome_for(job, app))
        .collect();

    rule(a.quiet, "report");
    print_report(&outcomes);
    let counts = summarise(&outcomes);

    if a.json {
        let mut doc = Map::new();
        doc.insert("via".into(), Value::String(a.via.clone()));
        doc.insert("root".into(), Value::String(root));
        doc.insert("counts".into(), Value::Object(counts.clone()));
        doc.insert(
            "outcomes".into(),
            Value::Array(outcomes.iter().map(Outcome::to_dict).collect()),
        );
        let mut text = String::new();
        py_json(&Value::Object(doc), 2, 0, &mut text);
        out_text(&text);
    }

    let failed = counts
        .get(STATE_FAILED)
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let stopped = counts
        .get(STATE_CANCELLED)
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if failed > 0 {
        ExitCode::from(2)
    } else if stopped > 0 {
        ExitCode::from(130)
    } else {
        ExitCode::SUCCESS
    }
}
