//! Glue for `zaku info`: resolves an app id, asks steamcmd/PICS for app info,
//! and prints the depot table.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::ArgMatches;
use serde_json::{Map, Value};

use super::common::{
    banner, env_str, error, expand_user, norm_path, note, out_text, py_json, rule, warn,
};
use steamcmd_rs::port::{AppInfoOptions, Credentials, SteamCmdError};

const FIRST_APP_DEPOT: i64 = 1000;
const RUNTIME_DEPOTS: [i64; 6] = [1, 2, 3, 4, 5, 6];
const LANGUAGE_WORDS: [&str; 31] = [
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
    "chinese",
];

static QUIET: AtomicBool = AtomicBool::new(false);

fn steamcmd_log(message: &str) {
    note(QUIET.load(Ordering::SeqCst), message);
}

fn install_logger(quiet: bool) {
    QUIET.store(quiet, Ordering::SeqCst);
    steamcmd_rs::port::set_logger(steamcmd_log);
}

/// Prints the recorded `--help` text for a command and exits 0.
pub(super) fn help_for(command: &str) -> ExitCode {
    match crate::help_text::subcommand(command) {
        Some(text) => {
            out_text(&text);
            ExitCode::SUCCESS
        }
        None => ExitCode::SUCCESS,
    }
}

/// Python `argparse` error: the usage block, then `<prog>: error: <message>`, exit 2.
pub(super) fn arg_error(command: &str, message: &str) -> ExitCode {
    let help = crate::help_text::subcommand(command).unwrap_or_default();
    let usage = help.split("\n\n").next().unwrap_or("");
    let mut body = usage.to_string();
    if !body.is_empty() {
        body.push('\n');
    }
    body.push_str(&format!("zaku {command}: error: {message}"));
    super::common::err_line(&body);
    ExitCode::from(2)
}

pub(super) fn logged_in(creds: &Credentials, quiet: bool) {
    if !creds.anonymous() {
        note(quiet, &format!("logged in as {}", creds.describe()));
    }
}

/// `ZC_APPINFO` route: `auto`, `steamcmd` or `pics`.
pub(super) fn appinfo_route() -> Result<String, String> {
    let wanted = env_str("ZC_APPINFO");
    let wanted = wanted.trim().to_ascii_lowercase();
    let wanted = if wanted.is_empty() {
        "auto".to_string()
    } else {
        wanted
    };
    if !matches!(wanted.as_str(), "auto" | "steamcmd" | "pics") {
        return Err(format!(
            "ZC_APPINFO={} is not one of auto, steamcmd, pics",
            py_repr(&wanted)
        ));
    }
    Ok(wanted)
}

fn py_repr(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') {
        '"'
    } else {
        '\''
    };
    let mut out = String::new();
    out.push(quote);
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

fn pics_native_enabled() -> bool {
    let raw = env_str("ZC_PICS_NATIVE");
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "1" | "true" | "yes" | "on"
    )
}

/// The credentials from the flags the way `argparse` defaults build them: the
/// flag wins, otherwise `ZC_STEAM_USER` / `ZC_STEAM_PASS`, otherwise the file.
pub(super) fn credentials(user_flag: &str, pass_flag: Option<&str>) -> Credentials {
    let env_user = env_str("ZC_STEAM_USER");
    let env_user = env_user.trim();
    let env_pass = env_str("ZC_STEAM_PASS");
    let user = if user_flag.is_empty() {
        env_user
    } else {
        user_flag
    };
    let pass = match pass_flag {
        Some(pass) if !pass.is_empty() => pass.to_string(),
        _ => env_pass,
    };
    if user.is_empty() {
        Credentials::read("", "", "")
    } else {
        Credentials::read(user, &pass, "")
    }
}

pub(super) fn effective_home(steam_home: &str) -> String {
    if steam_home.is_empty() {
        norm_path(&steamcmd_rs::port::install_dir().to_string_lossy())
    } else {
        steam_home.to_string()
    }
}

/// `load_appinfo` (`zakuro_cli.py:317`): steamcmd first, PICS second.
pub(super) fn load_appinfo(
    appid: i64,
    steamcmd_exe: &str,
    steam_home: &str,
    creds: &Credentials,
    quiet: bool,
) -> Result<Value, String> {
    install_logger(quiet);
    steamcmd_pics_rs::port::enable_native(pics_native_enabled());
    let wanted = appinfo_route()?;
    let mut missing = String::new();
    let home = effective_home(steam_home);
    let exe = if steamcmd_exe.is_empty() {
        None
    } else {
        Some(PathBuf::from(expand_user(steamcmd_exe)))
    };
    if wanted != "pics" {
        match steamcmd_rs::port::discover(
            appid,
            AppInfoOptions {
                creds: Some(creds),
                exe: exe.as_deref(),
                home: &home,
                runner: None,
            },
        ) {
            Ok(info) => return Ok(info),
            Err(SteamCmdError::Missing(message)) => {
                if wanted == "steamcmd" {
                    return Err(message);
                }
                missing = message;
            }
            Err(other) => return Err(other.message().to_string()),
        }
    }
    match steamcmd_pics_rs::port::fetch(appid, steamcmd_pics_rs::port::DEFAULT_TIMEOUT) {
        Ok(info) => {
            note(
                quiet,
                &format!("app info for {appid} came from PICS, anonymously"),
            );
            Ok(info)
        }
        Err(steamcmd_pics_rs::port::PicsError::Unavailable(message)) => {
            let prefix = if missing.is_empty() {
                String::new()
            } else {
                format!("{missing} ")
            };
            Err(format!(
                "{prefix}PICS is the fallback for this and it cannot run: {message}"
            ))
        }
        Err(steamcmd_pics_rs::port::PicsError::Refused(message))
        | Err(steamcmd_pics_rs::port::PicsError::Value(message)) => Err(message),
    }
}

/// `resolve_appid` from `zakuro_cli.py`.
pub(super) fn resolve_appid(
    query: &str,
    folder: &str,
    quiet: bool,
) -> Result<(i64, String), String> {
    let query = query.trim();
    if !query.is_empty() && query.chars().all(|c| c.is_ascii_digit()) {
        let appid = query
            .parse::<i64>()
            .map_err(|_| format!("invalid app id: {query}"))?;
        return Ok((appid, String::new()));
    }
    if !folder.is_empty() {
        let found = probe_rs::port::probe_folder(Value::String(folder.to_string()), String::new())
            .map_err(|e| e.strip_prefix("SystemExit: ").unwrap_or(&e).to_string())?;
        let attrs = found.get("attrs").cloned().unwrap_or(Value::Null);
        let appid = attrs.get("appid").and_then(Value::as_i64).unwrap_or(0);
        if appid != 0 {
            let candidates: Vec<i64> = attrs
                .get("candidates")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(|c| {
                            c.get("$tuple")
                                .and_then(Value::as_array)
                                .and_then(|a| a.first())
                                .and_then(Value::as_i64)
                        })
                        .collect()
                })
                .unwrap_or_default();
            let sources: Vec<String> = attrs
                .get("sources")
                .and_then(Value::as_array)
                .map(|items| {
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .map(String::from)
                        .collect()
                })
                .unwrap_or_default();
            let contested = candidates.len() > 1
                || attrs
                    .get("contested")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
            if contested {
                let ids: Vec<String> = candidates.iter().map(|a| a.to_string()).collect();
                let first = sources.first().cloned().unwrap_or_default();
                warn(&format!(
                    "{folder} names more than one app ({}); using {appid} from {first}",
                    ids.join(", ")
                ));
            }
            let _ = quiet;
            let name = attrs
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            return Ok((appid, name));
        }
    }
    let resolved = steamapi_rs::port::resolve(query.to_string())
        .map_err(|e| e.strip_prefix("SystemExit: ").unwrap_or(&e).to_string())?;
    super::steamapi::flush_log(quiet);
    match resolved {
        Some(info) => {
            let attrs = info.get("attrs").unwrap_or(&info);
            let appid = attrs.get("appid").and_then(Value::as_i64).unwrap_or(0);
            let name = attrs
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let kind = attrs.get("type").and_then(Value::as_str).unwrap_or("");
            let free = attrs
                .get("is_free")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let mut bits = vec![format!("appid {appid}")];
            if !name.is_empty() {
                bits.push(name.clone());
            }
            if !kind.is_empty() {
                bits.push(kind.to_string());
            }
            if free {
                bits.push("free".to_string());
            }
            note(quiet, &format!("{} -> {}", py_repr(query), bits.join(" ")));
            Ok((appid, name))
        }
        None => Err(format!(
            "cannot work out which app {} is. Pass a numeric app id, or --folder with a directory the game is in.",
            py_repr(query)
        )),
    }
}

// -------------------------------------------------------------- app info view

fn as_int(value: &Value) -> i64 {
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

fn as_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Null) | None => String::new(),
        Some(other) => other.to_string(),
    }
}

fn as_bool(value: Option<&Value>) -> bool {
    match value {
        Some(Value::Bool(flag)) => *flag,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(text)) => !text.is_empty(),
        _ => false,
    }
}

fn marker_attrs<'a>(value: &'a Value, class: &str) -> Option<&'a Map<String, Value>> {
    let object = value.as_object()?;
    if object.get("$object").and_then(Value::as_str) == Some(class) {
        object.get("attrs").and_then(Value::as_object)
    } else {
        None
    }
}

#[derive(Debug, Clone)]
pub(super) struct DepotView {
    pub depot_id: i64,
    pub manifest_id: i64,
    pub branch: String,
    pub index: i64,
    pub name: String,
    pub maxsize: i64,
    pub oslist: String,
    pub osarch: String,
    pub language: String,
    pub content_below: bool,
}

impl DepotView {
    fn from_value(value: &Value) -> Option<Self> {
        let attrs = marker_attrs(value, "Depot")?;
        Some(Self {
            depot_id: as_int(attrs.get("depot_id").unwrap_or(&Value::Null)),
            manifest_id: as_int(attrs.get("manifest_id").unwrap_or(&Value::Null)),
            branch: as_text(attrs.get("branch")),
            index: as_int(attrs.get("index").unwrap_or(&Value::Null)),
            name: as_text(attrs.get("name")),
            maxsize: as_int(attrs.get("maxsize").unwrap_or(&Value::Null)),
            oslist: as_text(attrs.get("oslist")),
            osarch: as_text(attrs.get("osarch")),
            language: as_text(attrs.get("language")),
            content_below: as_bool(attrs.get("content_below_threshold")),
        })
    }

    pub fn is_content(&self) -> bool {
        if RUNTIME_DEPOTS.contains(&self.depot_id) {
            return false;
        }
        self.depot_id >= FIRST_APP_DEPOT || self.content_below
    }

    pub fn looks_like_language(name: &str) -> bool {
        let low = name.to_ascii_lowercase();
        LANGUAGE_WORDS.iter().any(|word| low.contains(word))
    }

    pub fn role(&self) -> &'static str {
        if RUNTIME_DEPOTS.contains(&self.depot_id) {
            return "runtime";
        }
        if !self.language.is_empty() || Self::looks_like_language(&self.name) {
            return "language";
        }
        if self.depot_id < FIRST_APP_DEPOT {
            return if self.content_below {
                "content"
            } else {
                "config"
            };
        }
        if !self.oslist.is_empty() || !self.name.is_empty() {
            "content"
        } else {
            "unknown"
        }
    }

    pub fn is_language(&self) -> bool {
        self.role() == "language"
    }

    pub fn known(&self) -> bool {
        self.manifest_id > 0
    }

    fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("depot".to_string(), Value::from(self.depot_id));
        map.insert("manifest".to_string(), Value::from(self.manifest_id));
        map.insert("branch".to_string(), Value::String(self.branch.clone()));
        map.insert("index".to_string(), Value::from(self.index));
        map.insert("name".to_string(), Value::String(self.name.clone()));
        map.insert("maxsize".to_string(), Value::from(self.maxsize));
        map.insert("oslist".to_string(), Value::String(self.oslist.clone()));
        map.insert("osarch".to_string(), Value::String(self.osarch.clone()));
        map.insert("language".to_string(), Value::String(self.language.clone()));
        map.insert("content".to_string(), Value::Bool(self.is_content()));
        map.insert("known".to_string(), Value::Bool(self.known()));
        Value::Object(map)
    }

    pub fn to_marker(&self) -> Value {
        let mut attrs = Map::new();
        attrs.insert("depot_id".to_string(), Value::from(self.depot_id));
        attrs.insert("manifest_id".to_string(), Value::from(self.manifest_id));
        attrs.insert("branch".to_string(), Value::String(self.branch.clone()));
        attrs.insert("index".to_string(), Value::from(self.index));
        attrs.insert("name".to_string(), Value::String(self.name.clone()));
        attrs.insert("maxsize".to_string(), Value::from(self.maxsize));
        attrs.insert("oslist".to_string(), Value::String(self.oslist.clone()));
        attrs.insert("osarch".to_string(), Value::String(self.osarch.clone()));
        attrs.insert("language".to_string(), Value::String(self.language.clone()));
        attrs.insert("encrypted".to_string(), Value::Bool(false));
        attrs.insert("language_source".to_string(), Value::String(String::new()));
        attrs.insert(
            "content_below_threshold".to_string(),
            Value::Bool(self.content_below),
        );
        Value::Object(Map::from_iter([
            ("$object".to_string(), Value::String("Depot".to_string())),
            ("attrs".to_string(), Value::Object(attrs)),
        ]))
    }
}

#[derive(Debug, Clone)]
pub(super) struct AppInfoView {
    pub appid: i64,
    pub name: String,
    pub type_: String,
    pub installdir: String,
    pub branches: Vec<String>,
    pub depots: Vec<DepotView>,
    pub buildid: i64,
    pub source: String,
}

impl AppInfoView {
    pub fn from_value(value: &Value) -> Option<Self> {
        let attrs = marker_attrs(value, "AppInfo")?;
        let branches = attrs
            .get("branches")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .map(|item| as_text(Some(item)))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        let depots = attrs
            .get("depots")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(DepotView::from_value)
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        Some(Self {
            appid: as_int(attrs.get("appid").unwrap_or(&Value::Null)),
            name: as_text(attrs.get("name")),
            type_: as_text(attrs.get("type")),
            installdir: as_text(attrs.get("installdir")),
            branches,
            depots,
            buildid: as_int(attrs.get("buildid").unwrap_or(&Value::Null)),
            source: as_text(attrs.get("source")),
        })
    }

    pub fn latest(&self, branch: Option<&str>) -> Vec<DepotView> {
        let mut best: BTreeMap<i64, DepotView> = BTreeMap::new();
        for depot in &self.depots {
            if let Some(branch) = branch
                && depot.branch != branch
            {
                continue;
            }
            match best.get(&depot.depot_id) {
                Some(current) if current.index >= depot.index => {}
                _ => {
                    best.insert(depot.depot_id, depot.clone());
                }
            }
        }
        best.into_values().collect()
    }

    pub fn content_depots(&self, branch: Option<&str>) -> Vec<DepotView> {
        self.latest(branch)
            .into_iter()
            .filter(|d| d.is_content() && d.known())
            .collect()
    }

    pub fn total_size(&self, branch: Option<&str>) -> i64 {
        self.content_depots(branch).iter().map(|d| d.maxsize).sum()
    }

    pub fn to_value(&self) -> Value {
        let mut map = Map::new();
        map.insert("appid".to_string(), Value::from(self.appid));
        map.insert("name".to_string(), Value::String(self.name.clone()));
        map.insert("type".to_string(), Value::String(self.type_.clone()));
        map.insert(
            "installdir".to_string(),
            Value::String(self.installdir.clone()),
        );
        map.insert(
            "branches".to_string(),
            Value::Array(
                self.branches
                    .iter()
                    .map(|b| Value::String(b.clone()))
                    .collect(),
            ),
        );
        map.insert("buildid".to_string(), Value::from(self.buildid));
        map.insert("source".to_string(), Value::String(self.source.clone()));
        let mut depots = self.depots.clone();
        depots.sort_by(|a, b| {
            a.branch
                .cmp(&b.branch)
                .then_with(|| a.depot_id.cmp(&b.depot_id))
        });
        map.insert(
            "depots".to_string(),
            Value::Array(depots.iter().map(DepotView::to_value).collect()),
        );
        Value::Object(map)
    }
}

/// Python `human(count)` (`zakuro_cli.py:255`).
pub(super) fn human(count: i64) -> String {
    let step = 1024.0f64;
    let mut value = (count.max(0)) as f64;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB"] {
        if value < step || unit == "TiB" {
            if unit == "B" {
                return format!("{value:.0} {unit}");
            }
            return format!("{value:.2} {unit}");
        }
        value /= step;
    }
    format!("{value:.2} TiB")
}

/// `print_app_summary` (`zakuro_cli.py:364`).
pub(super) fn print_app_summary(info: &AppInfoView, show_all: bool, quiet: bool) {
    let _ = show_all;
    let title = if info.name.is_empty() {
        format!("App {}", info.appid)
    } else {
        info.name.clone()
    };
    note(quiet, &format!("{title}  (appid {})", info.appid));
    if !info.type_.is_empty() {
        note(quiet, &format!("  type         {}", info.type_));
    }
    if !info.installdir.is_empty() {
        note(quiet, &format!("  install dir  {}", info.installdir));
    }
    if info.buildid != 0 {
        note(quiet, &format!("  build        {}", info.buildid));
    }
    note(
        quiet,
        &format!("  branches     {}", info.branches.join(", ")),
    );
    note(
        quiet,
        &format!(
            "  depots       {} across branches, {} to download",
            info.depots.len(),
            human(info.total_size(None))
        ),
    );
    note(quiet, "");

    for branch in &info.branches {
        let mut rows: Vec<&DepotView> =
            info.depots.iter().filter(|d| d.branch == *branch).collect();
        if rows.is_empty() {
            continue;
        }
        note(quiet, &format!("  [{branch}]  {} depot(s)", rows.len()));
        note(
            quiet,
            "      depot            manifest      role        size  notes",
        );
        rows.sort_by(|a, b| {
            a.role()
                .cmp(b.role())
                .then_with(|| a.depot_id.cmp(&b.depot_id))
        });
        for depot in rows {
            let role = depot.role();
            let marker = if role == "unknown" { "!" } else { " " };
            let notes = if depot.name.is_empty() {
                depot.oslist.clone()
            } else {
                depot.name.clone()
            };
            note(
                quiet,
                &format!(
                    "    {:>8}  {:>18}  {:>9}{} {:>10}  {}",
                    depot.depot_id,
                    depot.manifest_id,
                    role,
                    marker,
                    human(depot.maxsize),
                    notes
                ),
            );
        }
        note(quiet, "");
    }

    let branch = info
        .branches
        .last()
        .cloned()
        .unwrap_or_else(|| "public".to_string());
    let public = info.content_depots(Some(&branch));
    let content: Vec<&DepotView> = public.iter().filter(|d| d.role() == "content").collect();
    let language: Vec<&DepotView> = public.iter().filter(|d| d.is_language()).collect();
    let unknown: Vec<&DepotView> = public.iter().filter(|d| d.role() == "unknown").collect();
    note(
        quiet,
        &format!(
            "  on {branch}: {} content depot(s), {} language, {} unlabelled",
            content.len(),
            language.len(),
            unknown.len()
        ),
    );
    if !content.is_empty() {
        let biggest = content.iter().copied().fold(content[0], |best, item| {
            if item.maxsize > best.maxsize {
                item
            } else {
                best
            }
        });
        let total: i64 = content.iter().map(|d| d.maxsize).sum();
        let ids: Vec<String> = content.iter().map(|d| d.depot_id.to_string()).collect();
        note(
            quiet,
            &format!(
                "    content only: {} across {}",
                human(total),
                ids.join(", ")
            ),
        );
        note(
            quiet,
            &format!(
                "    `zaku depots {} --depot-ids {}` fetches exactly that (the largest is {}, {})",
                info.appid,
                ids.join(","),
                biggest.depot_id,
                human(biggest.maxsize)
            ),
        );
    }
    if !unknown.is_empty() {
        warn(&format!(
            "    {} depot(s) say nothing about what they are; they are fetched unless named, because refusing to guess either way is the only safe answer",
            unknown.len()
        ));
    }
    if !language.is_empty() {
        let ids: Vec<String> = language.iter().map(|d| d.depot_id.to_string()).collect();
        note(
            quiet,
            &format!(
                "    language packs {} are skipped unless --include-language",
                ids.join(", ")
            ),
        );
    }
}

pub(super) fn emit(info: &AppInfoView, want_json: bool) {
    if !want_json {
        return;
    }
    let mut text = String::new();
    py_json(&info.to_value(), 2, 0, &mut text);
    out_text(&text);
}

pub fn run(_command: &str, matches: &ArgMatches) -> ExitCode {
    let mut app = String::new();
    let mut folder = String::new();
    let mut out = String::new();
    let mut branch = String::new();
    let mut quiet = false;
    let mut want_json = false;
    let mut show_all = false;
    let mut steamcmd_exe = String::new();
    let mut steam_home = String::new();
    let mut steam_user = String::new();
    let mut steam_pass: Option<String> = None;

    let mut iter = matches
        .get_many::<OsString>("args")
        .into_iter()
        .flatten()
        .peekable();
    while let Some(arg) = iter.next() {
        let text = arg.to_string_lossy().to_string();
        if text == "-h" || text == "--help" {
            return help_for("info");
        }
        if text.starts_with('-') {
            let name = text.split('=').next().unwrap_or("");
            let inline = text.split_once('=').map(|(_, v)| v.to_string());
            let mut take = |_flag: &str| -> Option<String> {
                if let Some(v) = inline.clone() {
                    return Some(v);
                }
                iter.next().map(|v| v.to_string_lossy().to_string())
            };
            match name {
                "--quiet" => quiet = true,
                "--json" => want_json = true,
                "--all" => show_all = true,
                "--include-shared" | "--validate" | "--dry-run" => {}
                "--folder" => match take("--folder") {
                    Some(v) => folder = v,
                    None => {
                        return arg_error("info", "argument --folder: expected one argument");
                    }
                },
                "--out" => match take("--out") {
                    Some(v) => out = v,
                    None => return arg_error("info", "argument --out: expected one argument"),
                },
                "--branch" => match take("--branch") {
                    Some(v) => branch = v,
                    None => {
                        return arg_error("info", "argument --branch: expected one argument");
                    }
                },
                "--max-running" => {
                    let Some(v) = take("--max-running") else {
                        return arg_error("info", "argument --max-running: expected one argument");
                    };
                    if v.trim().parse::<i64>().is_err() {
                        return arg_error(
                            "info",
                            &format!("argument --max-running: invalid int value: '{v}'"),
                        );
                    }
                }
                "--steam-user" => match take("--steam-user") {
                    Some(v) => steam_user = v,
                    None => {
                        return arg_error("info", "argument --steam-user: expected one argument");
                    }
                },
                "--steam-pass" => match take("--steam-pass") {
                    Some(v) => steam_pass = Some(v),
                    None => {
                        return arg_error("info", "argument --steam-pass: expected one argument");
                    }
                },
                "--depotdownloader" => {
                    if take(name).is_none() {
                        return arg_error(
                            "info",
                            &format!("argument {name}: expected one argument"),
                        );
                    }
                }
                "--steamcmd" => match take("--steamcmd") {
                    Some(v) => steamcmd_exe = v,
                    None => {
                        return arg_error("info", "argument --steamcmd: expected one argument");
                    }
                },
                "--steam-home" => match take("--steam-home") {
                    Some(v) => steam_home = v,
                    None => {
                        return arg_error("info", "argument --steam-home: expected one argument");
                    }
                },
                other => {
                    return arg_error("info", &format!("unrecognized arguments: {other}"));
                }
            }
            continue;
        }
        if app.is_empty() {
            app = text;
        } else {
            return arg_error("info", &format!("unrecognized arguments: {text}"));
        }
    }
    let _ = (out, branch);

    banner(quiet);
    let creds = credentials(&steam_user, steam_pass.as_deref());
    logged_in(&creds, quiet);
    rule(quiet, "resolving");
    let (appid, name) = match resolve_appid(&app, &folder, quiet) {
        Ok(found) => found,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    rule(quiet, "app info");
    let value = match load_appinfo(appid, &steamcmd_exe, &steam_home, &creds, quiet) {
        Ok(value) => value,
        Err(message) => {
            error(&message);
            return ExitCode::from(1);
        }
    };
    let Some(mut info) = AppInfoView::from_value(&value) else {
        error("steamcmd returned no app info");
        return ExitCode::from(1);
    };
    if !name.is_empty() && info.name.is_empty() {
        info.name = name;
    }
    if info.appid != 0 && info.appid != appid {
        note(
            quiet,
            &format!("steam answered for {}, not {appid}", info.appid),
        );
    }
    print_app_summary(&info, show_all, quiet);
    emit(&info, want_json);
    ExitCode::SUCCESS
}
